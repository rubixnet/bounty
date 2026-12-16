"""Run the published Linux install pipeline as a fresh, regular systemd user."""

import argparse
import datetime
import http.client
import json
import os
import platform
import re
import shutil
import signal
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
from contextlib import closing
from pathlib import Path

from test_release_upgrade import check_doctor, check_purge, exercise_upgrade, installer_evidence


UNIT = "traction-daemon.service"
HOME = Path.home()
DATA = HOME / ".traction"
BIN = HOME / ".local/bin"
HARNESS_BIN = HOME / "harness-bin"
CONFIG = HOME / ".config"
CANARY = "existing-config-value-for-receipt-test"


def run(*args, **kwargs):
    return subprocess.run(args, check=True, text=True, capture_output=True, **kwargs).stdout.strip()


def install(base, tag, env, *, tampered=False):
    command = ["bash", "-o", "pipefail", "-c",
               'curl -fsSL "$TRACTION_RELEASE_BASE_URL/$1/install-linux.sh" | sh -s -- "$1"',
               "install-test", tag]
    start = time.monotonic()
    with subprocess.Popen(command, env=env | {"TRACTION_RELEASE_BASE_URL": base},
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as process:
        health = None
        lines = []
        for line in process.stdout:
            lines.append(line)
            if line.strip() == "Authenticated daemon health: ready":
                health = time.monotonic() - start
        output = "".join(lines)
        print(output, end="", file=sys.stderr)
        code = process.wait()
    if tampered:
        assert code != 0 and "checksum did not match" in output and health is None
        return None
    assert code == 0 and health is not None
    return health


def bus_request(method, path, token=None, payload=None):
    with closing(http.client.HTTPConnection("127.0.0.1", 41937, timeout=2)) as connection:
        headers = {"Content-Type": "application/json"}
        if token is not None:
            headers["Authorization"] = f"Bearer {token}"
        body = None if payload is None else json.dumps(payload)
        connection.request(method, path, body, headers)
        response = connection.getresponse()
        return response.status, json.loads(response.read())


def wait_for(check):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if result := check():
            return result
        time.sleep(0.1)
    raise AssertionError("timed out awaiting live install evidence")


def process_ids(program):
    pids = []
    for proc in Path("/proc").iterdir():
        if proc.name.isdecimal():
            try:
                if (proc / "exe").readlink() == program:
                    pids.append(int(proc.name))
            except OSError:
                pass
    return pids


def harness_fixtures():
    HARNESS_BIN.mkdir()
    for name, version in [("claude", "2.1.295"), ("opencode", "1.2.3")]:
        program = HARNESS_BIN / name
        program.write_text(
            "#!/bin/sh\n"
            '[ "$#" -eq 1 ] && [ "$1" = "--version" ] || exit 1\n'
            ': > "$0.invoked"\n'
            f"printf '%s\\n' '{version}'\n"
        )
        program.chmod(0o755)
    profiles = HOME / ".bashrc"
    with profiles.open("a") as file:
        file.write("\n# existing profile content\n")
    claude = HOME / ".claude/settings.json"
    claude.parent.mkdir()
    claude.write_text(json.dumps({"env": {"USER_SETTING": CANARY}}))
    opencode = CONFIG / "opencode/opencode.json"
    opencode.parent.mkdir(parents=True)
    opencode.write_text('{"plugin":["unrelated-plugin"]}\n')
    return profiles, claude, opencode


def codex_record(kind, **payload):
    stamp = datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="milliseconds")
    return json.dumps({"timestamp": stamp, "type": kind, "payload": payload}) + "\n"


def seed_codex():
    project = HOME / "tracked-project"
    project.mkdir()
    now = datetime.datetime.now(datetime.timezone.utc)
    folder = HOME / ".codex/sessions" / now.strftime("%Y/%m/%d")
    folder.mkdir(parents=True)
    session = "5cda9947-d8de-4fdc-83ed-03517cf578d8"
    rollout = folder / f"rollout-{now:%Y-%m-%dT%H-%M-%S}-{session}.jsonl"
    rollout.write_text(codex_record("session_meta", id=session, cwd=str(project),
                                    originator="codex_cli_rs"))
    return project, rollout


def assert_harnesses_record(token, project, rollout):
    assert bus_request("POST", "/v1/hooks/claude-code", token, {
        "hook_event_name": "SessionStart", "cwd": str(project), "session_id": "linux-install-claude",
    })[0] == 200
    assert bus_request("POST", "/v1/hooks/opencode", token, {
        "kind": "prompt", "major": 1, "cwd": str(project), "session_id": "linux-install-opencode",
        "message_id": "message", "prompt": "test installed tracking",
    })[0] == 200

    with rollout.open("a") as stream:
        stream.write(codex_record("turn_context", cwd=str(project), turn_id="test-turn"))
        stream.write(codex_record("event_msg", type="task_started", turn_id="test-turn"))
        stream.write(codex_record("event_msg", type="task_complete", turn_id="test-turn"))

    def tracked():
        with closing(sqlite3.connect(f"file:{DATA / 'traction.db'}?mode=ro", uri=True)) as db:
            harnesses = {row[0] for row in db.execute("SELECT DISTINCT harness_id FROM project_event")}
        return {"claude-code", "opencode", "codex-cli"}.issubset(harnesses)

    wait_for(tracked)


