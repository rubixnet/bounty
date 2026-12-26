"""Offline checks for both starters. These never launch a daemon."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
import uuid

ROOT = Path(__file__).resolve().parents[2]
PYTHON = [sys.executable, "-B", ROOT / "scripts/community_adapter_example.py"]
NODE = ["node", ROOT / "examples/community-adapter/adapter.mjs"]
CANARY = "synthetic-private-value"


class AdapterTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="adapter test ")
        self.addCleanup(temporary.cleanup)
        self.home = Path(temporary.name).resolve()

    def run_example(self, command):
        return subprocess.run(
            command, cwd=self.home, timeout=10, input=CANARY, text=True, capture_output=True,
            env=os.environ | {
                "HOME": str(self.home), "USERPROFILE": str(self.home),
                "XDG_RUNTIME_DIR": str(self.home), "TRACTION_TOKEN": CANARY,
            },
        )

    def test_previews_emit_only_allowlisted_metadata(self):
        for command, kind, metrics in (
            (PYTHON, "SESSION_START", {}),
            (NODE, "TOOL_POST", {"tool_name": "check", "exit_code": 0}),
        ):
            with self.subTest(kind=kind):
                result = self.run_example(command)
                self.assertEqual(result.returncode, 0)
                self.assertEqual(result.stderr, "")
                self.assertNotIn(CANARY, result.stdout)
                self.assertLessEqual(len(result.stdout.encode()), 16 * 1024)
                event = json.loads(result.stdout)
                event_id = event.pop("event_id")
                self.assertEqual(str(uuid.UUID(event_id)), event_id)
                self.assertIs(type(event.pop("timestamp_ms")), int)
                namespace, key = event.pop("session_id").split(":")
                self.assertEqual(namespace, "org.example.local-assistant")
                self.assertEqual(str(uuid.UUID(key)), key)
                self.assertEqual(event, {
                    "schema_version": 1, "harness_id": "community",
                    "attribution_source": "community_adapter", "network_class": "local_model",
                    "event_type": kind, "metrics_only": metrics,
                })
                self.assertEqual(list(self.home.iterdir()), [])

    def test_python_keeps_the_original_session_mapping(self):
        key = str(uuid.uuid4())
        command = [*PYTHON, key, self.home]
        first = json.loads(self.run_example(command).stdout)
        second = json.loads(self.run_example(command).stdout)
        self.assertEqual(first["cwd"], str(self.home))
        self.assertEqual(first["session_id"], f"org.example.local-assistant:{key}")
        self.assertEqual(first["event_id"], second["event_id"])

    def test_python_refuses_bad_input_without_echoing_it(self):
        key = str(uuid.uuid4())
        invalid = [
            [CANARY], [CANARY, self.home], [key, self.home, CANARY],
            [key, self.home / CANARY], [key, CANARY + "x" * 4096], [key, ""],
        ]
        if os.name != "nt":
            control = self.home / (CANARY + "\n")
            control.mkdir()
            invalid.append([key, control])
        for args in invalid:
            result = self.run_example([*PYTHON, *args])
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, "")
            self.assertEqual(result.stderr, "Invalid session key or working folder.\n")

    def test_missing_source_binary_exits_cleanly_and_removes_the_fixture(self):
        # Copy only the starter. Its absolute target/debug path cannot exist here.
        scripts = self.home / "examples" / "community-adapter"
        scripts.mkdir(parents=True)
        for name in ("adapter.mjs", "fixture.mjs"):
            shutil.copyfile(NODE[1].with_name(name), scripts / name)
        scratch = self.home / "tmp"
        scratch.mkdir()
        result = subprocess.run(
            ["node", scripts / "adapter.mjs", "--fixture", "source"],
            cwd=self.home, timeout=5, capture_output=True, text=True,
            env=os.environ | {"TMPDIR": str(scratch), "TEMP": str(scratch), "TMP": str(scratch)},
        )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, "")
        self.assertIn("Fixture failed.", result.stderr)
        self.assertNotIn(str(scratch), result.stderr)
        self.assertEqual(list(scratch.iterdir()), [])

    def test_node_refuses_custom_targets_without_echoing_them(self):
        for args in (["--fixture"], ["--fixture", CANARY], ["--fixture", "source", CANARY],
                     ["--data-dir", CANARY], ["--port", "41937"]):
            result = self.run_example([*NODE, *args])
            self.assertEqual(result.returncode, 1)
            self.assertEqual(result.stdout, "")
            self.assertNotIn(CANARY, result.stderr)
        self.assertEqual(list(self.home.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
