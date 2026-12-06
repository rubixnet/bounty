#!/usr/bin/env python3
"""Capture and check OpenCode fixtures (plugin posts + opencode.db) for the Traction daemon tests.

Capture (local only, never in CI; needs `npm`, a built `traction-daemon` and a login in
~/.local/share/opencode/auth.json):

    python3 scripts/opencode_fixtures.py

Check the committed fixtures (no OpenCode needed; safe in CI):

    python3 scripts/opencode_fixtures.py --check

Re-apply the scrub rules to fixtures already on disk (no OpenCode call):

    python3 scripts/opencode_fixtures.py --rescrub

Capture installs `opencode-ai@1.19.6` (major 1) and `@opencode/cli@2.4.3` (major 2) into temp npm
prefixes, then drives the real `opencode run` with synthetic prompts. Every run gets a fresh temp
HOME / XDG dirs / OPENCODE_DB and a fresh throwaway Git repo; the only thing copied from your
machine is `auth.json`, deleted with the temp dir afterwards. Your own OpenCode database, sessions
and config are never read. The Traction plugin is installed with
`traction-daemon install opencode --config-dir <temp>` and points at a loopback capture server that
records every post body verbatim. After each scenario the temp database is read with `mode=ro`.

Per scenario `<out>/<major>/<scenario>/`: `posts.jsonl`, `db.json`, `manifest.json`.

Standard library only, Python 3.9+.
"""

from __future__ import annotations

import argparse
import base64
import datetime
import getpass
import http.server
import json
import os
import platform
import re
import shutil
import signal
import socket
import sqlite3
import stat
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUT = REPO_ROOT / "crates" / "traction-daemon" / "tests" / "data" / "opencode"
CANARY = "TRACTION-CANARY"
FIXTURE_GIT_NAME = "Traction Fixture"
FIXTURE_GIT_EMAIL = "fixture@example.invalid"
DUMMY_TOKEN = "traction-fixture-dummy-token-0000"

# Pinned: the cheapest (free) model each major lists for a logged-in `opencode-go` user.
MAJORS = {
    "v1": {"package": "opencode-ai", "version": "1.19.6", "model": "opencode/hy4-flash-free"},
    "v2": {"package": "@opencode/cli", "version": "2.4.3", "model": "opencode/hy4-flash-free"},
}
V1_TABLES = ["session", "message", "part"]
V2_TABLES = ["session_v2", "session_message", "session_part"]


def c(name):
    return f"{CANARY}-{name}"


# ---------------------------------------------------------------- scenarios


class Step:
    """One `opencode run` (a prompt), or a slash command run against the session so far."""

    def __init__(self, prompt=None, command=None, model=None, interrupt=False, resume=False):
        self.prompt = prompt
        self.command = command  # "stop-track" / "resume-track"
        self.model = model  # overrides the pinned model (an invalid one forces an API error)
        self.interrupt = interrupt  # SIGINT shortly after the first tool_pre post arrives
        self.resume = resume  # continue the session of the earlier steps


class Scenario:
    def __init__(self, name, steps, note="", majors=("v1", "v2"), required=True, markdown_commands=False):
        self.name = name
        self.steps = steps
        self.note = note
        self.majors = majors
        self.required = required
        self.markdown_commands = markdown_commands  # install the V1 command files even on major 2


SCENARIOS = [
    Scenario(
        "normal-multi-tool",
        [
            Step(
                "Use your file tools to create a file named notes.txt containing the line "
                f"{c('normal-multi-tool')}, then run the shell command `ls`. Then reply with one short sentence."
            )
        ],
    ),
    Scenario(
        "tool-failure",
        [
            Step(
                f"Run exactly this shell command once: `ls missing-{c('tool-failure')}.txt` (it fails). "
                f"Then read the file missing-{c('tool-failure')}.txt with your read tool (it does not exist). "
                "Do not retry either. Report both failures in one sentence."
            )
        ],
        note="One shell command that exits non-zero and one read of a missing file.",
    ),
    Scenario(
        "interrupted-turn",
        [Step(f"Run the shell command `sleep 60 && echo {c('interrupted-turn')}` and wait for it.", interrupt=True)],
        note="SIGINT sent to `opencode run` about two seconds after the first tool_pre post arrived.",
    ),
    Scenario(
        "api-error",
        [Step(f"Reply with the phrase {c('api-error')}.", model="opencode/traction-no-such-model")],
        note="Forced with a model id that does not exist.",
    ),
    Scenario(
        "two-turns",
        [
            Step(f"Reply with the phrase {c('two-turns')}-1 and do nothing else."),
            Step(f"Run the shell command `ls` and reply with the phrase {c('two-turns')}-2.", resume=True),
        ],
        note="The second turn continues the first turn's session.",
    ),
    Scenario(
        "stop-resume-track",
        [
            Step(f"Reply with the phrase {c('stop-resume-track')} and do nothing else."),
            Step(command="stop-track"),
            Step(command="resume-track"),
        ],
        note="The two commands run against the session of the first turn, as installed by "
        "`traction-daemon install opencode` for that major (major 1: command files + plugin hook; "
        "major 2: the plugin's own commands only).",
    ),
    Scenario(
        "command-collision",
        [
            Step(f"Reply with the phrase {c('command-collision')} and do nothing else."),
            Step(command="stop-track"),
        ],
        note="Major 2 with the V1 `command/stop-track.md` file also installed: which one runs?",
        majors=("v2",),
        required=False,
        markdown_commands=True,
    ),
]
REQUIRED = [(m, s.name) for s in SCENARIOS if s.required for m in s.majors]

