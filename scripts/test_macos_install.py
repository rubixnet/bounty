"""Exercise the published macOS one-liner with real LaunchAgents in an isolated home."""

import argparse
from contextlib import closing
import datetime
import http.client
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

from test_release_upgrade import bus_stop, check_doctor, check_purge, exercise_upgrade, installer_evidence, wait_for as wait_for_upgrade


DAEMON = "dev.traction.daemon"
TRAY = "dev.traction.tray"
LAUNCHCTL = "/bin/launchctl"
CANARY = "existing-config-value-for-receipt-test"
BLOCK_START = "# >>> traction >>>"


def run(*args, **kwargs):
    return subprocess.run(args, check=True, text=True, capture_output=True,
                          timeout=15, **kwargs).stdout.strip()


def install(base, tag, env, *, tampered=False):
    command = [
        "/bin/bash", "-o", "pipefail", "-c",
        'curl -fsSL "$TRACTION_RELEASE_BASE_URL/$1/install-macos.sh" | sh -s -- "$1"',
        "install-test", tag,
    ]
    health = None
    rejected = False
    start = time.monotonic()
    with subprocess.Popen(command, env=env | {"TRACTION_RELEASE_BASE_URL": base},
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as process:
        for line in process.stdout:
            print(line, end="", file=sys.stderr)
            if line.strip() == "Authenticated daemon health: ready":
                health = time.monotonic() - start
            elif "archive checksum did not match" in line:
                assert tampered
                rejected = True
        code = process.wait(timeout=15)
    if tampered:
        assert code != 0 and health is None and rejected
    else:
        assert code == 0 and health is not None
    return health


def launchctl(*args):
    return subprocess.run([LAUNCHCTL, *args], text=True, capture_output=True, timeout=10)


def wait_for(check):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if result := check():
            return result
        time.sleep(0.1)
    raise AssertionError(f"timed out awaiting {check.__name__}")


def agent_pid(domain, label, agents):
    output = run(LAUNCHCTL, "print", f"{domain}/{label}")
    path = re.search(r"^\s*path = (.+)$", output, re.MULTILINE)
    assert path and Path(path[1]).resolve() == (agents / f"{label}.plist").resolve()
    match = re.search(r"^\s*pid = (\d+)$", output, re.MULTILINE)
    return int(match[1]) if match else None


def bus_request(method, path, token=None, payload=None):
    with closing(http.client.HTTPConnection("127.0.0.1", 41937, timeout=2)) as connection:
        headers = {"Content-Type": "application/json"}
        if token is not None:
            headers["Authorization"] = f"Bearer {token}"
        connection.request(method, path, json.dumps(payload) if payload else None, headers)
        response = connection.getresponse()
        return response.status, json.loads(response.read())


def codex_record(kind, **payload):
    stamp = datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="milliseconds")
    return json.dumps({"timestamp": stamp, "type": kind, "payload": payload}) + "\n"


def harness_fixtures(home, bin_dir):
    bin_dir.mkdir(parents=True)
    for name, version in (("claude", "2.1.295"), ("opencode", "1.2.3")):
        program = bin_dir / name
        program.write_text(f"#!/bin/sh\nprintf '%s\\n' '{version}'\n")
        program.chmod(0o755)

    existing_hook = {"matcher": "startup", "hooks": [{"type": "command", "command": "true"}]}
    claude = home / ".claude/settings.json"
    claude.parent.mkdir()
    claude.write_text(json.dumps({
        "env": {"USER_SETTING": CANARY}, "hooks": {"SessionStart": [existing_hook]},
    }))
    opencode = home / ".config/opencode/opencode.json"
    opencode.parent.mkdir(parents=True)
    opencode.write_text('{"plugin":["unrelated-plugin"]}\n')

    project = home / "tracked-project"
    project.mkdir()
    now = datetime.datetime.now(datetime.timezone.utc)
    session = "be3da4cd-570a-4d5a-ad85-03e4a9154f42"
    rollout = home / ".codex/sessions" / now.strftime("%Y/%m/%d") / f"rollout-{now:%Y-%m-%dT%H-%M-%S}-{session}.jsonl"
    rollout.parent.mkdir(parents=True)
    rollout.write_text(codex_record("session_meta", id=session, cwd=str(project), originator="codex_cli_rs"))
    extra = home / "Codex second home"
    extra_rollout = extra / rollout.relative_to(home / ".codex")
    extra_rollout.parent.mkdir(parents=True)
    extra_rollout.write_bytes(rollout.read_bytes())
    data = home / ".traction"
    data.mkdir(mode=0o700, exist_ok=True)
    (data / "codex-homes.json").write_text(json.dumps({"extra": [str(extra)]}))
    return claude, existing_hook, opencode, project, rollout


