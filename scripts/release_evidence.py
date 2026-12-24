"""Check complete, same-revision Release and CI evidence downloaded from Actions."""

import argparse
import json
import math
import os
from pathlib import Path

from release import (INSTALLERS as INSTALLER_FILES, ROOT, TARGETS, archive_names, release_channel,
                     release_provenance, verify_archive_legal, verify_checksum, verify_signing_evidence)
from release_signing import verify_manifest
from release_source import source_name, verify_source

SYSTEMS = {"ubuntu-latest": "linux", "macos-latest": "macos", "windows-latest": "windows"}
CI_CHECKS = {
    "rust": ["format", "clippy", "workspace-tests"],
    "design": ["design-lint", "design-tests"],
    "plugin": ["plugin-tests", "plugin-typecheck"],
    "web": ["postgres-tests", "typecheck", "standalone-build", "landing-reviewer", "workbench-checks",
            "production-issuer-rejection", "local-issuer", "authenticated-sse", "mixed-visibility-svg",
            "mixed-load-smoke"],
    "budget": ["tray-format", "tray-clippy", "tray-tests-real-daemon", "idle-budget"],
}
UPGRADE = "versioned upgrade, failed launch recovery, interrupted upgrade and retry"
INSTALLERS = {
    "linux-install": ("x86_64-unknown-linux-gnu", "preview, uninstall and reinstall"),
    "windows-install": ("x86_64-pc-windows-msvc", "preview, uninstall and reinstall"),
    **{f"{method}-install-{target}": (target, removal)
       for target in ("aarch64-apple-darwin", "x86_64-apple-darwin")
       for method, removal in (("macos", "preview, uninstall and reinstall"),
                               ("homebrew", "remove and reinstall via Homebrew"))},
}


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def write(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def check_budget(report, system):
    require(report["os"] == SYSTEMS[system] and report["pass"] is True and not report["failures"],
            f"{system} Idle Budget did not pass")
    require(report["config"]["warmup_secs"] == 30 and report["config"]["window_secs"] == 60,
            f"{system} used a different Idle Budget sampling window")
    require(report["gated"]["peak"] < 15 * 1024**2 and report["cpu"]["ratio"] < 0.01,
            f"{system} daemon measurements exceed the Idle Budget")
    tray = report["extra"]
    require(len(report["samples"]) > 1 and tray and len(tray["samples"]) > 1
            and tray["recorded"]["peak"] > 0 and tray["cpu"]["wall_ns"] > 0,
            f"{system} is missing separate Tray Helper measurements")
    return {name: {key: measurements[key] for key in ("gated", "recorded", "cpu")}
            for name, measurements in (("daemon", report), ("tray", tray))}


def verify_ci(directory, commit):
    result = {}
    for suite, checks in CI_CHECKS.items():
        for system in ("ubuntu-latest",) if suite == "web" else SYSTEMS:
            artifact = f"ci-{suite}-{system}-{commit}"
            folder = directory / artifact
            expected = {"git_commit": commit, "system": system, "checks": checks}
            require(read(folder / "proof.json") == expected, f"incomplete or mismatched {artifact}")
            result[artifact] = expected
            if suite == "budget":
                result[artifact]["measurements"] = check_budget(read(folder / "budget-report.json"), system)
            if suite == "web":
                inventory = read(folder / "web-dependencies.json")
                require(inventory["revision"] == commit and "next" in inventory["dependencies"]
                        and "@hackclub/icons" in inventory["dependencies"], "missing web dependency review")
    return result


def verify_release(directory, commit):
    release = directory / f"traction-release-{commit}"
    manifest = read(release / "release.json")
    require(manifest["git_commit"] == commit and manifest["worktree_dirty"] is False, "release revision mismatch")
    policy = manifest.get("signing_policy", "unsigned")
    signed = policy != "unsigned"
    if signed:
        require(policy == release_channel(manifest["version"], manifest["tag"]), "release signing channel mismatch")
        verify_manifest(release, os.environ.get("TRACTION_RELEASE_GPG_FINGERPRINT", ""))
    sums = {}
    for line in (release / "SHA256SUMS").read_text(encoding="ascii").splitlines():
        checksum, name = line.split("  ")
        require(Path(name).name == name and name not in sums, "invalid or duplicate SHA256SUMS path")
        sums[name] = checksum
        verify_checksum(release / name, checksum)
    version = manifest["version"]
    source = source_name(commit)
    native = {name for target in TARGETS for name in archive_names(version, target)}
    required = native | {source, "release.json", "LICENSE", "NOTICE", "traction.rb", *INSTALLER_FILES}
    require(sums.keys() == required, "missing or unexpected release checksum entries")
    require(manifest["corresponding_source"] == {"archive": source, "sha256": sums[source]},
            "missing or mismatched source offer")
    verify_source(release / source, commit)
    for name in ("LICENSE", "NOTICE"):
        require(name in sums and (release / name).read_bytes() == (ROOT / name).read_bytes(),
                f"missing or mismatched {name}")
    targets = {record["target"]: record for record in manifest["targets"]}
    require(len(manifest["targets"]) == len(targets) and targets.keys() == TARGETS.keys(),
            "release target missing or duplicated")
    for target, record in targets.items():
        require(record["git_commit"] == commit and record["authenticated_cli_smoke"] == "passed"
                and (record["os"], record["architecture"]) == TARGETS[target]
                and record["sha256"] == {name: sums[name] for name in archive_names(version, target)},
                f"missing native smoke or verified archive for {target}")
        require(record["daemon_build_provenance"]["state"] in ("self_built", "ci_signed"),
                f"missing build provenance for {target}")
        if signed:
            release_provenance(record, manifest, target, policy)
        else:
            verify_signing_evidence(record, record["os"], target)
        for name in archive_names(version, target):
            verify_archive_legal(release / name, manifest)

    checks = {}
    for channel, (target, removal) in INSTALLERS.items():
        report = read(directory / f"{channel}-{commit}" / f"{channel.split('-')[0]}-install.json")
        archive = archive_names(version, target)[0]
        require(report["git_commit"] == commit and report["worktree_dirty"] is False
                and report["tag"] == f"v{version}"
                and report["target"] == target and report["archive"] == archive
                and report["archive_sha256"] == sums[archive]
                and report["platform_signing"] == targets[target]["platform_signing"]
                and report["daemon_build_provenance"] == targets[target]["daemon_build_provenance"],
                f"{channel} does not match the assembled release")
        prior = report["prior_version_fixture"]
        require(prior["version"] == "0.0.0" and prior["source_commit"] == commit
                and {UPGRADE, "doctor authenticated daemon", "authenticated HTTP health", removal,
                     "confirmed local purge and fresh identity on reinstall"}
                <= set(report["checks"]), f"{channel} is missing required lifecycle checks")
        elapsed = report["cold_seconds_to_authenticated_health"]
        require(math.isfinite(elapsed) and elapsed > 0 and report["target_seconds"] == 15
                and report["within_target"] is (elapsed <= 15) and report["archive_bytes"] == (release / archive).stat().st_size,
                f"{channel} is missing its cold-install result")
        checks[channel] = report
    offer = read(directory / f"release-links-{commit}" / "proof.json")
    require(offer == {"git_commit": commit, "source": manifest["corresponding_source"],
                      "verification": "rendered links and assembled bytes"},
            "missing source and installer link verification")
    return {"source": manifest["corresponding_source"], "targets": targets, "installers": checks,
            "signing_policy": policy, "manifest_signature_verified": signed}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    record = sub.add_parser("record")
    record.add_argument("suite", choices=CI_CHECKS)
    record.add_argument("system", choices=SYSTEMS)
    record.add_argument("commit")
    record.add_argument("output", type=Path)
    check = sub.add_parser("verify")
    check.add_argument("kind", choices=("ci", "release", "all"))
    check.add_argument("commit")
    check.add_argument("directory", type=Path)
    check.add_argument("output", type=Path)
    args = parser.parse_args()
    source_name(args.commit)
    if args.command == "record":
        write(args.output, {"git_commit": args.commit, "system": args.system, "checks": CI_CHECKS[args.suite]})
    else:
        report = {"git_commit": args.commit}
        if args.kind in ("ci", "all"):
            report["ci"] = verify_ci(args.directory, args.commit)
        if args.kind in ("release", "all"):
            report["release"] = verify_release(args.directory, args.commit)
        write(args.output, report)


if __name__ == "__main__":
    main()