# ---------------------------------------------------------------- scrubbing

MANIFEST_KEYS = ["scenario", "major", "opencode_version", "captured_at", "os", "simulated", "model", "prompts"]

HOME_PATH_RE = re.compile(
    r"(/Users/(?!<)[^/\"\\\s]+|/home/(?!<)[^/\"\\\s]+|[A-Za-z]:(\\\\|\\|/)Users(\\\\|\\|/)(?!<)[^\\/\"\s]+)"
)
TEMP_PATH_RE = re.compile(
    r"(/private/var/folders/|/var/folders/|/private/tmp/|(?<![\w<])/tmp/|AppData(\\\\|\\|/)Local(\\\\|\\|/)Temp)"
)
EMAIL_RE = re.compile(r"[A-Za-z0-9._%+-]+@(?!example\.invalid\b)[A-Za-z0-9.-]+\.[A-Za-z]{2,}")
ACCOUNT_KEYS = (
    "account_id|accountId|creator_account_id|user_id|userId|organization_id|org_id|workspace_id"
    "|accountUuid|api_key|apiKey|access_token|refresh_token|id_token|accessToken|refreshToken"
)
ACCOUNT_KEYS_RE = re.compile(r"\"(" + ACCOUNT_KEYS + r")\"\s*:\s*\"(?!<)[^\"]+\"")
SECRET_VALUE_RE = re.compile(
    r"(sk-[A-Za-z0-9_-]{16,}|Bearer\s+(?!<|\$)[A-Za-z0-9._-]{16,}|eyJ[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{10,}"
    + r"|" + re.escape(DUMMY_TOKEN) + r")"
)


def local_identity():
    """This machine's own values (only meaningful where the check runs)."""
    out = []
    home = str(Path.home())
    if len(home) > 3:
        out.append(("home path", home))
    host = socket.gethostname().split(".")[0]
    if len(host) >= 4:
        out.append(("hostname", host))
    try:
        user = getpass.getuser()
    except Exception:  # noqa: BLE001
        user = ""
    if len(user) >= 4:
        out.append(("username", user))
    return out


def scan_text(text: str, where: str, errors: list):
    for label, rx in [
        ("home path", HOME_PATH_RE),
        ("temp path", TEMP_PATH_RE),
        ("email", EMAIL_RE),
        ("account identifier", ACCOUNT_KEYS_RE),
        ("secret", SECRET_VALUE_RE),
    ]:
        m = rx.search(text)
        if m:
            errors.append(f"{where}: leftover {label}: {m.group(0)[:60]!r}")
    for label, value in local_identity():
        if value in text:
            errors.append(f"{where}: leftover {label} of this machine")


def scrub_pairs(values):
    """(old, new) replacements, longest first, incl. resolved and JSON-escaped forms."""
    pairs = []
    for old, new in values:
        if not old or len(old) < 3:
            continue
        forms = {old}
        try:
            forms.add(str(Path(old).resolve()))
        except OSError:
            pass
        for f in list(forms):
            if f.startswith("/private/"):
                forms.add(f[len("/private") :])
        for f in forms:
            pairs.append((f, new))
            pairs.append((f.replace("\\", "\\\\"), new))
    seen, out = set(), []
    for old, new in sorted(pairs, key=lambda p: -len(p[0])):
        if old not in seen:
            seen.add(old)
            out.append((old, new))
    return out


def scrub_text(text: str, pairs) -> str:
    for old, new in pairs:
        text = text.replace(old, new)
    text = EMAIL_RE.sub("fixture@example.invalid", text)
    text = ACCOUNT_KEYS_RE.sub(lambda m: f'"{m.group(1)}":"<REDACTED>"', text)
    text = SECRET_VALUE_RE.sub("<REDACTED>", text)
    return text


