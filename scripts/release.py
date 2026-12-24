"""Build, smoke-test and assemble native Traction release archives."""

import argparse
import contextlib
import hashlib
import http.client
import json
import os
from pathlib import Path
import platform
import re
import shutil
import sqlite3
import subprocess
import tarfile
import tempfile
import time
import tomllib
import uuid
import zipfile

import release_signing
from release_source import build_source, source_name, verify_source
from community_adapter_example import session_start


ROOT = Path(__file__).resolve().parents[1]
TARGETS = {
    "aarch64-apple-darwin": ("Darwin", "aarch64"),
    "x86_64-apple-darwin": ("Darwin", "x86_64"),
    "x86_64-unknown-linux-gnu": ("Linux", "x86_64"),
    "x86_64-pc-windows-msvc": ("Windows", "x86_64"),
}
ARTIFACT_PREFIX = "release-target-"
RELEASE_DOWNLOADS = "https://github.com/rubixnet/bounty/releases/download"
INSTALLERS = ("install-linux.sh", "install-macos.sh", "install-homebrew.sh", "install-windows.ps1")
SIGNED_PLATFORMS = {
    "Darwin": ("developer_id_notarized", "codesign"),
    "Windows": ("authenticode_verified", "signtool"),
}


SEMVER_PART = r"(?:0|[1-9][0-9]*)"
RELEASE_TAG = re.compile(rf"v{SEMVER_PART}\.{SEMVER_PART}\.{SEMVER_PART}(?P<beta>-beta\.[1-9][0-9]*)?")
OFFICIAL_REPO = "rubixnet/bounty"


def release_channel(version, tag=None):
    expected = f"v{version}"
    match = RELEASE_TAG.fullmatch(expected)
    if not match or (tag is not None and tag != expected):
        raise ValueError("release tag must be canonical and match the Cargo workspace version")
    return "beta" if match["beta"] else "stable"


def signing_policy(identity, signing):
    channel = release_channel(identity["version"], identity["tag"])
    if signing == "signed":
        return channel
    if signing != "unsigned" or identity["tag"] is not None and os.environ.get("GITHUB_EVENT_NAME") == "push":
        raise ValueError("tag builds require signing")
    return "unsigned"


def validate_workflow_ref(identity, *, unsigned, official, protected, event, ref, sha, on_main):
    if identity["git_commit"] != sha or identity["worktree_dirty"]:
        raise ValueError("release checkout must match the workflow revision")
    tag = identity["tag"]
    if event == "workflow_dispatch" and unsigned and tag is None:
        return "unsigned"
    if not official or not protected or not on_main:
        raise ValueError("signed releases require a protected ref in the official repository on origin/main")
    if event == "push" and tag is not None and ref == f"refs/tags/{tag}" and not unsigned:
        return release_channel(identity["version"], tag)
    if event == "workflow_dispatch" and tag is None and ref == "refs/heads/main" and not unsigned:
        return release_channel(identity["version"])
    raise ValueError("unsupported release workflow event or ref")


def check_workflow_ref(unsigned):
    identity = release_identity()
    ref = os.environ.get("GITHUB_REF")
    event = os.environ.get("GITHUB_EVENT_NAME")
    on_main = subprocess.run(
        ["git", "merge-base", "--is-ancestor", identity["git_commit"], "refs/remotes/origin/main"],
        cwd=ROOT, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    ).returncode == 0
    return validate_workflow_ref(
        identity, unsigned=unsigned, official=os.environ.get("GITHUB_REPOSITORY") == OFFICIAL_REPO,
        protected=os.environ.get("GITHUB_REF_PROTECTED") == "true", event=event, ref=ref,
        sha=os.environ.get("GITHUB_SHA"), on_main=on_main,
    )


def release_identity():
    version = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    tag = os.environ.get("GITHUB_REF_NAME") if os.environ.get("GITHUB_REF_TYPE") == "tag" else None
    if os.environ.get("GITHUB_REF_TYPE") == "tag" and not tag:
        raise ValueError("release tag is missing")
    release_channel(version, tag)
    dirty = bool(subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT))
    if os.environ.get("GITHUB_ACTIONS") == "true" and dirty:
        raise ValueError("a CI release requires a clean checkout")
    return {"version": version, "git_commit": commit, "tag": tag, "worktree_dirty": dirty}


