"""Tests for scripts/codex_fixtures.py, driven only through its command line.

Run with: python3 -m unittest discover -s scripts -p 'test_*.py'

Seams:
- `--check --out DIR` / `--rescrub --out DIR`: validate and clean a fixture
  folder without calling `codex`.
- capture preflight: `--codex PROG --out DIR` with fake `codex` programs; must
  exit non-zero fast with one reason and write nothing.
"""

import json
import os
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "codex_fixtures.py"
COMMITTED = SCRIPT.parent.parent / "crates" / "traction-daemon" / "tests" / "data" / "codex"
SCENARIOS = [
    "normal-multi-tool",
    "tool-failure",
    "apply-patch",
    "interrupted-turn",
    "api-error",
    "cwd-change",
    "two-turns",
]
THREAD = "01a232f6-5b64-7a33-bb63-685f99c9ea37"


def run(*args, timeout=60, env=None):
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args],
        capture_output=True,
        text=True,
        timeout=timeout,
        env=env,
    )


def rollout(name):
    return f"rollout-2026-12-02T00-25-36-{THREAD}.jsonl"


def write_clean_fixtures(root: Path):
    for name in SCENARIOS:
        d = root / name / "rollouts"
        d.mkdir(parents=True)
        (root / name / "manifest.json").write_text(
            json.dumps(
                {
                    "scenario": name,
                    "codex_version": "0.169.0",
                    "captured_at": "2026-12-02",
                    "os": "macos",
                    "simulated": False,
                    "originators": ["codex_exec"],
                }
            )
        )
        lines = [
            {"type": "session_meta", "payload": {"id": THREAD, "cwd": "<REPO>", "originator": "codex_exec",
                                                 "creator_account_id": "<REDACTED>"}},
            {"type": "response_item", "payload": {"type": "message", "role": "user",
                                                  "content": [{"type": "input_text", "text": "TRACTION-CANARY-" + name}]}},
        ]
        (d / rollout(name)).write_text("".join(json.dumps(l) + "\n" for l in lines))