def machine_values():
    values = [(str(Path.home()), "<HOME>")]
    try:
        values.append((getpass.getuser(), "<USER>"))
    except Exception:  # noqa: BLE001
        pass
    host = socket.gethostname()
    values += [(host, "<HOST>"), (host.split(".")[0], "<HOST>")]
    return values


# ---------------------------------------------------------------- DB facts shared by capture and check


def message_counts(db: dict) -> dict:
    """Stored user / assistant messages across whichever table set the database had."""
    counts = {"user": 0, "assistant": 0}
    tables = db.get("tables", {})
    for row in tables.get("message", []):
        role = (row.get("data") or {}).get("role")
        if role in counts:
            counts[role] += 1
    for row in tables.get("session_message", []):
        if row.get("type") in counts:
            counts[row["type"]] += 1
    return counts


def posts_of_kind(posts: list, kind: str) -> list:
    return [p for p in posts if p.get("kind") == kind]


# ---------------------------------------------------------------- check


def read_posts(path: Path, where: str, errors: list):
    posts = []
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as e:
        errors.append(f"{where}: unreadable ({e})")
        return "", posts
    for i, line in enumerate(text.splitlines(), 1):
        if not line.strip():
            continue
        try:
            posts.append(json.loads(line))
        except ValueError:
            errors.append(f"{where}: line {i} is not valid JSON")
    return text, posts


def check_scenario(out: Path, major: str, name: str, errors: list):
    d = out / major / name
    rel = f"{major}/{name}"
    texts = []
    manifest = {}
    mpath = d / "manifest.json"
    try:
        mtext = mpath.read_text(encoding="utf-8")
        manifest = json.loads(mtext)
        texts.append((f"{rel}/manifest.json", mtext))
        for k in MANIFEST_KEYS:
            if k not in manifest:
                errors.append(f"{rel}/manifest.json: missing key {k}")
        if manifest.get("scenario") != name:
            errors.append(f"{rel}/manifest.json: scenario is {manifest.get('scenario')!r}")
    except (OSError, ValueError) as e:
        errors.append(f"{rel}/manifest.json: unreadable ({e})")
    ptext, posts = read_posts(d / "posts.jsonl", f"{rel}/posts.jsonl", errors)
    texts.append((f"{rel}/posts.jsonl", ptext))
    db = {}
    try:
        dtext = (d / "db.json").read_text(encoding="utf-8")
        db = json.loads(dtext)
        texts.append((f"{rel}/db.json", dtext))
        if not isinstance(db.get("sqlite_master"), list) or not db["sqlite_master"]:
            errors.append(f"{rel}/db.json: no sqlite_master rows")
        if not isinstance(db.get("tables"), dict):
            errors.append(f"{rel}/db.json: no tables object")
    except (OSError, ValueError) as e:
        errors.append(f"{rel}/db.json: unreadable ({e})")
    for where, t in texts:
        scan_text(t, where, errors)
    if not manifest.get("simulated") and not any(CANARY in t for w, t in texts if w.endswith("posts.jsonl")):
        if name != "api-error" or not manifest.get("no_canary"):
            errors.append(f"{rel}: no {CANARY} canary string in its posts")
    if name == "stop-resume-track":
        check_stop_resume(rel, manifest, posts, db, errors)


def check_stop_resume(rel, manifest, posts, db, errors):
    """`/stop-track` and `/resume-track` stored no user message and made no model call."""
    pauses = posts_of_kind(posts, "pause")
    resumes = posts_of_kind(posts, "resume")
    if len(pauses) != 1:
        errors.append(f"{rel}: expected exactly one pause post, found {len(pauses)}")
    if len(resumes) != 1:
        errors.append(f"{rel}: expected exactly one resume post, found {len(resumes)}")
    if len(posts_of_kind(posts, "prompt")) != 1:
        errors.append(f"{rel}: expected exactly one prompt post (the first turn); the commands made more prompt posts")
    counts = message_counts(db)
    if counts["user"] != 1:
        errors.append(f"{rel}: {counts['user']} user message(s) stored; the commands must store none (expected 1)")
    expected = manifest.get("assistant_messages_after_first_turn")
    if expected is not None and counts["assistant"] != expected:
        errors.append(
            f"{rel}: {counts['assistant']} assistant message(s) now vs {expected} after the first turn: "
            "a model call happened after the commands"
        )


