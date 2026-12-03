"""Tests for scripts/opencode_fixtures.py, driven only through its command line.

Run with: python3 -m unittest discover -s scripts -p 'test_*.py'

Seams:
- `--check --out DIR` / `--rescrub --out DIR`: validate and clean a fixture
  folder without calling `opencode`.
- capture preflight: missing npm / daemon / login must exit non-zero fast with
  one reason and write nothing.
"""

import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "opencode_fixtures.py"
COMMITTED = SCRIPT.parent.parent / "crates" / "traction-daemon" / "tests" / "data" / "opencode"
MAJORS = ["v1", "v2"]
SCENARIOS = [
    "normal-multi-tool",
    "tool-failure",
    "interrupted-turn",
    "api-error",
    "two-turns",
    "stop-resume-track",
]
SID = "ses_dc5c241bcffeMwy6dgwhD0DxNt"


def run(*args, timeout=60, env=None):
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args], capture_output=True, text=True, timeout=timeout, env=env
    )


def post(kind, **extra):
    return {"major": 1, "ts": 1, "kind": kind, "session_id": SID, "cwd": "<REPO>", **extra}


def db_for(major, users, assistants):
    if major == "v1":
        rows = [{"id": f"msg_u{i}", "session_id": SID, "data": {"role": "user"}} for i in range(users)]
        rows += [{"id": f"msg_a{i}", "session_id": SID, "data": {"role": "assistant"}} for i in range(assistants)]
        return {
            "sqlite_master": [{"type": "table", "name": "message", "tbl_name": "message", "sql": "CREATE TABLE message(id)"}],
            "tables": {"message": rows},
        }
    rows = [{"id": f"msg_u{i}", "session_id": SID, "type": "user", "data": {"text": "x"}} for i in range(users)]
    rows += [{"id": f"msg_a{i}", "session_id": SID, "type": "assistant", "data": {}} for i in range(assistants)]
    return {
        "sqlite_master": [{"type": "table", "name": "session_message", "tbl_name": "session_message", "sql": "CREATE TABLE session_message(id)"}],
        "tables": {"session_message": rows},
    }


def write_scenario(root: Path, major: str, name: str):
    d = root / major / name
    d.mkdir(parents=True)
    posts = [post("prompt", prompt="TRACTION-CANARY-" + name), post("turn_end")]
    if name == "stop-resume-track":
        posts += [post("pause"), post("resume")]
    (d / "posts.jsonl").write_text("".join(json.dumps(p) + "\n" for p in posts))
    (d / "db.json").write_text(json.dumps(db_for(major, 1, 2)))
    (d / "manifest.json").write_text(
        json.dumps(
            {
                "scenario": name,
                "major": major,
                "opencode_version": "1.19.6" if major == "v1" else "2.4.3",
                "captured_at": "2026-12-03",
                "os": "macos",
                "simulated": False,
                "model": "opencode/hy4-flash-free",
                "prompts": ["TRACTION-CANARY-" + name],
                "assistant_messages_after_first_turn": 2,
            }
        )
    )


def write_clean_fixtures(root: Path):
    for major in MAJORS:
        for name in SCENARIOS:
            write_scenario(root, major, name)