def exercise(base, tag, env, archive_path, fixtures):
    # A changed download is refused before executable, state or login files exist.
    with archive_path.open("ab") as archive:
        archive.write(b"changed release bytes")
    try:
        install(base, tag, env, tampered=True)
        assert not any(path.exists() for path in (DATA, BIN, CONFIG / "systemd", CONFIG / "autostart"))
    finally:
        with archive_path.open("r+b") as archive:
            archive.truncate(archive.seek(0, os.SEEK_END) - len(b"changed release bytes"))

    profile, claude, opencode = harness_fixtures()
    project, rollout = seed_codex()
    env = env | {"PATH": f"{HARNESS_BIN}:{env['PATH']}"}
    markers = [HARNESS_BIN / f"{name}.invoked" for name in ("claude", "opencode")]
    assert not any(marker.exists() for marker in markers), "unexpected probe before cold install"
    assert not BIN.exists(), "the cold installer must create ~/.local/bin"
    cold = install(base, tag, env)
    for marker in markers:
        assert marker.is_file(), f"cold install did not run {marker.stem} --version"
    token = (DATA / "daemon.token").read_text().strip()
    assert bus_request("GET", "/v1/pause")[0] == 401
    status, body = bus_request("GET", "/v1/pause", token)
    assert status == 200 and not body["paused"]
    assert run(BIN / "traction", "pause-status", env=env) == "Tracking"
    check_doctor(BIN / "traction", env)
    assert run("systemctl", "--user", "is-enabled", UNIT, env=env) == "enabled"
    assert run("systemctl", "--user", "is-active", UNIT, env=env) == "active"
    assert len(process_ids(BIN / "traction-daemon")) == 1
    assert not process_ids(BIN / "traction-tray")
    assert not (DATA / "visual_proof.json").exists() and not (DATA / "server.token").exists()
    assert run(BIN / "traction", "visual-proof", "status", env=env) == "visual proof: unsupported(wayland)"
    assert_harnesses_record(token, project, rollout)

    receipt_file = DATA / "install-linux.json"
    receipt = receipt_file.read_text()
    assert stat.S_IMODE(receipt_file.stat().st_mode) == 0o600
    assert token not in receipt and CANARY not in receipt
    assert {entry["kind"] for entry in json.loads(receipt)["entries"]} == {
        "binary", "login_file", "login_link", "claude_hooks", "claude_backup", "command",
        "opencode_plugin", "token_block",
    }
    assert all(entry["origin"] == "created" for entry in json.loads(receipt)["entries"])
    assert json.loads(claude.read_text())["env"]["USER_SETTING"] == CANARY
    assert json.loads(opencode.read_text())["plugin"] == ["unrelated-plugin"]
    plugin = CONFIG / "opencode/plugins/traction.ts"
    desktop = CONFIG / "autostart/traction-tray.desktop"
    installed = [profile, claude, plugin, desktop, receipt_file, DATA / "signing.key"]
    original = [path.read_bytes() for path in installed]

    # Hold the X server across both invocations so the second must reuse the tray lock.
    with subprocess.Popen(["Xvfb", ":99", "-screen", "0", "1024x768x24", "-nolisten", "tcp"],
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as xvfb:
        try:
            graphical = env | {"DISPLAY": ":99"}
            wait_for(lambda: Path("/tmp/.X11-unix/X99").exists())
            install(base, tag, graphical)
            tray = wait_for(lambda: process_ids(BIN / "traction-tray"))
            assert len(tray) == 1
            install(base, tag, graphical)
            assert process_ids(BIN / "traction-tray") == tray
            assert len(process_ids(BIN / "traction-daemon")) == 1
            assert [path.read_bytes() for path in installed] == original

            cli = BIN / "traction"
            daemon = BIN / "traction-daemon"
            tray_program = BIN / "traction-tray"
            unit = CONFIG / "systemd/user" / UNIT
            wants = unit.parent / "default.target.wants" / UNIT
            preview = run(cli, "uninstall", "--dry-run", env=graphical)
            assert all(str(path) in preview for path in (cli, unit, wants, desktop, plugin))
            assert process_ids(daemon) and process_ids(tray_program)
            key = (DATA / "signing.key").read_bytes()
            run(cli, "uninstall", env=graphical)
            assert not process_ids(daemon) and not process_ids(tray_program)
            assert not any(path.exists() or path.is_symlink() for path in (
                cli, daemon, tray_program, unit, wants, desktop, plugin, receipt_file,
            ))
            for state in ("is-enabled", "is-active"):
                assert subprocess.run(["systemctl", "--user", state, UNIT], env=env,
                                      capture_output=True).returncode != 0
            assert json.loads(claude.read_text()) == {"env": {"USER_SETTING": CANARY}}
            assert json.loads(opencode.read_text()) == {"plugin": ["unrelated-plugin"]}
            assert "existing profile content" in profile.read_text() and ">>> traction >>>" not in profile.read_text()
            install(base, tag, graphical)
            assert bus_request("GET", "/v1/pause", token)[0] == 200
            assert (DATA / "signing.key").read_bytes() == key

            # The upgrade fixture deletes the receipt and edits managed hooks. Exercise owned removal first.
            if fixtures.is_dir():
                def command(version):
                    return ["bash", "-o", "pipefail", "-c",
                            'curl -fsSL "$TRACTION_RELEASE_BASE_URL/$1/install-linux.sh" | sh -s -- "$1"',
                            "upgrade-test", version]

                exercise_upgrade(
                    fixtures, archive_path.parent.parent, tag, command,
                    lambda _: graphical | {"TRACTION_RELEASE_BASE_URL": base},
                    DATA, BIN / "traction", lambda: process_ids(BIN / "traction-daemon"),
                    [claude, profile, opencode, plugin, desktop], receipt_file,
                )
                assert len(wait_for(lambda: process_ids(BIN / "traction-tray"))) == 1
            erased_key = check_purge(BIN / "traction", DATA, graphical)
            install(base, tag, graphical)
            assert (DATA / "signing.key").read_bytes() != erased_key
        finally:
            for pid in process_ids(BIN / "traction-tray"):
                os.kill(pid, signal.SIGTERM)
            xvfb.terminate()
    return cold


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("--require-upgrade", action="store_true")
    args = parser.parse_args()
    assert os.geteuid() != 0 and platform.system() == "Linux" and platform.machine() == "x86_64"
    assert not (DATA.exists() or BIN.exists()), "use a fresh, isolated Linux user profile"
    manifest = json.loads((args.release / "release.json").read_text())
    tag = f"v{manifest['version']}"
    target = "x86_64-unknown-linux-gnu"
    name = f"traction-{tag}-{target}.tar.gz"
    record = next(entry for entry in manifest["targets"] if entry["target"] == target)
    fixtures = args.release / "upgrade-fixtures" / target
    evidence = installer_evidence(args.release, name, record, fixtures)
    if args.require_upgrade:
        assert fixtures.is_dir(), f"missing native upgrade fixtures: {fixtures}"
    env = {key: value for key, value in os.environ.items() if key not in ("DISPLAY", "WAYLAND_DISPLAY")}
    env |= {"NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1"}
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / tag).mkdir()
        for asset in (name, "install-linux.sh", "SHA256SUMS"):
            shutil.copyfile(args.release / asset, root / tag / asset)
        archive = root / tag / name
        with subprocess.Popen([sys.executable, "-u", "-m", "http.server", "--bind", "127.0.0.1", "0"],
                              cwd=root, stdout=subprocess.PIPE, text=True) as server:
            try:
                match = re.search(r"port (\d+)", server.stdout.readline())
                assert match, "loopback release mirror did not start"
                base = f"http://127.0.0.1:{match[1]}"
                cold = exercise(base, tag, env, archive, fixtures)
            finally:
                server.terminate()
    report = {
        **evidence,
        "git_commit": manifest["git_commit"], "worktree_dirty": manifest["worktree_dirty"],
        "target": target, "tag": tag, "os": platform.platform(),
        "arch": platform.machine(), "collected_at_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "cold_seconds_to_authenticated_health": cold,
        "target_seconds": 15, "within_target": cold <= 15,
        "download": "fresh client staging, curl without a cache, local HTTP, no WAN/TLS, runner disk warm",
        "archive_bytes": (args.release / name).stat().st_size,
        "checks": ["altered archive refused", "systemd user unit active and enabled", "authenticated HTTP health", "doctor authenticated daemon",
                   "headless Harness tracking", "visual proof off and unpaired", "X11 Tray Helper",
                   "idempotent reinstall and receipt", "preview, uninstall and reinstall"],
    }
    report["checks"].append("confirmed local purge and fresh identity on reinstall")
    if fixtures.is_dir():
        report["checks"].append("versioned upgrade, failed launch recovery, interrupted upgrade and retry")
    args.report.write_text(json.dumps(report, indent=2) + "\n")
    print(args.report.read_text(), end="")


if __name__ == "__main__":
    main()