def check(out: Path) -> int:
    errors = []
    if not out.is_dir():
        print(f"check: fixture folder {out} is missing", file=sys.stderr)
        return 1
    found = []
    for major_dir in sorted(p for p in out.iterdir() if p.is_dir()):
        for sc in sorted(p for p in major_dir.iterdir() if p.is_dir()):
            found.append((major_dir.name, sc.name))
    for major, name in REQUIRED:
        if (major, name) not in found:
            errors.append(f"{major}/{name}: scenario folder missing")
    for major, name in found:
        check_scenario(out, major, name, errors)
    if errors:
        for e in errors:
            print("check: " + e, file=sys.stderr)
        print(f"check: FAILED ({len(errors)} problems)", file=sys.stderr)
        return 1
    print(f"check: ok ({len(found)} scenarios in {out})")
    return 0


def rescrub(out: Path) -> int:
    if not out.is_dir():
        print(f"rescrub: fixture folder {out} is missing", file=sys.stderr)
        return 1
    pairs = scrub_pairs(machine_values())
    for p in sorted(out.rglob("*")):
        if p.is_file() and p.suffix in (".json", ".jsonl"):
            p.write_text(scrub_text(p.read_text(encoding="utf-8"), pairs), encoding="utf-8")
    print(f"rescrub: done ({out})")
    return check(out)


# ---------------------------------------------------------------- process control


def popen_group(argv, **kw):
    if os.name == "nt":
        kw["creationflags"] = subprocess.CREATE_NEW_PROCESS_GROUP
    else:
        kw["start_new_session"] = True
    return subprocess.Popen(argv, **kw)


def kill_tree(proc):
    if proc.poll() is not None:
        return
    try:
        if os.name == "nt":
            subprocess.run(["taskkill", "/F", "/T", "/PID", str(proc.pid)], capture_output=True)
        else:
            os.killpg(proc.pid, signal.SIGKILL)
    except OSError:
        pass
    proc.wait()


def interrupt(proc):
    try:
        if os.name == "nt":
            proc.send_signal(signal.CTRL_BREAK_EVENT)
        else:
            os.killpg(proc.pid, signal.SIGINT)
    except OSError:
        pass


def process_table():
    """{pid: (ppid, command basename)} from `ps`; empty where `ps` is unavailable (Windows)."""
    if os.name == "nt":
        return {}
    try:
        r = subprocess.run(["ps", "-A", "-o", "pid=,ppid=,comm="], capture_output=True, text=True, timeout=10)
    except (OSError, subprocess.TimeoutExpired):
        return {}
    table = {}
    for line in r.stdout.splitlines():
        parts = line.strip().split(None, 2)
        if len(parts) == 3 and parts[0].isdigit() and parts[1].isdigit():
            table[int(parts[0])] = (int(parts[1]), os.path.basename(parts[2].strip()))
    return table


class ProcessWatch:
    """Names of the child's descendants, and of new `opencode` processes that outlive it."""

    def __init__(self):
        self.before = set(process_table())
        self.names = set()
        self.strays = {}

    def sample(self, root_pid):
        table = process_table()
        tree = {root_pid} if root_pid is not None else set()
        changed = True
        while changed:
            changed = False
            for pid, (ppid, _) in table.items():
                if ppid in tree and pid not in tree:
                    tree.add(pid)
                    changed = True
        for pid in tree:
            if pid in table:
                self.names.add(table[pid][1])
        for pid, (ppid, comm) in table.items():
            if pid not in self.before and pid not in tree and "opencode" in comm.lower():
                self.strays[pid] = comm

    def reap(self):
        """Kills opencode processes this run started that are still alive (a background server)."""
        table = process_table()
        for pid, comm in list(self.strays.items()):
            if pid in table and "opencode" in table[pid][1].lower():
                try:
                    os.kill(pid, signal.SIGTERM)
                except OSError:
                    pass
        deadline = time.monotonic() + 3.0
        while time.monotonic() < deadline:
            table = process_table()
            if not any(pid in table and "opencode" in table[pid][1].lower() for pid in self.strays):
                break
            time.sleep(0.25)
        else:
            for pid in self.strays:
                try:
                    os.kill(pid, getattr(signal, "SIGKILL", signal.SIGTERM))
                except OSError:
                    pass
        return sorted(set(self.strays.values()))