class CheckMode(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name) / "opencode"
        write_clean_fixtures(self.root)

    def tearDown(self):
        self.tmp.cleanup()

    def assert_check_fails(self, needle):
        r = run("--check", "--out", str(self.root))
        self.assertNotEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn(needle, r.stdout + r.stderr)

    def append(self, major, name, record):
        with open(self.root / major / name / "posts.jsonl", "a") as f:
            f.write(json.dumps(record) + "\n")

    def test_clean_fixtures_pass(self):
        r = run("--check", "--out", str(self.root))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_the_committed_fixtures_pass(self):
        r = run("--check", "--out", str(COMMITTED))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_missing_scenario_fails(self):
        shutil.rmtree(self.root / "v2" / "api-error")
        self.assert_check_fails("v2/api-error")

    def test_invalid_post_line_fails(self):
        with open(self.root / "v1" / "two-turns" / "posts.jsonl", "a") as f:
            f.write("{broken\n")
        self.assert_check_fails("line 3")

    def test_manifest_missing_key_fails(self):
        m = self.root / "v2" / "two-turns" / "manifest.json"
        data = json.loads(m.read_text())
        del data["opencode_version"]
        m.write_text(json.dumps(data))
        self.assert_check_fails("opencode_version")

    def test_db_without_sqlite_master_fails(self):
        (self.root / "v1" / "tool-failure" / "db.json").write_text(json.dumps({"tables": {}}))
        self.assert_check_fails("sqlite_master")

    def test_leftovers_fail_in_posts(self):
        for record, needle in [
            ({"cwd": "/Users/alice/repo"}, "home path"),
            ({"cwd": "C:\\Users\\alice\\repo"}, "home path"),
            ({"cwd": "/private/var/folders/ab/xyz/T/repo"}, "temp path"),
            ({"email": "alice@corp.com"}, "email"),
            ({"account_id": "acct-abc123"}, "account identifier"),
            ({"key": "sk-proj-abcdefghijklmnopqrstuvwxyz"}, "secret"),
            ({"authorization": "Bearer abcdefghijklmnopqrstuvwxyz"}, "secret"),
        ]:
            with self.subTest(needle=needle):
                shutil.rmtree(self.root)
                write_clean_fixtures(self.root)
                self.append("v1", "tool-failure", record)
                self.assert_check_fails(needle)

    def test_leftovers_fail_in_db_and_manifest(self):
        for file, needle in [("db.json", "home path"), ("manifest.json", "home path")]:
            with self.subTest(file=file):
                shutil.rmtree(self.root)
                write_clean_fixtures(self.root)
                p = self.root / "v2" / "api-error" / file
                data = json.loads(p.read_text())
                data["leak"] = "/home/alice/project"
                p.write_text(json.dumps(data))
                self.assert_check_fails(needle)

    def test_this_machines_username_and_hostname_fail(self):
        import getpass

        for value, label in [(getpass.getuser(), "username"), (socket.gethostname().split(".")[0], "hostname")]:
            if len(value) < 4:
                continue
            with self.subTest(label=label):
                shutil.rmtree(self.root)
                write_clean_fixtures(self.root)
                self.append("v1", "two-turns", {"note": f"made by {value}"})
                self.assert_check_fails(label)

    def test_missing_canary_fails(self):
        (self.root / "v1" / "tool-failure" / "posts.jsonl").write_text(json.dumps(post("turn_end")) + "\n")
        self.assert_check_fails("canary")

    def test_pause_without_resume_post_fails(self):
        p = self.root / "v2" / "stop-resume-track" / "posts.jsonl"
        lines = [l for l in p.read_text().splitlines() if '"resume"' not in l]
        p.write_text("\n".join(lines) + "\n")
        self.assert_check_fails("resume")

    def test_stop_track_that_stored_a_user_message_fails(self):
        (self.root / "v1" / "stop-resume-track" / "db.json").write_text(json.dumps(db_for("v1", 2, 2)))
        self.assert_check_fails("user message")

    def test_stop_track_that_made_a_model_call_fails(self):
        (self.root / "v2" / "stop-resume-track" / "db.json").write_text(json.dumps(db_for("v2", 1, 3)))
        self.assert_check_fails("model call")

    def test_a_prompt_post_for_the_stop_track_command_fails(self):
        self.append("v2", "stop-resume-track", post("prompt", prompt="TRACTION-CANARY-x"))
        self.assert_check_fails("prompt posts")

    def test_rescrub_cleans_in_place_and_is_idempotent(self):
        import getpass

        user = getpass.getuser()
        if len(user) < 4:
            self.skipTest("short user name")
        p = self.root / "v1" / "api-error" / "posts.jsonl"
        with open(p, "a") as f:
            f.write(json.dumps({"cwd": str(Path.home() / "x"), "who": user, "email": "a@corp.com"}) + "\n")
        d = self.root / "v1" / "api-error" / "db.json"
        data = json.loads(d.read_text())
        data["tables"]["message"][0]["data"]["note"] = f"hello {user}"
        d.write_text(json.dumps(data))
        r = run("--rescrub", "--out", str(self.root))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        body = p.read_text() + d.read_text()
        self.assertNotIn(user, body)
        self.assertNotIn("a@corp.com", body)
        self.assertIn("<HOME>", body)
        self.assertIn("<USER>", body)
        snapshot = (p.read_text(), d.read_text())
        self.assertEqual(run("--rescrub", "--out", str(self.root)).returncode, 0)
        self.assertEqual((p.read_text(), d.read_text()), snapshot)