def archive_names(version, target):
    extension = ".zip" if TARGETS[target][0] == "Windows" else ".tar.gz"
    return (
        f"traction-v{version}-{target}{extension}",
        f"traction-server-v{version}-{target}{extension}",
    )


def write_archive(path, files):
    if path.suffix == ".zip":
        with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            for name, source in files.items():
                archive.write(source, name)
    else:
        with tarfile.open(path, "w:gz") as archive:
            for name, source in files.items():
                archive.add(source, arcname=name)


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify_checksum(path, expected):
    if sha256(path) != expected:
        raise ValueError(f"SHA-256 mismatch for {path.name}")


def verify_and_unpack(path, expected, destination):
    verify_checksum(path, expected)
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            archive.extractall(destination)
    else:
        with tarfile.open(path, "r:gz") as archive:
            archive.extractall(destination, filter="data")


def daemon_port(daemon, log):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline and daemon.poll() is None:
        match = re.search(
            rb"^traction-daemon: listening on 127\.0\.0\.1:(\d+)\r?\n",
            log.read_bytes(),
            re.MULTILINE,
        )
        if match:
            return match[1].decode("ascii")
        time.sleep(0.1)
    raise RuntimeError(f"packaged daemon failed to start:\n{log.read_text(errors='replace')}")


def smoke_test(archive, checksum, version, exe):
    with tempfile.TemporaryDirectory(prefix="tr-release-") as directory:
        scratch = Path(directory)
        unpacked = scratch / "unpacked"
        verify_and_unpack(archive, checksum, unpacked)
        cli = unpacked / f"traction{exe}"
        daemon_bin = unpacked / f"traction-daemon{exe}"
        tray = unpacked / f"traction-tray{exe}"
        if {path.name for path in unpacked.iterdir()} != {cli.name, daemon_bin.name, tray.name, "LICENSE", "NOTICE", "SOURCE.txt"}:
            raise ValueError(f"unexpected files in {archive.name}")
        if not tray.is_file() or tray.stat().st_size == 0:
            raise ValueError("the archive is missing the Tray Helper executable")

        # Isolate Harness discovery and the Local Ingestion Bus from the host.
        home = scratch / "home"
        home.mkdir()
        env = os.environ | {
            "HOME": str(home),
            "USERPROFILE": str(home),
            "XDG_CONFIG_HOME": str(home / "config"),
            "XDG_DATA_HOME": str(home / "share"),
            "XDG_RUNTIME_DIR": str(scratch),
            "CLAUDE_CONFIG_DIR": str(home / ".claude"),
            "CODEX_HOME": str(home / ".codex"),
            "TRACTION_CODEX_EXTRA_HOMES": "",
            "OPENCODE_DB": ":memory:",
        }
        for binary in (cli, daemon_bin):
            reported = subprocess.check_output(
                [binary, "--version"], cwd=scratch, env=env, text=True, timeout=10
            ).strip()
            if reported != f"traction {version}":
                raise ValueError(f"unexpected version from {binary.name}: {reported}")

        data = scratch / "data"
        log = scratch / "daemon.log"
        with log.open("wb") as stderr, subprocess.Popen(
            [daemon_bin, "--data-dir", data, "--port", "0"],
            cwd=scratch, env=env, stderr=stderr,
        ) as daemon:
            try:
                # The daemon chooses a free port. On Unix, point the CLI at
                # an absent socket to exercise the same HTTP path as Windows.
                port = daemon_port(daemon, log)
                args = ["--data-dir", data, "--port", port]
                if not exe:
                    args += ["--socket-path", scratch / "absent.sock"]
                # The Router checks event timestamps against closed Device Pause
                # spans. Windows Python 3.12's clock can lag the daemon's clock
                # just after Resume, so exercise ingestion before opening a span.
                smoke_community_ingest(cli, args, data, home, scratch, env, int(port))
                for command, expected in (
                    ("pause-status", "Tracking"),
                    ("pause", "Paused until Resume"),
                    ("pause-status", "Paused until Resume"),
                    ("resume", "Tracking"),
                ):
                    response = subprocess.run(
                        [cli, command, *args], cwd=scratch, env=env,
                        text=True, capture_output=True, timeout=10,
                    )
                    if response.returncode or response.stdout.strip() != expected:
                        raise RuntimeError(f"packaged CLI {command} failed: {response}")
            finally:
                if daemon.poll() is None:
                    daemon.terminate()
                    try:
                        daemon.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        daemon.kill()
                        daemon.wait(timeout=10)