def run_bounded(argv, timeout, env, cwd, on_tick=None):
    """Runs argv; on_tick(proc, sample) is called every 0.25 s. Returns (code, output, timed_out).

    The child's process group is always killed on the way out (Ctrl-C, SIGTERM, any exception).
    """
    out_f = tempfile.TemporaryFile()
    proc = popen_group(argv, stdin=subprocess.DEVNULL, stdout=out_f, stderr=subprocess.STDOUT, env=env, cwd=cwd)
    timed_out = False
    try:
        deadline = time.monotonic() + timeout
        last_sample = 0.0
        while proc.poll() is None:
            if time.monotonic() > deadline:
                timed_out = True
                break
            if on_tick:
                sample = time.monotonic() - last_sample >= 1.0
                on_tick(proc, sample)
                if sample:
                    last_sample = time.monotonic()
            time.sleep(0.25)
    finally:
        kill_tree(proc)
    out_f.seek(0)
    return proc.returncode, out_f.read().decode("utf-8", "replace"), timed_out


def install_sigterm_as_interrupt():
    """SIGTERM raises KeyboardInterrupt so the `finally` cleanups (child kill, sandbox removal) run."""
    def handler(signum, frame):
        raise KeyboardInterrupt

    try:
        signal.signal(signal.SIGTERM, handler)
    except (ValueError, OSError):
        pass


# ---------------------------------------------------------------- capture server


class Capture:
    """Loopback server recording every body posted to /v1/hooks/opencode, answering like the daemon."""

    def __init__(self):
        self.bodies = []
        self.lock = threading.Lock()
        capture = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):  # noqa: N802
                n = int(self.headers.get("content-length", 0))
                body = self.rfile.read(n).decode("utf-8", "replace")
                with capture.lock:
                    capture.bodies.append(body)
                try:
                    kind = json.loads(body).get("kind")
                except ValueError:
                    kind = None
                reply = {"pause": b'{"paused":true}', "resume": b'{"resumed":true}'}.get(kind, b"{}")
                self.send_response(200)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(reply)))
                self.end_headers()
                self.wfile.write(reply)

            def log_message(self, *args):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def kinds(self):
        with self.lock:
            out = []
            for b in self.bodies:
                try:
                    out.append(json.loads(b).get("kind"))
                except ValueError:
                    pass
            return out

    def close(self):
        self.server.shutdown()


# ---------------------------------------------------------------- capture


class PreflightError(Exception):
    def __init__(self, reason, detail=""):
        super().__init__(reason)
        self.reason = reason
        self.detail = detail


VERSION_RE = re.compile(r"(\d+\.\d+\.\d+)")
ANSI_RE = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")


def make_repo(repo: Path, env):
    repo.mkdir(parents=True)
    (repo / "README.md").write_text("# Fixture repo\n\nA throwaway repo for Traction fixtures.\n")
    git = ["git", "-c", f"user.name={FIXTURE_GIT_NAME}", "-c", f"user.email={FIXTURE_GIT_EMAIL}",
           "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"]
    for args in (["init", "-q"], ["add", "."], ["commit", "-q", "-m", "fixture"]):
        subprocess.run(git + args, cwd=repo, env=env, check=True, capture_output=True)


def windows_env_key():
    return "Software\\TractionFixture-" + os.urandom(6).hex()


def delete_windows_env_key(key):
    """Removes the scratch HKCU key the installer was pointed at (Windows only; never the real Environment)."""
    if os.name != "nt" or not key.startswith("Software\\TractionFixture-"):
        return
    try:
        import winreg

        winreg.DeleteKey(winreg.HKEY_CURRENT_USER, key)
    except OSError:
        pass


def _clear_readonly_and_retry(func, path, _exc):
    # Windows refuses to delete read-only files (git writes its objects read-only).
    os.chmod(path, stat.S_IWRITE)
    func(path)


def remove_tree(root: Path):
    """rmtree that also removes read-only files; raises if anything is left."""
    if sys.version_info >= (3, 12):
        shutil.rmtree(root, onexc=_clear_readonly_and_retry)
    else:
        shutil.rmtree(root, onerror=_clear_readonly_and_retry)