def assert_harnesses_record(data, token, project, rollout):
    assert bus_request("POST", "/v1/hooks/claude-code", token, {
        "hook_event_name": "SessionStart", "cwd": str(project), "session_id": "macos-install-claude",
    })[0] == 200
    assert bus_request("POST", "/v1/hooks/opencode", token, {
        "kind": "prompt", "major": 1, "cwd": str(project), "session_id": "macos-install-opencode",
        "message_id": "message", "prompt": "test installed tracking",
    })[0] == 200

    extra = data.parent / "Codex second home" / rollout.relative_to(data.parent / ".codex")
    for path in (rollout, extra):
        with path.open("a") as stream:
            stream.write(codex_record("turn_context", cwd=str(project), turn_id="test-turn"))
            stream.write(codex_record("event_msg", type="task_started", turn_id="test-turn"))
            stream.write(codex_record("event_msg", type="task_complete", turn_id="test-turn"))

    def harness_events():
        uri = (data / "traction.db").as_uri() + "?mode=ro"
        with closing(sqlite3.connect(uri, uri=True)) as db:
            harnesses = {row[0] for row in db.execute("SELECT DISTINCT harness_id FROM project_event")}
            turns, = db.execute(
                "SELECT count(DISTINCT session_id) FROM project_event "
                "WHERE harness_id = 'codex-cli' AND event_type = 'TURN_END'"
            ).fetchone()
        return {"claude-code", "opencode", "codex-cli"}.issubset(harnesses) and turns == 2

    wait_for(harness_events)


def process_ids(program):
    if not program.exists():
        return ()
    proc = subprocess.run(["/usr/sbin/lsof", "-t", str(program.resolve())],
                          capture_output=True, text=True, timeout=5)
    return tuple(sorted({int(line) for line in proc.stdout.splitlines()}))