class CheckMode(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name) / "codex"
        write_clean_fixtures(self.root)

    def tearDown(self):
        self.tmp.cleanup()

    def append(self, name, record):
        with open(self.root / name / "rollouts" / rollout(name), "a") as f:
            f.write(json.dumps(record) + "\n")

    def assert_check_fails(self, needle):
        r = run("--check", "--out", str(self.root))
        self.assertNotEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn(needle, r.stdout + r.stderr)

    def test_clean_fixtures_pass(self):
        r = run("--check", "--out", str(self.root))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_the_committed_fixtures_pass(self):
        r = run("--check", "--out", str(COMMITTED))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_missing_scenario_fails(self):
        (self.root / "api-error" / "rollouts" / rollout("api-error")).unlink()
        (self.root / "api-error" / "rollouts").rmdir()
        (self.root / "api-error" / "manifest.json").unlink()
        (self.root / "api-error").rmdir()
        self.assert_check_fails("api-error")

    def test_invalid_rollout_line_fails(self):
        with open(self.root / "cwd-change" / "rollouts" / rollout("cwd-change"), "a") as f:
            f.write("{broken\n")
        self.assert_check_fails("line 3")

    def test_manifest_missing_originators_fails(self):
        m = self.root / "two-turns" / "manifest.json"
        data = json.loads(m.read_text())
        del data["originators"]
        m.write_text(json.dumps(data))
        self.assert_check_fails("originators")

    def test_leftovers_fail(self):
        for record, needle in [
            ({"cwd": "/Users/alice/repo"}, "home path"),
            ({"cwd": "C:\\Users\\alice\\repo"}, "home path"),
            ({"cwd": "/var/folders/ab/xyz/T/repo"}, "temp path"),
            ({"email": "alice@corp.com"}, "email"),
            ({"creator_user_id": "user-abc123"}, "account identifier"),
            ({"tokens": {"refresh_token": "rt_abc"}}, "account identifier"),
            ({"key": "sk-proj-abcdefghijklmnopqrstuvwxyz"}, "secret"),
            ({"image_url": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB"}, "image payload"),
            ({"encrypted_content": "gAAAAABpZ2xvYmFs"}, "encrypted blob"),
            ({"text": "<timezone>Europe/Paris</timezone>"}, "timezone"),
            ({"timezone": "Europe/Paris"}, "timezone"),
        ]:
            with self.subTest(needle=needle, record=record):
                write_clean_fixtures(Path(self.tmp.name) / "fresh")
                self.root = Path(self.tmp.name) / "fresh"
                self.append("tool-failure", record)
                self.assert_check_fails(needle)
                for p in sorted(self.root.rglob("*"), reverse=True):
                    p.rmdir() if p.is_dir() else p.unlink()
                self.root.rmdir()

    def test_missing_canary_fails(self):
        (self.root / "tool-failure" / "rollouts" / rollout("tool-failure")).write_text(
            json.dumps({"type": "session_meta"}) + "\n"
        )
        self.assert_check_fails("canary")

    def test_a_non_rollout_file_name_fails(self):
        (self.root / "two-turns" / "rollouts" / "notes.jsonl").write_text("{}\n")
        self.assert_check_fails("rollout-*.jsonl")

    def test_rescrub_cleans_in_place_and_is_idempotent(self):
        self.append(
            "apply-patch",
            {"type": "response_item", "payload": {
                "type": "message", "role": "user", "content": [
                    {"type": "input_text", "text": "<environment_context><timezone>Asia/Tokyo</timezone>"},
                    {"type": "input_image", "image_url": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB"},
                ]}},
        )
        self.append("apply-patch", {"type": "world_state", "payload": {"timezone": "Asia/Tokyo",
                                                                        "encrypted_content": "gAAAAABpZ2xvYmFs"}})
        self.append("apply-patch", {"type": "response_item", "payload": {
            "type": "message", "role": "developer", "content": [{"type": "input_text", "text": "You are Codex"}]}})
        self.append("apply-patch", {"type": "session_meta", "payload": {
            "id": THREAD, "creator_user_id": "user-abc123", "base_instructions": {"text": "You are Codex"}}})
        r = run("--rescrub", "--out", str(self.root))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        body = (self.root / "apply-patch" / "rollouts" / rollout("apply-patch")).read_text()
        for gone in ["Asia/Tokyo", "iVBORw0KGgo", "gAAAAAB", "You are Codex", "user-abc123"]:
            self.assertNotIn(gone, body)
        for kept in ["<timezone>UTC</timezone>", "base64,<IMAGE>", "<ENCRYPTED>", "<DEVELOPER>",
                     "<BASE_INSTRUCTIONS>", THREAD, "TRACTION-CANARY-apply-patch"]:
            self.assertIn(kept, body)
        self.assertEqual(run("--rescrub", "--out", str(self.root)).returncode, 0)
        self.assertEqual((self.root / "apply-patch" / "rollouts" / rollout("apply-patch")).read_text(), body)


def fake_codex(dirpath: Path, body: str) -> Path:
    p = dirpath / "fake-codex"
    p.write_text("#!" + sys.executable + "\n" + body)
    p.chmod(p.stat().st_mode | stat.S_IXUSR)
    return p


VERSION = "import sys\nif '--version' in sys.argv: print('codex-cli 0.169.0'); sys.exit(0)\n"


@unittest.skipIf(os.name == "nt", "fake codex programs use a shebang")
class Preflight(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.out = self.dir / "out"
        self.codex_home = self.dir / "codex-home"
        self.codex_home.mkdir()
        (self.codex_home / "auth.json").write_text('{"auth_mode": "chatgpt"}')
        self.env = {k: v for k, v in os.environ.items() if k != "OPENAI_API_KEY"}
        self.env["CODEX_HOME"] = str(self.codex_home)

    def tearDown(self):
        self.tmp.cleanup()

    def assert_preflight_fails(self, prog, reason, within=15):
        start = time.monotonic()
        r = run("--codex", str(prog), "--out", str(self.out), "--preflight-timeout", "3", env=self.env)
        self.assertNotEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn(reason, r.stdout + r.stderr)
        self.assertLess(time.monotonic() - start, within)
        self.assertFalse(self.out.exists(), "preflight failure must write nothing")

    def test_missing_program(self):
        self.assert_preflight_fails(self.dir / "does-not-exist", "codex-missing")

    def test_unparseable_version(self):
        self.assert_preflight_fails(fake_codex(self.dir, "print('banana')\n"), "codex-missing")

    def test_no_login(self):
        (self.codex_home / "auth.json").unlink()
        self.assert_preflight_fails(fake_codex(self.dir, VERSION), "not-logged-in")

    def test_rejected_login(self):
        prog = fake_codex(self.dir, VERSION + "print('ERROR: unexpected status 401 Unauthorized'); sys.exit(1)\n")
        self.assert_preflight_fails(prog, "not-logged-in")

    def test_no_network(self):
        prog = fake_codex(self.dir, VERSION + "print('ERROR: stream disconnected before completion'); sys.exit(1)\n")
        self.assert_preflight_fails(prog, "no-network")

    def test_hanging_call_times_out(self):
        prog = fake_codex(self.dir, VERSION + "import time\ntime.sleep(120)\n")
        self.assert_preflight_fails(prog, "timeout")

    def test_the_login_copy_never_writes_back_an_unchanged_file(self):
        prog = fake_codex(self.dir, VERSION + "print('ERROR: connect failed'); sys.exit(1)\n")
        before = (self.codex_home / "auth.json").stat().st_mtime_ns
        self.assert_preflight_fails(prog, "no-network")
        self.assertEqual((self.codex_home / "auth.json").stat().st_mtime_ns, before)


if __name__ == "__main__":
    unittest.main()
