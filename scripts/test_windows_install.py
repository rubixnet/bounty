"""Exercise the published x64 installer in a fresh standard Windows user profile."""

import argparse
from contextlib import closing
import csv
import ctypes
import datetime
import faulthandler
from functools import partial
import hashlib
import http.client
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time

from test_release_upgrade import check_doctor, check_purge, exercise_upgrade, installer_evidence

if sys.platform == "win32":
    import winreg

    POWERSHELL = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"


TARGET = "x86_64-pc-windows-msvc"
RUN_KEY = r"Software\Microsoft\Windows\CurrentVersion\Run"
ENV_KEY = "Environment"
PROGRAMS = ("traction.exe", "traction-daemon.exe", "traction-tray.exe")
LOGIN_NAMES = ("Traction Daemon", "Traction Tray")
CANARY = "original-configuration-value"
BOOTSTRAP = (
    '$tag = $env:TRACTION_TEST_TAG; '
    '$setup = Invoke-WebRequest -UseBasicParsing '
    '"$env:TRACTION_RELEASE_BASE_URL/$tag/install-windows.ps1" -ErrorAction Stop; '
    '& ([scriptblock]::Create([Text.Encoding]::UTF8.GetString($setup.RawContentStream.ToArray()))) $tag'
)


def run(*args, env=None):
    return subprocess.run(args, env=env, check=True, text=True, capture_output=True,
                          timeout=15).stdout.strip()


def terminate_installer_tree(bootstrap):
    # Keep PowerShell alive until taskkill can identify its descendants.
    deadline = time.monotonic() + 10

    def remaining():
        return max(0, deadline - time.monotonic())

    try:
        taskkill = subprocess.Popen(
            ["taskkill.exe", "/PID", str(bootstrap.pid), "/T", "/F"], stdin=subprocess.DEVNULL,
        )
        try:
            status = taskkill.wait(timeout=remaining())
        except subprocess.TimeoutExpired:
            taskkill.kill()
            raise
        if status:
            raise subprocess.CalledProcessError(status, taskkill.args)
    except (OSError, subprocess.SubprocessError) as error:
        print(f"Installer tree cleanup failed: {error}", file=sys.stderr, flush=True)

    try:
        if bootstrap.poll() is None:
            bootstrap.kill()
        bootstrap.wait(timeout=remaining())
    except (OSError, subprocess.SubprocessError) as error:
        print(f"Bootstrap cleanup failed: {error}", file=sys.stderr, flush=True)


def invoke_installer(base, tag, *, expect_error=None):
    env = os.environ | {"TRACTION_RELEASE_BASE_URL": base, "TRACTION_TEST_TAG": tag}

    def share_delete(path, flags):
        # Windows requires delete sharing when reopening a NamedTemporaryFile.
        return os.open(path, flags | getattr(os, "O_TEMPORARY", 0))

    # A daemon can outlive PowerShell while holding a copy of its stdout handle.
    # Tail a file with an independent read offset so we never wait for pipe EOF.
    health = None
    output = ""
    with tempfile.NamedTemporaryFile() as log, open(log.name, "rb", opener=share_delete) as reader:
        start = time.monotonic()
        result = subprocess.Popen(
            [POWERSHELL, "-NoProfile", "-NonInteractive", "-Command", BOOTSTRAP],
            env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
        )
        try:
            while True:
                code = result.poll()
                chunk = reader.read().decode(errors="replace")
                output += chunk
                if health is None and (chunk or code is not None):
                    # A read can end partway through a line. Match only complete lines.
                    complete = output if code is not None else output.rpartition("\n")[0]
                    if any(line.strip() == "Authenticated daemon health: ready" for line in complete.splitlines()):
                        health = time.monotonic() - start
                if chunk:
                    print(chunk, end="", file=sys.stderr, flush=True)
                if code is not None:
                    break
                elapsed = time.monotonic() - start
                if elapsed >= 90:
                    print(f"Installer timed out after {elapsed:.2f}s (PowerShell bootstrap PID {result.pid})",
                          file=sys.stderr, flush=True)
                    raise subprocess.TimeoutExpired(result.args, 90)
                time.sleep(0.025)
        finally:
            if result.poll() is None:
                terminate_installer_tree(result)
    if expect_error:
        assert code != 0 and health is None and expect_error in output, output
    else:
        assert code == 0 and health is not None, output
    return health