class Sandbox:
    """Temp HOME + XDG dirs + OPENCODE_DB + git repo, the plugin installed, and a capture server.

    Any failure while building it removes everything again (including a copied auth.json); the login is
    copied in last.
    """

    def __init__(self, auth_src: Path, daemon: Path, opencode_for_install: Path, capture: Capture):
        self.root = Path(tempfile.mkdtemp(prefix="traction-opencode-"))
        self.env_key = windows_env_key() if os.name == "nt" else None
        try:
            self.home = self.root / "home"
            self.repo = self.root / "repo"
            self.db = self.root / "opencode.db"
            self.capture = capture
            for sub in (".config", ".local/share/opencode", ".local/state", ".cache", "tmp"):
                (self.home / sub).mkdir(parents=True)
            keep = ["PATH", "SYSTEMROOT", "SystemRoot", "COMSPEC", "PATHEXT", "TERM", "LANG"]
            self.env = {k: os.environ[k] for k in keep if k in os.environ}
            self.env.update(
                {
                    "HOME": str(self.home),
                    "USERPROFILE": str(self.home),
                    "XDG_CONFIG_HOME": str(self.home / ".config"),
                    "XDG_DATA_HOME": str(self.home / ".local/share"),
                    "XDG_STATE_HOME": str(self.home / ".local/state"),
                    "XDG_CACHE_HOME": str(self.home / ".cache"),
                    "TMPDIR": str(self.home / "tmp"),
                    "TEMP": str(self.home / "tmp"),
                    "TMP": str(self.home / "tmp"),
                    "OPENCODE_DB": str(self.db),
                    "TRACTION_TOKEN": DUMMY_TOKEN,
                    "TRACTION_PORT": str(capture.port),
                    "GIT_CONFIG_NOSYSTEM": "1",
                    "NO_COLOR": "1",
                }
            )
            make_repo(self.repo, self.env)
            self.config_dir = self.home / ".config" / "opencode"
            self.install_plugin(daemon, opencode_for_install)
            shutil.copyfile(auth_src, self.home / ".local/share/opencode/auth.json")
        except BaseException:
            self.close()
            raise

    def install_plugin(self, daemon: Path, opencode_program: Path):
        argv = [str(daemon), "install", "opencode", "--config-dir", str(self.config_dir),
                "--opencode-program", str(opencode_program), "--profile", str(self.root / "profile")]
        if self.env_key:
            argv += ["--windows-env-key", self.env_key]
        r = subprocess.run(argv, env=self.env, capture_output=True, text=True, timeout=60)
        if r.returncode != 0:
            raise RuntimeError(f"install opencode failed: {r.stderr.strip()[-300:]}")
        self.install_output = r.stdout + r.stderr

    def close(self):
        # auth.json lives inside the sandbox; remove it first, then the whole tree and the scratch registry key.
        try:
            (self.home / ".local/share/opencode/auth.json").unlink()
        except (OSError, AttributeError):
            pass
        try:
            remove_tree(self.root)
        except FileNotFoundError:
            pass
        except OSError as e:
            print(f"warning: could not remove sandbox {self.root}: {e}", file=sys.stderr)
        finally:
            if self.env_key:
                delete_windows_env_key(self.env_key)


def read_db(db: Path) -> dict:
    """sqlite_master DDL plus the rows of whichever V1 / V2 session tables exist (mode=ro)."""
    if not db.is_file():
        return {"sqlite_master": [], "tables": {}}
    uri = db.resolve().as_uri() + "?mode=ro"
    con = sqlite3.connect(uri, uri=True, timeout=10)
    try:
        con.execute("PRAGMA query_only = ON")
        master = [
            {"type": r[0], "name": r[1], "tbl_name": r[2], "sql": r[3]}
            for r in con.execute("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY name")
        ]
        existing = {m["name"] for m in master if m["type"] == "table"}
        tables = {}
        for t in V1_TABLES + V2_TABLES:
            if t not in existing:
                continue
            try:
                cur = con.execute(f'SELECT * FROM "{t}" ORDER BY time_created, id')
            except sqlite3.OperationalError:
                cur = con.execute(f'SELECT * FROM "{t}"')
            cols = [d[0] for d in cur.description]
            rows = []
            for values in cur.fetchall():
                row = {}
                for col, v in zip(cols, values):
                    if isinstance(v, bytes):
                        v = {"base64": base64.b64encode(v).decode()}
                    elif col == "data" and isinstance(v, str):
                        try:
                            v = json.loads(v)
                        except ValueError:
                            pass
                    row[col] = v
                rows.append(row)
            tables[t] = rows
        return {"sqlite_master": master, "tables": tables}
    finally:
        con.close()


def latest_session_id(db: Path):
    d = read_db(db)["tables"]
    rows = d.get("session_v2") or d.get("session") or []
    return rows[-1]["id"] if rows else None


def run_argv(major, program, step: Step, model, session_id):
    argv = [str(program), "run"]
    if major == "v1" and step.command:
        argv += ["--command", step.command]
    argv += ["-m", step.model or model]
    if step.resume and session_id:
        argv += ["--session", session_id]
    if step.prompt:
        argv.append(step.prompt)
    return argv


def api_argv(program, session_id, command):
    return [str(program), "api", "--standalone", "POST", f"/api/session/{session_id}/command",
            "-d", json.dumps({"name": command, "text": ""})]