def smoke_community_ingest(cli, args, data, home, scratch, env, port):
    project = home / "community-example"
    project.mkdir()
    event = session_start(uuid.uuid4(), time.time_ns() // 1_000_000, project)
    payload = json.dumps(event).encode("ascii")
    response = subprocess.run(
        [cli, "ingest", *args], cwd=scratch, env=env,
        input=payload, capture_output=True, timeout=10,
    )
    if response.returncode or response.stdout.strip() != b"accepted":
        raise RuntimeError("the packaged CLI refused the community Adapter example")

    # Replay the exact same example over the public HTTP contract. Submit a
    # distinct session as a barrier to prove the HTTP route also stores rows.
    second = session_start(uuid.uuid4(), event["timestamp_ms"], project)
    token = (data / "daemon.token").read_text().strip()
    with contextlib.closing(http.client.HTTPConnection("127.0.0.1", port, timeout=5)) as bus:
        for body in (payload, json.dumps(second).encode("ascii")):
            bus.request("POST", "/v1/event", body, {
                "Authorization": f"Bearer {token}",
                "Content-Type": "application/json",
            })
            reply = bus.getresponse()
            if reply.status != 202 or json.loads(reply.read()) != {"status": "accepted"}:
                raise RuntimeError("HTTP refused the community Adapter example")

    database = (data / "traction.db").as_uri() + "?mode=ro"
    expected_ids = {event["event_id"], second["event_id"]}
    deadline = time.monotonic() + 10
    with contextlib.closing(sqlite3.connect(database, uri=True)) as db:
        while True:
            rows = db.execute(
                "SELECT event_id, project_id, schema_version, harness_id, attribution_source "
                "FROM traction_event WHERE event_id IN (?, ?) "
                "OR (harness_id = 'community' AND attribution_source = 'community_adapter') "
                "ORDER BY event_id",
                (event["event_id"], second["event_id"]),
            ).fetchall()
            if expected_ids <= {row[0] for row in rows} or time.monotonic() >= deadline:
                break
            time.sleep(0.1)

        root_matches = False
        project_ids = {row[1] for row in rows}
        if len(project_ids) == 1:
            (project_id,) = project_ids
            if project_id and project_id.startswith("dir:"):
                root = db.execute(
                    "SELECT root_path FROM project WHERE project_id = ? AND kind = 'dir'",
                    (project_id,),
                ).fetchone()
                if root:
                    # The Router stores a canonical path. Compare folder identity,
                    # including on Windows with drive case or a verbatim prefix.
                    try:
                        root_matches = project.samefile(root[0])
                    except (OSError, ValueError):
                        pass
        if (len(rows) == 2 and {row[0] for row in rows} == expected_ids and root_matches
                and all(row[2:] == (1, "community", "community_adapter") for row in rows)):
            return
        pauses = db.execute(
            "SELECT from_ms, until_ms, resumed_ms FROM device_pause ORDER BY from_ms"
        ).fetchall()
    raise RuntimeError(
        "expected two distinct routed schema-v1 community events in SQLite. "
        f"Expected event IDs {sorted(expected_ids)!r} at timestamp_ms={event['timestamp_ms']}; "
        f"observed (event_id, project_id, schema_version, harness_id, attribution_source)={rows!r}, "
        f"project root matches fixture={root_matches}, "
        f"device pauses (from_ms, until_ms, resumed_ms)={pauses!r}"
    )


def shipped_executables(system):
    suffix = ".exe" if system == "Windows" else ""
    return [f"traction{name}{suffix}" for name in ("", "-daemon", "-tray", "-server")]


def signed_platform_evidence(system):
    state, tool = SIGNED_PLATFORMS[system]
    return {
        "platform_signing": state,
        "platform_verification": {"tool": tool, "result": "passed", "executables": shipped_executables(system)},
    }


def package_release(system, credentials, bin_dir, output, client_name, server_name, identity):
    cli, daemon, tray, server = shipped_executables(system)
    signing = {"platform_signing": "not_applicable" if system == "Linux" else "not_performed"}
    with tempfile.TemporaryDirectory(prefix="tr-package-") as work:
        scratch = Path(work)
        binaries = {name: scratch / name for name in (daemon, tray, server)}
        # Sign copies so subsequent builds cannot pick up signed Cargo outputs.
        for name, binary in binaries.items():
            shutil.copy2(bin_dir / name, binary)

        if credentials and system == "Darwin":
            release_signing.sign_macos(scratch, binaries.values(), credentials)
        elif credentials and system == "Windows":
            signtool = release_signing.sign_windows(scratch, binaries.values(), credentials)

        # Both public entry points carry the same signed bytes.
        binaries[cli] = binaries[daemon]
        if credentials and system == "Darwin":
            upload = scratch / "notarization.zip"
            write_archive(upload, binaries)
            signing["notarization"] = release_signing.notarize_macos(upload, credentials)

        contents = {
            client_name: (cli, daemon, tray),
            server_name: (server,),
        }
        source = scratch / "SOURCE.txt"
        source.write_text(source_offer(identity), encoding="ascii", newline="\n")
        legal = {"LICENSE": ROOT / "LICENSE", "NOTICE": ROOT / "NOTICE", "SOURCE.txt": source}
        checksums = {}
        for archive_name, members in contents.items():
            archive = scratch / archive_name
            write_archive(archive, {**{name: binaries[name] for name in members}, **legal})
            checksums[archive_name] = sha256(archive)
            unpacked = scratch / f"unpacked-{archive_name}"
            verify_and_unpack(archive, checksums[archive_name], unpacked)
            if credentials:
                for name in members:
                    if system == "Darwin":
                        release_signing.verify_macos(unpacked / name)
                    else:
                        release_signing.verify_windows(signtool, unpacked / name)

        if credentials:
            signing.update(signed_platform_evidence(system))
        for name in contents:
            shutil.copyfile(scratch / name, output / name)
    return checksums, signing


def build(target, output, *, signing="unsigned"):
    system, arch = TARGETS[target]
    machine = platform.machine().lower()
    machine = {"arm64": "aarch64", "amd64": "x86_64"}.get(machine, machine)
    if (platform.system(), machine) != (system, arch):
        raise ValueError(f"{target} requires a native {system} {arch} runner")
    identity = release_identity()
    policy = signing_policy(identity, signing)
    credentials = release_signing.take_credentials(system)
    seed = os.environ.pop("TRACTION_CI_SIGNING_SEED", "")
    if policy != "unsigned" and not seed:
        raise release_signing.SigningError("TRACTION_CI_SIGNING_SEED is required")
    if policy == "stable" and system in SIGNED_PLATFORMS and not credentials:
        raise release_signing.SigningError(f"native signing credentials are required on {system}")
    if policy != "stable" and credentials:
        raise release_signing.SigningError("native signing credentials are only used by the stable channel")
    if policy == "unsigned" and seed:
        raise release_signing.SigningError("unsigned rehearsals must run without the CI signing seed")
    version = identity["version"]
    output.mkdir(parents=True)
    exe = ".exe" if system == "Windows" else ""

    target_dir = Path.home() / ".cache" / "traction-cargo-target"
    bin_dir = target_dir / target / "release"
    env = os.environ | {
        "CARGO_TARGET_DIR": str(target_dir),
        "CARGO_INCREMENTAL": "0",
        "CARGO_PROFILE_DEV_DEBUG": "0",
    }
    env.pop("TRACTION_BUILD_STATEMENT", None)
    cargo = ["cargo", "build", "--locked", "--release", "--target", target]
    provenance = {"state": "self_built"}
    if seed:
        subprocess.run(
            [*cargo, "-p", "traction-core", "--bin", "traction-sign-build"],
            cwd=ROOT, env=env, check=True,
        )
        statement = subprocess.check_output(
            [bin_dir / f"traction-sign-build{exe}", version, identity["git_commit"], target],
            cwd=ROOT, env=env | {"TRACTION_CI_SIGNING_SEED": seed}, text=True,
        ).strip()
        env["TRACTION_BUILD_STATEMENT"] = statement
        provenance = {"state": "ci_signed", "statement": json.loads(statement)}

    subprocess.run(
        [*cargo, "-p", "traction-daemon", "-p", "traction-server",
         "--bin", "traction-daemon", "--bin", "traction-server"],
        cwd=ROOT, env=env, check=True,
    )
    subprocess.run(
        [*cargo, "--manifest-path", "crates/traction-tray/Cargo.toml", "--bin", "traction-tray"],
        cwd=ROOT, env=env, check=True,
    )

    client_name, server_name = archive_names(version, target)
    checksums, signing = package_release(system, credentials, bin_dir, output, client_name, server_name, identity)
    smoke_test(output / client_name, checksums[client_name], version, exe)
    evidence = {
        **identity,
        "signing_policy": policy,
        "target": target,
        "os": system,
        "os_version": platform.mac_ver()[0] if system == "Darwin" else platform.version(),
        "architecture": arch,
        **signing,
        "daemon_build_provenance": provenance,
        "authenticated_cli_smoke": "passed",
        "sha256": checksums,
    }
    (output / "evidence.json").write_text(json.dumps(evidence, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(evidence, indent=2))


def verify_signing_evidence(record, system, target):
    state = record.get("platform_signing")
    if state == ("not_applicable" if system == "Linux" else "not_performed"):
        if "platform_verification" not in record and "notarization" not in record:
            return
    if system in SIGNED_PLATFORMS:
        expected = signed_platform_evidence(system)
        if all(record.get(key) == value for key, value in expected.items()):
            if system == "Windows" and "notarization" not in record:
                return
            if system == "Darwin":
                try:
                    notarization = record["notarization"]
                    if notarization["status"] == "Accepted" and uuid.UUID(notarization["submission_id"]):
                        return
                except (KeyError, TypeError, ValueError, AttributeError):
                    pass
    raise ValueError(f"invalid platform signing evidence for {target}")


def homebrew_cask(version, checksums):
    targets = ("aarch64-apple-darwin", "x86_64-apple-darwin")
    arm, intel = (archive_names(version, target)[0] for target in targets)
    return f'''cask "traction" do
  version "{version}"
  on_arm do
    sha256 "{checksums[arm]}"
    url "{RELEASE_DOWNLOADS}/v{version}/{arm}"
  end
  on_intel do
    sha256 "{checksums[intel]}"
    url "{RELEASE_DOWNLOADS}/v{version}/{intel}"
  end
  name "Traction"
  desc "Passive time tracking for AI-assisted work"
  homepage "https://github.com/rubixnet/bounty"

  binary "traction"
  binary "traction-daemon"
  binary "traction-tray"

  caveats "Run traction install homebrew to set up this user. Run traction uninstall homebrew before brew uninstall."
end
'''


def source_offer(identity):
    commit = identity["git_commit"]
    return (f"Traction source revision: {commit}\n"
            f"{RELEASE_DOWNLOADS}/v{identity['version']}/{source_name(commit)}\n"
            "See release.json and SHA256SUMS for the source and archive hashes.\n")


def verify_archive_legal(path, identity):
    expected = {"LICENSE": (ROOT / "LICENSE").read_bytes(),
                "NOTICE": (ROOT / "NOTICE").read_bytes(),
                "SOURCE.txt": source_offer(identity).encode("ascii")}
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            files = {name: archive.read(name) for name in expected}
    else:
        with tarfile.open(path, "r:gz") as archive:
            files = {name: archive.extractfile(name).read() for name in expected}
    if files != expected:
        raise ValueError(f"{path.name} has incomplete or mismatched source and license notices")


def release_provenance(record, identity, target, policy):
    system = TARGETS[target][0]
    verify_signing_evidence(record, system, target)
    if policy == "unsigned":
        if record["daemon_build_provenance"]["state"] != "self_built":
            raise ValueError(f"unexpected signing evidence for unsigned rehearsal on {target}")
        return None
    expected_platform = (
        SIGNED_PLATFORMS[system][0] if policy == "stable" and system in SIGNED_PLATFORMS
        else "not_applicable" if system == "Linux" else "not_performed"
    )
    provenance = record["daemon_build_provenance"]
    if record["platform_signing"] != expected_platform or provenance["state"] != "ci_signed":
        raise ValueError(f"required signing evidence missing for {target}")
    statement = provenance.get("statement", {})
    if (
        (statement.get("version"), statement.get("git_commit"), statement.get("target_triple"))
        != (identity["version"], identity["git_commit"], target)
        or not re.fullmatch("[a-f0-9]{128}", statement.get("signature", ""))
    ):
        raise ValueError(f"invalid build statement for {target}")
    return statement


def verify_build_statements(statements):
    key = os.environ.get("TRACTION_CI_SIGNING_PUBLIC_KEY", "")
    if not re.fullmatch("[a-f0-9]{64}", key):
        raise release_signing.SigningError("TRACTION_CI_SIGNING_PUBLIC_KEY is required")
    subprocess.run(
        ["cargo", "run", "--locked", "-q", "-p", "traction-core", "--bin", "traction-sign-build",
         "--", "--verify", key], cwd=ROOT, input=json.dumps(statements), text=True, check=True,
    )


def publication_flags(identity, directory, fingerprint):
    if identity["tag"] is None or identity["worktree_dirty"]:
        raise ValueError("publication requires a clean tagged revision")
    channel = release_channel(identity["version"], identity["tag"])
    release_signing.verify_manifest(directory, fingerprint)
    sums = {}
    for line in (directory / "SHA256SUMS").read_text(encoding="ascii").splitlines():
        match = re.fullmatch(r"([a-f0-9]{64})  ([a-zA-Z0-9_.+-]+)", line)
        if not match or match[2] in sums:
            raise ValueError("invalid or duplicate checksum entry")
        sums[match[2]] = match[1]
    names = {name for target in TARGETS for name in archive_names(identity["version"], target)}
    expected = names | {"release.json", "LICENSE", "NOTICE", "traction.rb",
                        source_name(identity["git_commit"]), *INSTALLERS}
    if sums.keys() != expected:
        raise ValueError("release checksum entries do not match the expected assets")
    for name, digest in sums.items():
        verify_checksum(directory / name, digest)
    manifest = json.loads((directory / "release.json").read_bytes())
    if (any(manifest[key] != value for key, value in identity.items())
            or manifest.get("signing_policy") != channel):
        raise ValueError("assembled release identity or signing policy does not match the tag")
    records = {record["target"]: record for record in manifest["targets"]}
    if len(manifest["targets"]) != len(TARGETS) or records.keys() != TARGETS.keys():
        raise ValueError("release targets missing or duplicated")
    statements = [release_provenance(record, identity, target, channel) for target, record in records.items()]
    verify_build_statements(statements)
    return "--prerelease --latest=false" if channel == "beta" else ""


def assemble(identity, downloads, output, source_archive, *, signing="unsigned"):
    policy = signing_policy(identity, signing)
    output.mkdir(parents=True)
    records = []
    statements = []
    checksums = {}
    for target in TARGETS:
        source = downloads / f"{ARTIFACT_PREFIX}{target}"
        record = json.loads((source / "evidence.json").read_text(encoding="utf-8"))
        if record["target"] != target or any(record[key] != value for key, value in identity.items()):
            raise ValueError(f"release identity mismatch for {target}")
        if ((record["os"], record["architecture"]) != TARGETS[target]
                or record["authenticated_cli_smoke"] != "passed"):
            raise ValueError(f"missing native smoke evidence for {target}")
        if record.get("signing_policy", "unsigned") != policy:
            raise ValueError(f"signing policy mismatch for {target}")
        statement = release_provenance(record, identity, target, policy)
        if statement is not None:
            statements.append(statement)
        names = archive_names(identity["version"], target)
        if set(record["sha256"]) != set(names):
            raise ValueError(f"unexpected archive names for {target}")
        for name in names:
            archive = source / name
            checksums[name] = record["sha256"][name]
            verify_checksum(archive, checksums[name])
            verify_archive_legal(archive, identity)
            shutil.copyfile(archive, output / name)
        records.append(record)

    if statements:
        verify_build_statements(statements)

    name = source_name(identity["git_commit"])
    verify_source(source_archive, identity["git_commit"])
    shutil.copyfile(source_archive, output / name)
    for legal in ("LICENSE", "NOTICE"):
        shutil.copyfile(ROOT / legal, output / legal)
        checksums[legal] = sha256(output / legal)
    checksums[name] = sha256(output / name)
    manifest = output / "release.json"
    manifest.write_text(json.dumps({
        **identity, "signing_policy": policy, "targets": records, "corresponding_source": {"archive": name, "sha256": checksums[name]},
    }, indent=2) + "\n", encoding="utf-8")
    checksums[manifest.name] = sha256(manifest)
    for name in INSTALLERS:
        installer = output / name
        shutil.copyfile(ROOT / "scripts" / name, installer)
        checksums[name] = sha256(installer)
    cask = output / "traction.rb"
    cask.write_text(homebrew_cask(identity["version"], checksums), encoding="ascii", newline="\n")
    checksums[cask.name] = sha256(cask)
    (output / "SHA256SUMS").write_text(
        "".join(f"{checksum}  {name}\n" for name, checksum in sorted(checksums.items())),
        encoding="ascii", newline="\n",
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    native = commands.add_parser("build", help="build and smoke-test one native target")
    native.add_argument("target", choices=TARGETS)
    native.add_argument("output", type=Path)
    native.add_argument("--signing", choices=("signed", "unsigned"), default="unsigned")
    collect = commands.add_parser("assemble", help="verify and collect all four target artifacts")
    collect.add_argument("downloads", type=Path)
    collect.add_argument("output", type=Path)
    collect.add_argument("--signing", choices=("signed", "unsigned"), default="unsigned")
    ref = commands.add_parser("check-ref")
    ref.add_argument("--unsigned", action="store_true")
    for name in ("sign-manifest", "verify-manifest", "check-publication"):
        commands.add_parser(name).add_argument("output", type=Path)
    args = parser.parse_args()
    if args.command == "build":
        try:
            build(args.target, args.output, signing=args.signing)
        except release_signing.SigningError as error:
            parser.exit(1, f"release signing: {error}\n")
    elif args.command == "assemble":
        identity = release_identity()
        with tempfile.TemporaryDirectory(prefix="tr-source-asset-") as work:
            source = Path(work) / source_name(identity["git_commit"])
            build_source(identity["git_commit"], source)
            assemble(identity, args.downloads, args.output, source, signing=args.signing)
    elif args.command == "check-ref":
        print(check_workflow_ref(args.unsigned))
    else:
        fingerprint = os.environ.get("TRACTION_RELEASE_GPG_FINGERPRINT", "")
        try:
            if args.command == "sign-manifest":
                key = os.environ.pop("TRACTION_RELEASE_GPG_PRIVATE_KEY_BASE64", "")
                if not key:
                    raise release_signing.SigningError("TRACTION_RELEASE_GPG_PRIVATE_KEY_BASE64 is required")
                release_signing.sign_manifest(args.output, fingerprint, key)
            elif args.command == "check-publication":
                check_workflow_ref(False)
                print(publication_flags(release_identity(), args.output, fingerprint))
            else:
                release_signing.verify_manifest(args.output, fingerprint)
        except release_signing.SigningError as error:
            parser.exit(1, f"release signing: {error}\n")


if __name__ == "__main__":
    main()