def registry_value(key, name):
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key) as handle:
        return winreg.QueryValueEx(handle, name)


def set_registry(key, name, value, value_type=None):
    if value_type is None:
        value_type = winreg.REG_SZ
    with winreg.CreateKey(winreg.HKEY_CURRENT_USER, key) as handle:
        winreg.SetValueEx(handle, name, 0, value_type, value)


def bus_request(method, path, token=None, payload=None):
    with closing(http.client.HTTPConnection("127.0.0.1", 41937, timeout=2)) as connection:
        headers = {"Content-Type": "application/json"}
        if token is not None:
            headers["Authorization"] = f"Bearer {token}"
        connection.request(method, path, json.dumps(payload) if payload else None, headers)
        response = connection.getresponse()
        return response.status, json.loads(response.read())


def wait_for(check, seconds=15):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.1)
    raise AssertionError(f"timed out waiting for {check.__name__}")


def codex_record(kind, **payload):
    stamp = datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="milliseconds")
    return json.dumps({"timestamp": stamp, "type": kind, "payload": payload}) + "\n"


def process_ids(program):
    # Executable path limits both assertions and cleanup to this install.
    env = os.environ | {"TRACTION_TEST_PROGRAM": str(program)}
    output = run(POWERSHELL, "-NoProfile", "-NonInteractive", "-Command",
                 "Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension("
                 "$env:TRACTION_TEST_PROGRAM)) -ErrorAction SilentlyContinue | "
                 "Where-Object { $_.Path -eq $env:TRACTION_TEST_PROGRAM } | "
                 "ForEach-Object { $_.Id }; exit 0", env=env)
    return tuple(int(line) for line in output.splitlines())


def assert_private_receipt(receipt):
    env = os.environ | {"TRACTION_TEST_RECEIPT": str(receipt)}
    run(POWERSHELL, "-NoProfile", "-NonInteractive", "-Command",
        "$acl = Get-Acl -LiteralPath $env:TRACTION_TEST_RECEIPT; "
        "$rules = @($acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])); "
        "$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User; "
        "if (!$acl.AreAccessRulesProtected -or $rules.Count -ne 1 -or "
        "$rules[0].IdentityReference -ne $sid) { exit 1 }", env=env)


def add_harness_fixtures(home):
    claude = home / ".claude/settings.json"
    claude.parent.mkdir()
    existing_hook = {"matcher": "startup", "hooks": [{"type": "command", "command": "ver"}]}
    claude.write_text(json.dumps({
        "env": {"USER_SETTING": CANARY}, "hooks": {"SessionStart": [existing_hook]},
    }), encoding="utf-8")
    opencode = home / ".config/opencode/opencode.json"
    opencode.parent.mkdir(parents=True)
    opencode.write_text('{"plugin":["unrelated-plugin"]}\n', encoding="utf-8")
    programs = home / "Harness Commands"
    programs.mkdir()
    (programs / "opencode.cmd").write_bytes(b"@echo off\r\necho 1.2.3\r\n")
    os.environ["PATH"] = str(programs) + os.pathsep + os.environ["PATH"]
    profile = home / "Documents/WindowsPowerShell/Microsoft.PowerShell_profile.ps1"
    profile.parent.mkdir(parents=True)
    profile.write_bytes("Set-Alias g git\r\n".encode("utf-16"))
    return claude, opencode, profile, existing_hook


