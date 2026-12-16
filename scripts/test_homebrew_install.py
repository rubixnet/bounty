"""Time and exercise the released Homebrew command with real Homebrew and LaunchAgents."""

import argparse
import itertools
import datetime
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import signal
import socket
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
from contextlib import closing

from release import RELEASE_DOWNLOADS, sha256, write_archive
from test_macos_install import (
    BLOCK_START, CANARY, DAEMON, LAUNCHCTL, TRAY, agent_pid, assert_harnesses_record,
    bus_request, harness_fixtures, launchctl, process_ids, run, wait_for,
)

from test_release_upgrade import check_doctor, check_purge, exercise_upgrade, installer_evidence

TAP = "rubixnet/traction/traction"
NAMES = ("traction", "traction-daemon", "traction-tray")
INSTALL = [
    "/bin/bash", "-o", "pipefail", "-c",
    'curl -fsSL "$TRACTION_RELEASE_BASE_URL/$1/install-homebrew.sh" | sh -s -- "$1"',
    "install-test",
]


def isolated_brew(prefix):
    source = Path(run("brew", "--repository"))
    (prefix / "bin").mkdir(parents=True)
    (prefix / "Library").mkdir()
    run("/bin/cp", "-R", "-c", source / "Library/Homebrew", prefix / "Library")
    shutil.copyfile(source / "bin/brew", prefix / "bin/brew")
    (prefix / "bin/brew").chmod(0o755)
    return run("brew", "--version")


def install(tag, env, *, expected_error=None):
    health = None
    start = time.monotonic()
    # LaunchAgents don't inherit stdout. The CI step bounds the Homebrew invocation.
    with subprocess.Popen(
        [*INSTALL, tag], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
    ) as process:
        output = []
        for line in process.stdout:
            print(line, end="", file=sys.stderr)
            output.append(line)
            if line.strip() == "Authenticated daemon health: ready":
                health = time.monotonic() - start
        code = process.wait()
    if expected_error:
        assert code != 0 and health is None and re.search(expected_error, "".join(output), re.IGNORECASE)
    else:
        assert code == 0 and health is not None
    return health


def other_package(prefix, env):
    folder = prefix / "Library/Taps/example/homebrew-control/Casks"
    folder.mkdir(parents=True)
    program = folder / "traction-test-control"
    program.write_text("#!/bin/sh\nprintf '%s\\n' 'unrelated package'\n")
    program.chmod(0o755)
    archive = folder / "control.tar.gz"
    write_archive(archive, {program.name: program})
    (folder / f"{program.name}.rb").write_text(f'''cask "{program.name}" do
  version "1.0"
  sha256 "{sha256(archive)}"
  url "{archive.as_uri()}"
  name "Unrelated test package"
  desc "Homebrew lifecycle control"
  homepage "https://example.com"
  binary "{program.name}"
end
''')
    # The first cask populates Homebrew metadata, which can be slow on Intel.
    # Keep this outside the timed install and stream brew's diagnostics to CI.
    print("Installing Homebrew control cask (120s timeout)", file=sys.stderr, flush=True)
    subprocess.run(["brew", "install", "--cask", f"example/control/{program.name}"],
                   env=env, check=True, timeout=120)
    return prefix / "bin" / program.name


def history(data):
    with closing(sqlite3.connect((data / "traction.db").as_uri() + "?mode=ro", uri=True)) as db:
        assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
        return db.execute("SELECT count(*) FROM project_event").fetchone()[0]