def capture_scenario(sc: Scenario, major, program, version, v1_program, daemon, auth, out, timeout):
    cfg = MAJORS[major]
    cap = Capture()
    box = None
    watch = ProcessWatch()
    try:
        box = Sandbox(auth, daemon, v1_program if sc.markdown_commands else program, cap)
        runs, counts_after = [], []
        session_id = None
        for step in sc.steps:
            cwd = box.repo
            state = {"seen": None, "sent": False}

            def tick(proc, sample, step=step, state=state):
                if sample:
                    watch.sample(proc.pid)
                if step.interrupt and not state["sent"]:
                    if state["seen"] is None and "tool_pre" in cap.kinds():
                        state["seen"] = time.monotonic()
                    if state["seen"] and time.monotonic() - state["seen"] >= 2.0:
                        interrupt(proc)
                        state["sent"] = True

            if step.command and major == "v2":
                argv = api_argv(program, session_id, step.command)
            else:
                argv = run_argv(major, program, Step(**{**step.__dict__, "resume": step.resume or bool(step.command)}),
                                cfg["model"], session_id)
            code, output, timed_out = run_bounded(argv, timeout, box.env, cwd, on_tick=tick)
            watch.sample(None)  # one last look after the child exited (strays that outlive it)
            time.sleep(1.0)  # let the plugin's last fire-and-forget posts land
            if session_id is None:
                session_id = latest_session_id(box.db)
            runs.append(
                {
                    "kind": "command" if step.command else "prompt",
                    "command": step.command,
                    "exit_code": code,
                    "timed_out": timed_out,
                    "interrupted": state["sent"],
                    "output_tail": ANSI_RE.sub("", output).strip()[-300:],
                }
            )
            counts_after.append(message_counts(read_db(box.db)))
        stray_names = watch.reap()
        db = read_db(box.db)
        with cap.lock:
            bodies = list(cap.bodies)
        if not bodies:
            print(f"capture: {major}/{sc.name}: the plugin posted nothing; skipped", file=sys.stderr)
            return False
        pairs = scrub_pairs(
            [
                (str(box.repo), "<REPO>"),
                (str(box.home / ".config" / "opencode"), "<OPENCODE_CONFIG>"),
                (str(box.home), "<HOME>"),
                (str(box.root), "<TMP>"),
            ]
            + machine_values()
        )
        target = out / major / sc.name
        if target.exists():
            shutil.rmtree(target)
        target.mkdir(parents=True)
        (target / "posts.jsonl").write_text(
            scrub_text("".join(b.strip() + "\n" for b in bodies), pairs), encoding="utf-8"
        )
        (target / "db.json").write_text(
            scrub_text(json.dumps(db, indent=1, ensure_ascii=False) + "\n", pairs), encoding="utf-8"
        )
        posts = [json.loads(b) for b in bodies]
        manifest = {
            "scenario": sc.name,
            "major": major,
            "opencode_version": version,
            "package": f"{cfg['package']}@{cfg['version']}",
            "captured_at": datetime.date.today().isoformat(),
            "os": {"darwin": "macos", "win32": "windows"}.get(sys.platform, "linux"),
            "os_release": platform.release(),
            "simulated": False,
            "note": sc.note,
            "model": cfg["model"],
            "prompts": [s.prompt for s in sc.steps if s.prompt],
            "commands": [s.command for s in sc.steps if s.command],
            "session_ids": sorted({p["session_id"] for p in posts if p.get("session_id")}),
            "post_kinds": [p.get("kind") for p in posts],
            "message_counts_after_each_step": counts_after,
            "assistant_messages_after_first_turn": counts_after[0]["assistant"] if counts_after else None,
            "process_names": sorted(watch.names),
            "stray_process_names": stray_names,
            "install_output_files": [Path(l.split(": ", 1)[1]).name for l in box.install_output.splitlines()
                                     if l.startswith(("plugin: ", "command: "))],
            "runs": runs,
            "placeholders": ["<REPO>", "<HOME>", "<TMP>", "<OPENCODE_CONFIG>", "<USER>", "<HOST>"],
        }
        if sc.name == "api-error":
            manifest["no_canary"] = False
        if sc.markdown_commands:
            pause_posted = any(p.get("kind") == "pause" for p in posts)
            manifest["winner"] = "plugin" if pause_posted else "markdown"
            manifest["user_messages_stored"] = counts_after[-1]["user"]
        (target / "manifest.json").write_text(
            scrub_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", pairs), encoding="utf-8"
        )
        print(f"capture: {major}/{sc.name}: {len(bodies)} post(s), kinds {manifest['post_kinds']}, runs "
              f"{[(r['exit_code'], r['interrupted']) for r in runs]}")
        return True
    finally:
        watch.reap()
        cap.close()
        if box:
            box.close()