def assert_harnesses_record(home, data, token):
    project = home / "Windows Project"
    project.mkdir()
    assert bus_request("POST", "/v1/hooks/claude-code", token, {
        "hook_event_name": "SessionStart", "cwd": str(project), "session_id": "windows-claude",
    })[0] == 200
    assert bus_request("POST", "/v1/hooks/opencode", token, {
        "kind": "prompt", "major": 1, "cwd": str(project), "session_id": "windows-opencode",
        "message_id": "message", "prompt": "test installed tracking",
    })[0] == 200

    now = datetime.datetime.now(datetime.timezone.utc)
    session = "be3da4cd-570a-4d5a-ad85-03e4a9154f42"
    rollout = home / ".codex/sessions" / now.strftime("%Y/%m/%d") / f"rollout-{now:%Y-%m-%dT%H-%M-%S}-{session}.jsonl"
    rollout.parent.mkdir(parents=True)
    rollout.write_text(codex_record("session_meta", id=session, cwd=str(project), originator="codex_cli_rs"),
                       encoding="utf-8")
    with rollout.open("a", encoding="utf-8") as stream:
        stream.write(codex_record("turn_context", cwd=str(project), turn_id="test-turn"))
        stream.write(codex_record("event_msg", type="task_started", turn_id="test-turn"))
        stream.write(codex_record("event_msg", type="task_complete", turn_id="test-turn"))

    def harness_events():
        uri = (data / "traction.db").as_uri() + "?mode=ro"
        with closing(sqlite3.connect(uri, uri=True)) as db:
            codex = set(db.execute(
                "SELECT event_type, attribution_source FROM project_event WHERE harness_id = 'codex-cli'"
            ))
            harnesses = {row[0] for row in db.execute("SELECT DISTINCT harness_id FROM project_event")}
        return {("PROMPT_SUBMIT", "harness_log"), ("TURN_END", "harness_log")} <= codex and {
            "claude-code", "opencode", "codex-cli",
        } <= harnesses

    wait_for(harness_events)