class Preflight(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.out = self.dir / "out"
        self.auth = self.dir / "auth.json"
        self.auth.write_text("{}")
        self.daemon = self.dir / "daemon"
        self.daemon.write_text("")

    def tearDown(self):
        self.tmp.cleanup()

    def assert_fails(self, reason, *args):
        base = ["--out", str(self.out), "--auth", str(self.auth), "--daemon", str(self.daemon)]
        r = run(*base, *args, timeout=30)
        self.assertNotEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn(reason, r.stdout + r.stderr)
        self.assertFalse(self.out.exists(), "preflight failure must write nothing")

    def test_missing_npm(self):
        self.assert_fails("npm-missing", "--npm", str(self.dir / "no-npm"))

    def test_missing_daemon(self):
        self.daemon.unlink()
        self.assert_fails("daemon-missing", "--npm", sys.executable)

    def test_no_login(self):
        self.auth.unlink()
        self.assert_fails("not-logged-in", "--npm", sys.executable)


def load_script():
    import importlib.util

    spec = importlib.util.spec_from_file_location("opencode_fixtures_under_test", SCRIPT)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class SandboxCleanup(unittest.TestCase):
    """A failure while building a sandbox must leave no temp dir and no auth.json copy behind."""

    def setUp(self):
        self.mod = load_script()
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.scratch = self.dir / "scratch"
        self.scratch.mkdir()
        self.auth = self.dir / "fake-auth.json"  # never the real login
        self.auth.write_text('{"fake": true}')
        self.old_tempdir = tempfile.tempdir
        tempfile.tempdir = str(self.scratch)

    def tearDown(self):
        tempfile.tempdir = self.old_tempdir
        self.tmp.cleanup()

    def capture(self):
        return type("C", (), {"port": 1})()

    def test_failing_install_leaves_nothing(self):
        with self.assertRaises(Exception):
            self.mod.Sandbox(self.auth, self.dir / "no-daemon", self.dir / "no-opencode", self.capture())
        self.assertEqual(list(self.scratch.iterdir()), [])

    def test_close_removes_read_only_files(self):
        # git writes its objects read-only; on Windows a plain rmtree leaves them (and the sandbox) behind.
        box = self.mod.Sandbox.__new__(self.mod.Sandbox)
        box.root = self.scratch / "traction-opencode-ro"
        box.home = box.root / "home"
        box.env_key = None
        obj = box.root / "repo" / ".git" / "objects" / "ab" / "cdef"
        obj.parent.mkdir(parents=True)
        obj.write_text("x")
        obj.chmod(0o444)
        box.close()
        self.assertEqual(list(self.scratch.iterdir()), [])

    def test_failure_after_the_auth_copy_removes_the_copy(self):
        real_copy = self.mod.shutil.copyfile
        seen = []

        def copy_then_fail(src, dst, *a, **k):
            real_copy(src, dst, *a, **k)
            seen.append(Path(dst))
            raise OSError("forced")

        # A real, runnable stand-in daemon that "installs" successfully on every OS.
        if os.name == "nt":
            daemon = self.dir / "daemon.cmd"
            daemon.write_text("@exit /b 0\r\n")
        else:
            daemon = self.dir / "daemon"
            daemon.write_text("#!/bin/sh\nexit 0\n")
            daemon.chmod(0o755)
        self.mod.shutil.copyfile = copy_then_fail
        try:
            with self.assertRaises(OSError):
                self.mod.Sandbox(self.auth, daemon, self.dir / "opencode", self.capture())
        finally:
            self.mod.shutil.copyfile = real_copy
        self.assertEqual(len(seen), 1, "the auth copy happened")
        self.assertFalse(seen[0].exists())
        self.assertEqual(list(self.scratch.iterdir()), [])

    @unittest.skipIf(os.name == "nt", "uses sleep")
    def test_run_bounded_kills_the_process_group_on_an_exception(self):
        def boom(proc, sample):
            raise KeyboardInterrupt

        started = []
        real = self.mod.popen_group

        def spy(*a, **k):
            p = real(*a, **k)
            started.append(p)
            return p

        self.mod.popen_group = spy
        try:
            with self.assertRaises(KeyboardInterrupt):
                self.mod.run_bounded(["sleep", "60"], 30, dict(os.environ), self.dir, on_tick=boom)
        finally:
            self.mod.popen_group = real
        self.assertIsNotNone(started[0].poll())


if __name__ == "__main__":
    unittest.main()