def find_bin(prefix: Path) -> Path:
    exe = prefix / "node_modules" / ".bin" / ("opencode.cmd" if os.name == "nt" else "opencode")
    return exe


def default_daemon() -> Path:
    env = os.environ.get("TRACTION_DAEMON")
    if env:
        return Path(env)
    target = Path(os.environ.get("CARGO_TARGET_DIR", REPO_ROOT / "target"))
    return target / "debug" / ("traction-daemon.exe" if os.name == "nt" else "traction-daemon")


def preflight(args):
    auth = Path(args.auth)
    if not auth.is_file():
        raise PreflightError("not-logged-in", f"no auth.json at {auth}")
    daemon = Path(args.daemon)
    if not daemon.is_file():
        raise PreflightError("daemon-missing", f"{daemon} not found; `cargo build -p traction-daemon`")
    npm = shutil.which(args.npm) or (args.npm if Path(args.npm).is_file() else None)
    if not npm:
        raise PreflightError("npm-missing", f"{args.npm!r} is not on PATH")
    return auth, daemon, npm


def install_opencode(npm, tmp: Path, major):
    cfg = MAJORS[major]
    prefix = tmp / major
    r = subprocess.run([npm, "install", "--prefix", str(prefix), f"{cfg['package']}@{cfg['version']}"],
                       capture_output=True, text=True, timeout=600)
    if r.returncode != 0:
        raise PreflightError("npm-install-failed", (r.stderr or r.stdout).strip()[-300:])
    exe = find_bin(prefix)
    v = subprocess.run([str(exe), "--version"], capture_output=True, text=True, timeout=60,
                       stdin=subprocess.DEVNULL)
    m = VERSION_RE.search(v.stdout + v.stderr)
    if not m or m.group(1) != cfg["version"]:
        raise PreflightError("opencode-version", f"{major}: expected {cfg['version']}, got {(v.stdout + v.stderr).strip()!r}")
    return exe, m.group(1)


def capture(args) -> int:
    try:
        auth, daemon, npm = preflight(args)
    except PreflightError as e:
        print(f"preflight: {e.reason}: {e.detail}", file=sys.stderr)
        return 2
    install_sigterm_as_interrupt()
    tmp = Path(tempfile.mkdtemp(prefix="traction-opencode-npm-"))
    try:
        try:
            programs = {m: install_opencode(npm, tmp, m) for m in MAJORS}
        except (PreflightError, OSError, subprocess.TimeoutExpired) as e:
            reason = getattr(e, "reason", "npm-install-failed")
            print(f"preflight: {reason}: {getattr(e, 'detail', e)}", file=sys.stderr)
            return 2
        out = Path(args.out)
        out.mkdir(parents=True, exist_ok=True)
        failed = 0
        for sc in SCENARIOS:
            if args.scenario and sc.name not in args.scenario:
                continue
            for major in sc.majors:
                if args.major and major not in args.major:
                    continue
                program, version = programs[major]
                try:
                    if not capture_scenario(sc, major, program, version, programs["v1"][0], daemon, auth, out,
                                            args.timeout):
                        failed += 1
                except Exception as e:  # noqa: BLE001 - report and move on
                    print(f"capture: {major}/{sc.name}: failed ({type(e).__name__}: {e})", file=sys.stderr)
                    failed += 1
        code = check(out)
        return 1 if failed or code else 0
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def main(argv=None) -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--check", action="store_true", help="check the fixtures on disk (no opencode call)")
    p.add_argument("--rescrub", action="store_true", help="re-apply the scrub rules, then check")
    p.add_argument("--out", default=str(DEFAULT_OUT))
    p.add_argument("--auth", default=str(Path.home() / ".local" / "share" / "opencode" / "auth.json"))
    p.add_argument("--daemon", default=str(default_daemon()), help="a built traction-daemon (or $TRACTION_DAEMON)")
    p.add_argument("--npm", default="npm")
    p.add_argument("--timeout", type=float, default=180.0, help="wall-clock limit per opencode call")
    p.add_argument("--scenario", action="append", choices=sorted({s.name for s in SCENARIOS}))
    p.add_argument("--major", action="append", choices=sorted(MAJORS))
    args = p.parse_args(argv)
    if args.check:
        return check(Path(args.out))
    if args.rescrub:
        return rescrub(Path(args.out))
    return capture(args)


if __name__ == "__main__":
    sys.exit(main())