def exercise(base, tag, archive, target, home, domain, fixtures):
    data = home / ".traction"
    bin_dir = home / ".local/bin"
    agents = home / "Library/LaunchAgents"
    env = {
        "HOME": str(home), "SHELL": "/bin/zsh", "PATH": f"{bin_dir}:/usr/bin:/bin:/usr/sbin:/sbin",
        "NO_PROXY": "127.0.0.1",
    }
    original_size = archive.stat().st_size
    with archive.open("ab") as stream:
        stream.write(b"changed release bytes")
    try:
        install(base, tag, env, tampered=True)
        assert not any(path.exists() for path in (data, bin_dir, agents))
    finally:
        with archive.open("r+b") as stream:
            stream.truncate(original_size)

    claude, existing_hook, opencode, project, rollout = harness_fixtures(home, bin_dir)
    profile = home / ".zshrc"
    shell_entry = 'export USER_SETTING="keep me"\n'
    profile.write_text(shell_entry)
    agents.mkdir(parents=True)
    foreign = agents / "example.user.plist"
    foreign.write_bytes(plistlib.dumps({"Label": "example.user", "ProgramArguments": ["/usr/bin/true"]}))
    foreign_bytes = foreign.read_bytes()

    cold = install(base, tag, env)
    token = (data / "daemon.token").read_text().strip()
    assert bus_request("GET", "/v1/pause")[0] == 401
    status, body = bus_request("GET", "/v1/pause", token)
    assert status == 200 and not body["paused"]
    cli = bin_dir / "traction"
    assert run(cli, "pause-status", env=env) == "Tracking"
    check_doctor(cli, env)
    assert run(cli, "visual-proof", "status", env=env) == "visual proof: off"
    assert not any((data / name).exists() for name in ("visual_proof.json", "vault.key", "server.token"))
    assert run("/usr/bin/lipo", "-archs", cli) == target.split("-")[0].replace("aarch64", "arm64")

    jobs = [agents / f"{label}.plist" for label in (DAEMON, TRAY)]
    for job, name in zip(jobs, ("traction-daemon", "traction-tray"), strict=True):
        config = plistlib.loads(job.read_bytes())
        assert config["RunAtLoad"] and config["dev.traction.managed"]
        assert config["ProgramArguments"] == [str(bin_dir / name)]
        assert config["EnvironmentVariables"]["HOME"] == str(home)
    assert plistlib.loads(jobs[1].read_bytes())["LimitLoadToSessionType"] == "Aqua"
    daemon_pid = wait_for(lambda: agent_pid(domain, DAEMON, agents))
    tray_pid = wait_for(lambda: agent_pid(domain, TRAY, agents))
    assert_harnesses_record(data, token, project, rollout)

    receipt_file = data / "install-macos.json"
    receipt = receipt_file.read_text()
    assert stat.S_IMODE(receipt_file.stat().st_mode) == 0o600
    assert token not in receipt and CANARY not in receipt
    kinds = {entry["kind"] for entry in json.loads(receipt)["entries"]}
    assert kinds == {
        "binary", "login_file", "claude_hooks", "claude_backup", "command", "opencode_plugin", "token_block",
    }, kinds
    assert all(entry["origin"] == "created" for entry in json.loads(receipt)["entries"])
    merged = json.loads(claude.read_text())
    assert merged["env"]["USER_SETTING"] == CANARY and existing_hook in merged["hooks"]["SessionStart"]
    assert token not in claude.read_text()
    assert json.loads(opencode.read_text())["plugin"] == ["unrelated-plugin"]
    assert profile.read_text().startswith(shell_entry) and profile.read_text().count(BLOCK_START) == 1
    assert token not in profile.read_text()
    run("/bin/zsh", "-ic", 'test -n "$TRACTION_TOKEN"', env=env)
    plugin = opencode.parent / "plugins/traction.ts"
    installed = [profile, claude, opencode, plugin, receipt_file, data / "signing.key", *jobs]
    original = [path.read_bytes() for path in installed]

    install(base, tag, env)
    assert agent_pid(domain, DAEMON, agents) == daemon_pid
    assert agent_pid(domain, TRAY, agents) == tray_pid
    assert [path.read_bytes() for path in installed] == original
    assert foreign.read_bytes() == foreign_bytes

    later = json.loads(claude.read_text())
    later["env"]["LATER_EDIT"] = "preserved"
    claude.write_text(json.dumps(later))
    preview = run(cli, "uninstall", "--dry-run", env=env)
    assert all(str(path) in preview for path in (cli, claude, profile, plugin))
    for job in jobs:
        assert f"Disable and remove login entry: {job}" in preview.splitlines(), preview
    assert process_ids(bin_dir / "traction-daemon") == (daemon_pid,)
    assert process_ids(bin_dir / "traction-tray") == (tray_pid,)
    state = {path: path.read_bytes() for path in (data / "signing.key", data / "daemon.token")}
    run(cli, "uninstall", env=env)
    assert not process_ids(bin_dir / "traction-daemon") and not process_ids(bin_dir / "traction-tray")
    # lsof can no longer find a process by its executable once that file is gone.
    for pid in (daemon_pid, tray_pid):
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            continue
        raise AssertionError(f"process {pid} survived uninstall")
    assert launchctl("print", domain).returncode == 0, f"lost GUI domain {domain}"
    for label in (DAEMON, TRAY):
        service = f"{domain}/{label}"
        assert launchctl("print", service).returncode != 0, f"{service} still registered after uninstall"
    removed = [*jobs, receipt_file, plugin, cli, bin_dir / "traction-daemon", bin_dir / "traction-tray"]
    assert not any(path.exists() for path in removed)
    assert json.loads(claude.read_text()) == {
        "env": {"USER_SETTING": CANARY, "LATER_EDIT": "preserved"}, "hooks": {"SessionStart": [existing_hook]},
    }
    assert profile.read_text().rstrip() == shell_entry.rstrip()
    assert foreign.read_bytes() == foreign_bytes
    install(base, tag, env)
    assert all(path.read_bytes() == contents for path, contents in state.items())
    assert bus_request("GET", "/v1/pause", token)[0] == 200

    # The upgrade fixture deletes the receipt and edits managed hooks. Exercise owned removal first.
    if fixtures.is_dir():
        def command(version):
            return ["/bin/bash", "-o", "pipefail", "-c",
                    'curl -fsSL "$TRACTION_RELEASE_BASE_URL/$1/install-macos.sh" | sh -s -- "$1"',
                    "upgrade-test", version]

        exercise_upgrade(
            fixtures, archive.parent.parent, tag, command,
            lambda _: env | {"TRACTION_RELEASE_BASE_URL": base}, data, cli,
            lambda: process_ids(bin_dir / "traction-daemon"),
            [claude, profile, opencode, plugin, *jobs], receipt_file,
        )
        assert len(wait_for(lambda: process_ids(bin_dir / "traction-tray"))) == 1
        legacy = run(cli, "uninstall", "--dry-run", env=env)
        for job in jobs:
            assert f"Keep (review manually): {job} (no installer ownership record)" in legacy.splitlines(), legacy
    erased_key = check_purge(cli, data, env)
    install(base, tag, env)
    assert (data / "signing.key").read_bytes() != erased_key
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
    with socket.socket() as listener:
        listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        listener.bind(("127.0.0.1", 41937))

    manifest = json.loads((args.release / "release.json").read_text())
    tag = f"v{manifest['version']}"
    target = {"arm64": "aarch64-apple-darwin", "x86_64": "x86_64-apple-darwin"}[platform.machine()]
    record = next(entry for entry in manifest["targets"] if entry["target"] == target)
    name = f"traction-{tag}-{target}.tar.gz"
    fixtures = args.release / "upgrade-fixtures" / target
    evidence = installer_evidence(args.release, name, record, fixtures)
    if args.require_upgrade:
        assert fixtures.is_dir(), f"missing native upgrade fixtures: {fixtures}"
    # macOS Unix sockets have a 103-byte path limit. The system's per-user
    # temporary folder can already consume most of that with a nested home.
    with tempfile.TemporaryDirectory(prefix="tr-install-", dir="/tmp") as tmp:
        root = Path(tmp).resolve()
        home = root / "test & home"
        home.mkdir()
        assets = root / tag
        assets.mkdir()
        for asset in (name, "install-macos.sh", "SHA256SUMS"):
            shutil.copyfile(args.release / asset, assets / asset)
        with subprocess.Popen(
            [sys.executable, "-u", "-m", "http.server", "--bind", "127.0.0.1", "0"],
            cwd=root, stdout=subprocess.PIPE, text=True,
        ) as server:
            try:
                match = re.search(r"port (\d+)", server.stdout.readline())
                assert match, "loopback release mirror did not start"
                base = f"http://127.0.0.1:{match[1]}"
                cold = exercise(base, tag, assets / name, target, home, domain, fixtures)
            finally:
                server.terminate()
                bin_dir = home / ".local/bin"
                for pid in process_ids(bin_dir / "traction-daemon"):
                    if (home / ".traction/release-upgrade").exists():
                        os.kill(pid, signal.SIGKILL)
                    else:
                        bus_stop(home / ".traction", pid)
                for pid in process_ids(bin_dir / "traction-tray"):
                    os.kill(pid, signal.SIGTERM)
                wait_for_upgrade(lambda: not process_ids(bin_dir / "traction-daemon"))
                for label in (TRAY, DAEMON):
                    if launchctl("print", f"{domain}/{label}").returncode == 0:
                        agent_pid(domain, label, home / "Library/LaunchAgents")
                        run(LAUNCHCTL, "bootout", f"{domain}/{label}")

    report = {
        **evidence,
        "git_commit": manifest["git_commit"], "worktree_dirty": manifest["worktree_dirty"],
        "tag": tag, "os": platform.platform(), "arch": platform.machine(), "target": target,
        "collected_at_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "cold_seconds_to_authenticated_health": cold,
        "target_seconds": 15, "within_target": cold <= 15,
        "download": "fresh home and curl staging, loopback HTTP, warm runner disk, no WAN/TLS",
        "archive_bytes": (args.release / name).stat().st_size,
        "checks": ["altered archive refused", "matching executable architecture", "authenticated HTTP health", "doctor authenticated daemon",
                   "running daemon and Aqua Tray Helper", "real Claude, OpenCode and Codex ingestion",
                   "visual proof off and unpaired", "preserved shell, Harness and login entries",
                   "idempotent rerun and owner-only receipt", "preview, uninstall and reinstall",
                   "daemon and Tray Helper exited and both LaunchAgents unloaded"],
    }
    report["checks"].append("confirmed local purge and fresh identity on reinstall")
    if fixtures.is_dir():
        report["checks"].append("versioned upgrade, failed launch recovery, interrupted upgrade and retry")
    args.report.write_text(json.dumps(report, indent=2) + "\n")
    print(args.report.read_text(), end="")


if __name__ == "__main__":
    main()