def exercise(base, tag, archive, home, desktop, fixtures):
    data = home / ".traction"
    bin_dir = home / ".local/bin"
    cli, daemon, tray = [bin_dir / name for name in PROGRAMS]
    claude, opencode, profile, existing_hook = add_harness_fixtures(home)
    set_registry(RUN_KEY, "Unrelated Startup", '"C:\\Other User App\\app.exe"')
    set_registry(ENV_KEY, "UnrelatedSetting", 42, winreg.REG_DWORD)

    original_size = archive.stat().st_size
    with archive.open("ab") as stream:
        stream.write(b"corrupted archive")
    invoke_installer(base, tag, expect_error="Archive checksum did not match")
    assert not data.exists() and not bin_dir.exists()
    with archive.open("r+b") as stream:
        stream.truncate(original_size)
    cold = invoke_installer(base, tag)

    token = (data / "daemon.token").read_text(encoding="ascii").strip()
    assert bus_request("GET", "/v1/pause")[0] == 401
    assert bus_request("GET", "/v1/pause", token)[0] == 200
    assert run(cli, "pause-status") == "Tracking"
    check_doctor(cli)
    assert run(cli, "visual-proof", "status") == "visual proof: off"
    assert not (data / "server.token").exists()
    assert registry_value(ENV_KEY, "TRACTION_TOKEN") == (token, winreg.REG_SZ)
    for login_name, program in zip(LOGIN_NAMES, (daemon, tray), strict=True):
        assert registry_value(RUN_KEY, login_name) == (f'"{program}"', winreg.REG_SZ)
    daemon_pids = wait_for(lambda: process_ids(daemon))
    tray_pids = wait_for(lambda: process_ids(tray)) if desktop else ()
    if desktop:
        log = data / "install-windows.log"
        wait_for(lambda: "traction-tray: tracking" in log.read_text(encoding="utf-8", errors="replace"))
        assert "tray_unavailable" not in log.read_text(encoding="utf-8", errors="replace")
    assert_harnesses_record(home, data, token)

    receipt_file = data / "install-windows.json"
    assert_private_receipt(receipt_file)
    receipt = receipt_file.read_text(encoding="utf-8")
    assert token not in receipt and CANARY not in receipt
    entries = json.loads(receipt)["entries"]
    by_kind = {}
    for entry in entries:
        assert entry["origin"] == "created", entry
        by_kind.setdefault(entry["kind"], set()).add(entry["path"])
    plugin = opencode.parent / "plugins/traction.ts"
    assert by_kind == {
        "binary": {str(bin_dir / name) for name in PROGRAMS},
        "login_value": {rf"HKCU\{RUN_KEY}\{name}" for name in LOGIN_NAMES},
        "token_value": {rf"HKCU\{ENV_KEY}\TRACTION_TOKEN"},
        "claude_hooks": {str(claude)},
        "claude_backup": {str(claude.with_suffix(".json.traction-backup"))},
        "command": {str(folder / name)
                    for folder in (claude.parent / "commands", opencode.parent / "command")
                    for name in ("stop-track.md", "resume-track.md")},
        "token_block": {str(profile)},
        "opencode_plugin": {str(plugin)},
    }, by_kind
    for entry in entries:
        if entry["kind"] == "binary":
            with Path(entry["path"]).open("rb") as binary:
                assert hashlib.file_digest(binary, "sha256").hexdigest() == entry["fingerprint"]["sha256"]
    merged = json.loads(claude.read_text(encoding="utf-8"))
    actual_hook_events = {
        event for event, groups in merged["hooks"].items()
        if any(hook.get("url") == "http://127.0.0.1:41937/v1/hooks/claude-code"
               for group in groups for hook in group["hooks"])
    }
    receipt_hooks = next(entry for entry in entries if entry["kind"] == "claude_hooks")
    assert len(actual_hook_events) == 13 and "WorktreeCreate" not in actual_hook_events
    assert set(receipt_hooks["fingerprint"]["hook_events"]) == actual_hook_events
    assert merged["env"]["USER_SETTING"] == CANARY and existing_hook in merged["hooks"]["SessionStart"]
    assert token not in claude.read_text(encoding="utf-8")
    assert json.loads(opencode.read_text(encoding="utf-8"))["plugin"] == ["unrelated-plugin"]
    shell_text = profile.read_bytes().decode("utf-16")
    assert shell_text.startswith("Set-Alias g git\r\n") and shell_text.count("# >>> traction >>>") == 1
    assert token not in shell_text
    run(POWERSHELL, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "RemoteSigned", "-Command",
        "Remove-Item Env:TRACTION_TOKEN -ErrorAction SilentlyContinue; "
        ". $env:TRACTION_TEST_PROFILE; if (!$env:TRACTION_TOKEN) { exit 1 }",
        env=os.environ | {"TRACTION_TEST_PROFILE": str(profile)})

    managed = [profile, claude, opencode, plugin, receipt_file, data / "signing.key"]
    original = [path.read_bytes() for path in managed]
    invoke_installer(base, tag)
    assert [path.read_bytes() for path in managed] == original
    assert process_ids(daemon) == daemon_pids
    if desktop:
        wait_for(lambda: process_ids(tray) == tray_pids)

    # Preserve edits even when the new login value still has Traction's executable name.
    foreign_login = '"C:\\Another Installation\\traction-daemon.exe"'
    set_registry(RUN_KEY, LOGIN_NAMES[0], foreign_login)
    set_registry(ENV_KEY, "TRACTION_TOKEN", 17, winreg.REG_DWORD)
    merged["hooks"]["SessionStart"][-1]["hooks"][0]["userEdit"] = True
    claude.write_text(json.dumps(merged), encoding="utf-8")
    edited = claude.read_bytes()
    invoke_installer(base, tag)
    assert registry_value(RUN_KEY, LOGIN_NAMES[0]) == (foreign_login, winreg.REG_SZ)
    assert registry_value(ENV_KEY, "TRACTION_TOKEN") == (17, winreg.REG_DWORD)
    assert registry_value(RUN_KEY, "Unrelated Startup")[0] == '"C:\\Other User App\\app.exe"'
    assert registry_value(ENV_KEY, "UnrelatedSetting") == (42, winreg.REG_DWORD)
    assert claude.read_bytes() == edited
    after = json.loads(receipt_file.read_text(encoding="utf-8"))["entries"]
    assert {entry["kind"] for entry in after if entry["origin"] == "modified"} == {
        "login_value", "token_value", "claude_hooks",
    }

    # Re-create the token value under Traction ownership after the edit test.
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, ENV_KEY, 0, winreg.KEY_SET_VALUE) as key:
        winreg.DeleteValue(key, "TRACTION_TOKEN")
    invoke_installer(base, tag)
    set_registry(RUN_KEY, LOGIN_NAMES[0], foreign_login)
    key_bytes = (data / "signing.key").read_bytes()
    preview = run(cli, "uninstall", "--dry-run")
    assert all(str(path) in preview for path in (cli, plugin, profile))
    assert bus_request("GET", "/v1/pause", token)[0] == 200
    assert process_ids(daemon)
    run(cli, "uninstall")
    wait_for(lambda: not list(bin_dir.glob(".traction-uninstall-*")))
    assert not process_ids(daemon) and not process_ids(tray)
    assert not any(path.exists() for path in (cli, daemon, tray, plugin, receipt_file))
    assert registry_value(RUN_KEY, LOGIN_NAMES[0]) == (foreign_login, winreg.REG_SZ)
    for subkey, value in ((RUN_KEY, LOGIN_NAMES[1]), (ENV_KEY, "TRACTION_TOKEN")):
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, subkey) as handle:
            assert value not in {winreg.EnumValue(handle, i)[0]
                                 for i in range(winreg.QueryInfoKey(handle)[1])}
    assert registry_value(ENV_KEY, "UnrelatedSetting") == (42, winreg.REG_DWORD)
    assert claude.read_bytes() == edited
    assert "# >>> traction >>>" not in profile.read_bytes().decode("utf-16")
    invoke_installer(base, tag)
    assert bus_request("GET", "/v1/pause", token)[0] == 200
    assert (data / "signing.key").read_bytes() == key_bytes

    # The upgrade fixture deletes the receipt and edits managed hooks. Exercise owned removal first.
    if fixtures.is_dir():
        set_registry(RUN_KEY, LOGIN_NAMES[0], f'"{daemon}"')
        set_registry(ENV_KEY, "TRACTION_TOKEN", token)
        exercise_upgrade(
            fixtures, archive.parent.parent, tag,
            lambda _: [POWERSHELL, "-NoProfile", "-NonInteractive", "-Command", BOOTSTRAP],
            lambda version: os.environ | {"TRACTION_RELEASE_BASE_URL": base, "TRACTION_TEST_TAG": version},
            data, cli, lambda: process_ids(daemon), [claude, opencode, profile, plugin], receipt_file,
        )
        assert registry_value(RUN_KEY, "Unrelated Startup")[0] == r'"C:\Other User App\app.exe"'
        assert registry_value(ENV_KEY, "UnrelatedSetting") == (42, winreg.REG_DWORD)
        if desktop:
            assert len(wait_for(lambda: process_ids(tray))) == 1
    erased_key = check_purge(cli, data)
    wait_for(lambda: not list(bin_dir.glob(".traction-uninstall-*")))
    invoke_installer(base, tag)
    assert (data / "signing.key").read_bytes() != erased_key
    return cold


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("--require-upgrade", action="store_true")
    parser.add_argument("--expected-sid")
    args = parser.parse_args()
    assert platform.system() == "Windows" and platform.machine() == "AMD64"
    assert not ctypes.windll.shell32.IsUserAnAdmin(), "run as a standard user"
    home = Path.home()
    if args.expected_sid:
        user, sid = next(csv.reader([run("whoami.exe", "/user", "/fo", "csv", "/nh")]))
        print(f"Standard user {user} ({sid}), profile {home}, working directory {Path.cwd()}", flush=True)
        assert sid == args.expected_sid, "scheduled task ran under the wrong account"
        with winreg.OpenKey(winreg.HKEY_USERS, sid):
            print("Standard user's registry hive is loaded", flush=True)
        faulthandler.dump_traceback_later(180, repeat=True)
    assert " " in str(home) and not (home / ".traction").exists(), "use a fresh user profile with spaces"
    assert all(name not in os.environ for name in ("CODEX_HOME", "CLAUDE_CONFIG_DIR", "XDG_CONFIG_HOME"))
    shell_window = ctypes.windll.user32.GetShellWindow
    shell_window.restype = ctypes.c_void_p
    desktop = bool(shell_window())
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 41937))

    manifest = json.loads((args.release / "release.json").read_text(encoding="utf-8"))
    tag = f"v{manifest['version']}"
    record = next(entry for entry in manifest["targets"] if entry["target"] == TARGET)
    name = f"traction-{tag}-{TARGET}.zip"
    fixtures = args.release / "upgrade-fixtures" / TARGET
    evidence = installer_evidence(args.release, name, record, fixtures)
    if args.require_upgrade:
        assert fixtures.is_dir(), f"missing native upgrade fixtures: {fixtures}"
    # Exercise write access to the new profile without tempfile's fallback to the working directory.
    with tempfile.TemporaryDirectory(prefix="traction cold release ", dir=home) as tmp:
        assets = Path(tmp) / tag
        assets.mkdir()
        for asset in (name, "install-windows.ps1", "SHA256SUMS"):
            shutil.copyfile(args.release / asset, assets / asset)
        handler = partial(SimpleHTTPRequestHandler, directory=tmp)
        with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                cold = exercise(f"http://127.0.0.1:{server.server_port}", tag, assets / name, home, desktop,
                                fixtures)
            finally:
                server.shutdown()
                thread.join()
                for program in (home / ".local/bin/traction-tray.exe", home / ".local/bin/traction-daemon.exe"):
                    for pid in process_ids(program):
                        subprocess.run(["taskkill.exe", "/PID", str(pid), "/F"], capture_output=True, timeout=10)

    report = {
        **evidence,
        "git_commit": manifest["git_commit"], "worktree_dirty": manifest["worktree_dirty"],
        "tag": tag, "os": platform.platform(), "arch": platform.machine(), "target": TARGET,
        "collected_at_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "cold_seconds_to_authenticated_health": cold,
        "target_seconds": 15, "within_target": cold <= 15,
        "download": "fresh Windows profile and staging, loopback HTTP, warm runner disk, no WAN/TLS",
        "archive_bytes": (args.release / name).stat().st_size,
        "tray": "started and authenticated" if desktop else "login registered, no desktop shell available",
        "checks": ["standard user profile with spaces", "altered archive refused", "authenticated HTTP health", "doctor authenticated daemon",
                   "Claude and OpenCode bus ingestion", "Codex rollout ingestion", "visual proof off and unpaired",
                   "preserved registry values and shared configuration", "idempotent rerun and owner-only receipt",
                   "preview, uninstall and reinstall"],
    }
    report["checks"].append("confirmed local purge and fresh identity on reinstall")
    if fixtures.is_dir():
        report["checks"].append("versioned upgrade, failed launch recovery, interrupted upgrade and retry")
    args.report.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(args.report.read_text(encoding="utf-8"), end="")


if __name__ == "__main__":
    main()