def exercise(tag, target, assets, prefix, home, domain, base, checksum_only, fixtures):
    env = {
        "HOME": str(home), "SHELL": "/bin/zsh", "PATH": f"{prefix}/bin:{home}/harness:/usr/bin:/bin:/usr/sbin:/sbin",
        "NO_PROXY": "127.0.0.1", "HOMEBREW_NO_ANALYTICS": "1",
        "HOMEBREW_NO_AUTO_UPDATE": "1", "HOMEBREW_NO_INSTALL_CLEANUP": "1",
        "HOMEBREW_CACHE": str(home / "brew-cache"), "TRACTION_RELEASE_BASE_URL": base,
    }
    assert run("brew", "--prefix", env=env) == str(prefix)
    assert run("brew", "--repository", env=env) == str(prefix)
    control = other_package(prefix, env)
    assert run(control) == "unrelated package"
    # Redirect only the release's curl requests. The published cask and its SHA pins stay intact.
    curl = prefix / "opt/curl/bin/curl"
    curl.parent.mkdir(parents=True)
    curl.write_text('''#!/bin/bash
args=()
for arg do
    case "$arg" in
        ''' + RELEASE_DOWNLOADS + '''/*) args+=("''' + base + '''/${arg#*/releases/download/}") ;;
        *) args+=("$arg") ;;
    esac
done
exec /usr/bin/curl "${args[@]}"
''')
    curl.chmod(0o755)
    env["HOMEBREW_FORCE_BREWED_CURL"] = "1"
    if checksum_only or fixtures.is_dir():
        # CI's own checksum-only artifacts can require interactive Gatekeeper approval.
        # Clear quarantine only in this isolated, Homebrew-verified fixture.
        fixture_bin = home / "fixture-bin"
        fixture_bin.mkdir()
        brew = fixture_bin / "brew"
        brew.write_text('''#!/bin/sh
set -eu
"$TRACTION_TEST_PREFIX/bin/brew" "$@"
case "$*" in
    "install --cask rubixnet/traction/traction"|"upgrade --cask rubixnet/traction/traction")
        if [ "${TRACTION_TEST_CLEAR_QUARANTINE:-}" = 1 ]; then
            for name in traction traction-daemon traction-tray; do
                file="$TRACTION_TEST_PREFIX/bin/$name"
                if /usr/bin/xattr -p com.apple.quarantine "$file" >/dev/null 2>&1; then
                    /usr/bin/xattr -d com.apple.quarantine "$file"
                fi
            done
        fi
        ;;
esac
''')
        brew.chmod(0o755)
        env |= {"PATH": f"{fixture_bin}:{env['PATH']}", "TRACTION_TEST_PREFIX": str(prefix),
                "TRACTION_TEST_CLEAR_QUARANTINE": str(int(checksum_only))}
    data = home / ".traction"
    agents = home / "Library/LaunchAgents"
    cli = prefix / "bin/traction"
    cask = assets / "traction.rb"
    original = cask.read_bytes()
    cask.write_bytes(original + b"# tampered cask\n")
    try:
        install(tag, env, expected_error="cask checksum did not match")
        assert not (prefix / "Library/Taps/rubixnet").exists()
    finally:
        cask.write_bytes(original)
    archive = assets / f"traction-{tag}-{target}.tar.gz"
    size = archive.stat().st_size
    with archive.open("ab") as stream:
        stream.write(b"tampered archive")
    try:
        install(tag, env | {"HOMEBREW_CACHE": str(home / "bad-brew-cache")},
                expected_error="SHA-?256 mismatch|different checksum")
        assert not any(path.exists() for path in (data, cli, agents))
        run("brew", "untap", "rubixnet/traction", env=env)
    finally:
        with archive.open("r+b") as stream:
            stream.truncate(size)

    claude, existing_hook, opencode, project, rollout = harness_fixtures(home, home / "harness")
    profile = home / ".zshrc"
    profile.write_text("export USER_SETTING=preserved\n")
    agents.mkdir(parents=True)
    foreign = agents / "example.user.plist"
    foreign.write_bytes(plistlib.dumps({"Label": "example.user", "ProgramArguments": ["/usr/bin/true"]}))
    cold = install(tag, env)

    assert run(cli, "--version", env=env) == f"traction {tag[1:]}"
    assert run(prefix / "bin/traction-daemon", "--version", env=env) == f"traction {tag[1:]}"
    assert run("/usr/bin/lipo", "-archs", cli) == {"aarch64": "arm64", "x86_64": "x86_64"}[target.split("-")[0]]
    assert not (home / ".local/bin").exists()
    assert all((prefix / "bin" / name).is_symlink() for name in NAMES)
    assert all((prefix / "bin" / name).resolve().parent == cli.resolve().parent for name in NAMES)
    assert run(cli, "pause-status", env=env) == "Tracking"
    check_doctor(cli, env)
    assert run(cli, "visual-proof", "status", env=env) == "visual proof: off"
    assert not any((data / name).exists() for name in ("visual_proof.json", "vault.key", "server.token"))
    token = (data / "daemon.token").read_text().strip()
    assert bus_request("GET", "/v1/pause")[0] == 401
    assert bus_request("GET", "/v1/pause", token)[0] == 200
    assert_harnesses_record(data, token, project, rollout)
    count = history(data)
    device_key = (data / "signing.key").read_bytes()
    jobs = [agents / f"{label}.plist" for label in (DAEMON, TRAY)]
    for job, binary in zip(jobs, NAMES[1:], strict=True):
        plist = plistlib.loads(job.read_bytes())
        assert plist["RunAtLoad"] and plist["dev.traction.managed"]
        assert plist["ProgramArguments"] == [str((prefix / "bin" / binary).resolve())]
        assert plist["EnvironmentVariables"]["HOME"] == str(home)
    assert plistlib.loads(jobs[1].read_bytes())["LimitLoadToSessionType"] == "Aqua"
    pids = [wait_for(lambda: agent_pid(domain, label, agents)) for label in (DAEMON, TRAY)]
    receipt = data / "install-homebrew.json"
    owned = json.loads(receipt.read_text())
    assert owned["homebrew"]["directory"] == str(cli.resolve().parent)
    assert {entry["kind"] for entry in owned["entries"]} == {
        "login_file", "command", "token_block", "claude_hooks", "claude_backup", "opencode_plugin",
    }
    assert stat.S_IMODE(receipt.stat().st_mode) == 0o600
    assert token not in receipt.read_text() and CANARY not in receipt.read_text()
    assert stat.S_IMODE(cask.stat().st_mode) & 0o444
    assert profile.read_text().count(BLOCK_START) == 1
    assert CANARY in claude.read_text() and token not in claude.read_text()
    run("/bin/zsh", "-ic", 'test -n "$TRACTION_TOKEN"', env=env)

    install(tag, env)
    assert [agent_pid(domain, label, agents) for label in (DAEMON, TRAY)] == pids
    assert json.loads(receipt.read_text()) == owned

    # Later user edits outside a managed fragment and edits to a managed file both survive.
    edited_command = claude.parent / "commands/stop-track.md"
    edited_command.write_text(edited_command.read_text() + "\nMy command edit\n")
    with profile.open("a") as stream:
        stream.write("export LATER_EDIT=preserved\n")
    plugin = opencode.parent / "plugins/traction.ts"
    preserved = {path: path.read_bytes() for path in (opencode, foreign, edited_command)}
    preview = run(cli, "uninstall", "--dry-run", env=env)
    assert f"brew uninstall --cask {TAP}" in preview
    assert str(edited_command) in preview and "Keep (review manually)" in preview
    assert [agent_pid(domain, label, agents) for label in (DAEMON, TRAY)] == pids
    assert json.loads(receipt.read_text()) == owned
    run(cli, "uninstall", env=env)
    assert all(launchctl("print", f"{domain}/{label}").returncode != 0 for label in (DAEMON, TRAY))
    with socket.socket() as probe:
        assert probe.connect_ex(("127.0.0.1", 41937)) != 0
    assert not any(path.exists() for path in [*jobs, receipt, plugin, claude.parent / "commands/resume-track.md"])
    assert not any((prefix / "bin" / name).is_symlink() for name in NAMES)
    assert not (prefix / "Caskroom/traction").exists()
    assert json.loads(claude.read_text()) == {
        "env": {"USER_SETTING": CANARY}, "hooks": {"SessionStart": [existing_hook]},
    }
    assert BLOCK_START not in profile.read_text()
    assert "LATER_EDIT=preserved" in profile.read_text()
    assert all(path.read_bytes() == contents for path, contents in preserved.items())
    assert run(control) == "unrelated package"
    assert run("brew", "list", "--cask", env=env) == control.name
    assert (data / "signing.key").read_bytes() == device_key
    assert (data / "daemon.token").read_text().strip() == token
    assert history(data) >= count > 0

    install(tag, env)
    assert history(data) >= count
    assert (data / "signing.key").read_bytes() == device_key
    assert bus_request("GET", "/v1/pause", token)[0] == 200
    assert run(control) == "unrelated package"
    assert all(path.read_bytes() == contents for path, contents in preserved.items())
    # Exercise a clean reinstall while the LaunchAgents are still owned.
    # The legacy upgrade fixture below deliberately removes their receipt.
    erased_key = check_purge(cli, data, env)
    assert not cli.is_file() and not any(path.exists() for path in jobs)
    install(tag, env)
    assert (data / "signing.key").read_bytes() != erased_key
    assert all(path.read_bytes() == contents for path, contents in preserved.items())
    assert_harnesses_record(data, (data / "daemon.token").read_text().strip(), project, rollout)

    if fixtures.is_dir():
        invocation = itertools.count()

        def upgrade_env(_):
            return env | {
                "HOMEBREW_CACHE": str(home / f"upgrade-cache-{next(invocation)}"),
                "TRACTION_TEST_CLEAR_QUARANTINE": "1",
            }

        exercise_upgrade(
            fixtures, assets.parent, tag, lambda version: [*INSTALL, version], upgrade_env,
            data, cli, lambda: process_ids(prefix / "bin/traction-daemon"),
            [claude, profile, opencode, foreign, edited_command], receipt,
        )
        assert len(wait_for(lambda: process_ids(prefix / "bin/traction-tray"))) == 1
        assert run(control) == "unrelated package"
        for job, binary in zip(jobs, NAMES[1:], strict=True):
            assert plistlib.loads(job.read_bytes())["ProgramArguments"] == [str((prefix / "bin" / binary).resolve())]
    run(cli, "uninstall", "homebrew", env=env)
    assert cli.is_file(), "the legacy command only removes user setup"
    run("brew", "uninstall", "--cask", TAP, env=env)
    run("brew", "untap", "rubixnet/traction", env=env)
    assert run("brew", "list", "--cask", env=env) == control.name
    return cold


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("--require-upgrade", action="store_true")
    args = parser.parse_args()
    assert os.geteuid() != 0 and platform.system() == "Darwin"
    domain = f"gui/{os.getuid()}"
    assert launchctl("print", domain).returncode == 0, "use a logged-in macOS desktop"
    assert all(launchctl("print", f"{domain}/{label}").returncode != 0 for label in (DAEMON, TRAY))
    with socket.socket() as probe:
        probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        probe.bind(("127.0.0.1", 41937))
    manifest = json.loads((args.release / "release.json").read_text())
    tag = f"v{manifest['version']}"
    target = {"arm64": "aarch64-apple-darwin", "x86_64": "x86_64-apple-darwin"}[platform.machine()]
    record = next(entry for entry in manifest["targets"] if entry["target"] == target)
    checksum_only = record["platform_signing"] == "not_performed"
    name = f"traction-{tag}-{target}.tar.gz"
    fixtures = args.release / "upgrade-fixtures" / target
    evidence = installer_evidence(args.release, name, record, fixtures)
    if args.require_upgrade:
        assert fixtures.is_dir(), f"missing native upgrade fixtures: {fixtures}"

    # Homebrew won't install under /tmp. Keep the isolated user there for the Unix socket path limit.
    with (tempfile.TemporaryDirectory(prefix="tr-brew-", dir=Path.home()) as brew_dir,
          tempfile.TemporaryDirectory(prefix="tr-homebrew-", dir="/tmp") as tmp):
        prefix = Path(brew_dir).resolve()
        brew_version = isolated_brew(prefix)
        root = Path(tmp).resolve()
        home = root / "test & home"
        home.mkdir()
        assets = root / tag
        assets.mkdir()
        for asset in (name, "install-homebrew.sh", "SHA256SUMS", "traction.rb"):
            shutil.copyfile(args.release / asset, assets / asset)
        with subprocess.Popen(
            [sys.executable, "-u", "-m", "http.server", "--bind", "127.0.0.1", "0"],
            cwd=root, stdout=subprocess.PIPE, text=True,
        ) as server:
            try:
                match = re.search(r"port (\d+)", server.stdout.readline())
                assert match, "loopback release mirror did not start"
                cold = exercise(tag, target, assets, prefix, home, domain,
                                f"http://127.0.0.1:{match[1]}", checksum_only, fixtures)
            finally:
                server.terminate()
                for program in ("traction-daemon", "traction-tray"):
                    for pid in process_ids(prefix / "bin" / program):
                        os.kill(pid, signal.SIGTERM)
                for label in (TRAY, DAEMON):
                    if launchctl("print", f"{domain}/{label}").returncode == 0:
                        agent_pid(domain, label, home / "Library/LaunchAgents")
                        run(LAUNCHCTL, "bootout", f"{domain}/{label}")

    report = {
        **evidence,
        "git_commit": manifest["git_commit"], "worktree_dirty": manifest["worktree_dirty"],
        "tag": tag, "os": platform.platform(), "arch": platform.machine(), "target": target,
        "homebrew": brew_version, "collected_at_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "quarantine": ("cleared on checksum-verified fixture executables only" if checksum_only
                       else "Homebrew default"),
        "cold_seconds_to_authenticated_health": cold,
        "target_seconds": 15, "within_target": cold <= 15,
        "download": "cold cask/archive cache, warm Homebrew API metadata, loopback HTTP, warm runner disk, no WAN/TLS",
        "archive_bytes": (args.release / name).stat().st_size,
        "checks": ["altered cask and archive refused", "native architecture and all three executables",
                   "authenticated HTTP health", "doctor authenticated daemon", "running daemon and Aqua Tray Helper",
                   "real Claude, OpenCode and Codex ingestion", "visual proof off and unpaired",
                   "idempotent rerun and owner-only receipt", "remove and reinstall via Homebrew",
                   "local history, device identity, edited config and unrelated cask preserved"],
    }
    report["checks"].append("confirmed local purge and fresh identity on reinstall")
    if fixtures.is_dir():
        report["checks"].append("versioned upgrade, failed launch recovery, interrupted upgrade and retry")
    args.report.write_text(json.dumps(report, indent=2) + "\n")
    print(args.report.read_text(), end="")


if __name__ == "__main__":
    main()
