#!/usr/bin/env python3
"""Capture and check Codex rollout fixtures for the Traction daemon tests.

Capture (local only, never in CI; needs a logged-in `codex` on PATH):

    python3 scripts/codex_fixtures.py

Check the committed fixtures (no `codex` needed; safe in CI):

    python3 scripts/codex_fixtures.py --check

Re-apply the scrub rules to fixtures already on disk (no `codex` call):

    python3 scripts/codex_fixtures.py --rescrub

Import a hand-captured rollout (Codex Desktop, or the interactive TUI) made
with synthetic prompts on a throwaway repo:

    python3 scripts/codex_fixtures.py --import PATH --name desktop-normal --repo REPO

Capture drives the real `codex exec` with the synthetic prompts below on a
fresh throwaway Git repo, with a fresh temp HOME and CODEX_HOME that hold only
a copy of your `auth.json`, so your own config, history and rollouts are never
read. Each scenario's rollout files (`$CODEX_HOME/sessions/**/rollout-*.jsonl`)
are scrubbed of machine-specific and account values and written to the fixture
folder with a manifest. Nothing else under CODEX_HOME is read, and no
`*.sqlite` file is ever opened.

If Codex refreshes the login while capturing, the refreshed `auth.json` is
copied back over the original (only when the original is unchanged since it was
copied), so a rotated refresh token never logs you out.

Standard library only, Python 3.9+.
"""

from __future__ import annotations

import argparse
import datetime
import json
import os
import platform
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUT = REPO_ROOT / "crates" / "traction-daemon" / "tests" / "data" / "codex"
DEFAULT_MODEL = "gpt-5.6-luna"

CANARY = "TRACTION-CANARY"
FIXTURE_GIT_NAME = "Traction Fixture"
FIXTURE_GIT_EMAIL = "fixture@example.invalid"


def c(name):
    return f"{CANARY}-{name}"


# ---------------------------------------------------------------- scenarios


class Turn:
    def __init__(self, prompt, subdir="", model=None, interrupt_after=None, oss=False, flags=()):
        self.prompt = prompt
        self.flags = list(flags)  # extra `codex exec` flags
        self.subdir = subdir  # run from <repo>/<subdir> (a cwd change on resume)
        self.model = model  # overrides the capture model (an invalid one forces an API error)
        self.interrupt_after = interrupt_after  # SIGINT once a tool call is in the rollout
        self.oss = oss


class Scenario:
    def __init__(self, name, turns, note="", optional=False):
        self.name = name
        self.turns = turns  # first turn starts the session, later ones resume it
        self.note = note
        self.optional = optional


SCENARIOS = [
    Scenario(
        "normal-multi-tool",
        [
            Turn(
                "Run the shell command `ls`, then run `cat README.md`. "
                f"Then reply with one short sentence that includes the phrase {c('normal-multi-tool')}."
            )
        ],
    ),
    Scenario(
        "tool-failure",
        [
            Turn(
                f"Run exactly this shell command once: `ls missing-{c('tool-failure')}.txt` "
                "(it fails). Do not retry. Show me the whole command result, including its exit code, "
                "then report the failure in one sentence and do nothing else."
            )
        ],
        note="Code mode (the default): the command runs inside the `exec` script tool.",
    ),
    Scenario(
        "apply-patch",
        [
            Turn(
                "Use the apply_patch tool to create a file named notes.txt containing exactly the line "
                f"'{c('apply-patch')}'. Do nothing else and reply with one short sentence."
            )
        ],
    ),
    Scenario(
        "interrupted-turn",
        [
            Turn(
                f"Run the shell command `sleep 120 && echo {c('interrupted-turn')}` and wait for it.",
                interrupt_after=3.0,
            )
        ],
        note="SIGINT sent to `codex exec` a few seconds after its first tool call reached the rollout.",
    ),
    Scenario(
        "api-error",
        [Turn(f"Reply with the phrase {c('api-error')}.", model="traction-no-such-model")],
        note="Forced with a model id the API rejects.",
    ),
    Scenario(
        "cwd-change",
        [
            Turn(f"Run the shell command `pwd` and reply with the phrase {c('cwd-change')}-1."),
            Turn(f"Run the shell command `pwd` and reply with the phrase {c('cwd-change')}-2.", subdir="sub"),
        ],
        note="The second turn resumes the session from <REPO>/sub.",
    ),
    Scenario(
        "two-turns",
        [
            Turn(f"Reply with the phrase {c('two-turns')}-1 and do nothing else."),
            Turn(f"Run the shell command `ls` and reply with the phrase {c('two-turns')}-2."),
        ],
    ),
    Scenario(
        "local-provider",
        [Turn(f"Reply with the phrase {c('local-provider')}.", oss=True)],
        note="`--oss`: captured only when a local provider (ollama or lmstudio) is installed.",
        optional=True,
    ),
]
SCENARIO_NAMES = [s.name for s in SCENARIOS]
REQUIRED = [s.name for s in SCENARIOS if not s.optional]

# ---------------------------------------------------------------- scrubbing

MANIFEST_KEYS = ["scenario", "codex_version", "captured_at", "os", "simulated", "originators"]

HOME_PATH_RE = re.compile(
    r"(/Users/(?!<)[^/\"\\\s]+|/home/(?!<)[^/\"\\\s]+|[A-Za-z]:(\\\\|\\|/)Users(\\\\|\\|/)(?!<)[^\\/\"\s]+)"
)
TEMP_PATH_RE = re.compile(
    r"(/private/var/folders/|/var/folders/|/private/tmp/|(?<![\w<])/tmp/|AppData(\\\\|\\|/)Local(\\\\|\\|/)Temp)"
)
EMAIL_RE = re.compile(r"[A-Za-z0-9._%+-]+@(?!example\.invalid\b)[A-Za-z0-9.-]+\.[A-Za-z]{2,}")
ACCOUNT_KEYS = (
    "account_id|creator_account_id|creator_user_id|user_id|login_owner_id|chatgpt_account_id"
    "|organization_id|org_id|project_id|accountUuid|api_key|access_token|refresh_token|id_token"
)
ACCOUNT_KEYS_RE = re.compile(r"\"(" + ACCOUNT_KEYS + r")\"\s*:\s*\"(?!<)[^\"]+\"")
SECRET_VALUE_RE = re.compile(
    r"(sk-[A-Za-z0-9_-]{16,}|Bearer\s+(?!<|\$)[A-Za-z0-9._-]{16,}|eyJ[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{10,})"
)
IMAGE_RE = re.compile(r"data:image/([a-z0-9.+-]+);base64,(?!<)[A-Za-z0-9+/=]{16,}")
# The user's timezone (a location hint) in the injected environment context.
TIMEZONE_RE = re.compile(r"<timezone>(?!UTC<)[^<]*</timezone>")
TIMEZONE_KEY_RE = re.compile(r"\"timezone\"\s*:\s*\"(?!UTC\")[^\"]*\"")
# Opaque or bulky fields replaced whole: encrypted reasoning, the model's
# base instructions (vendor prompt text, not fixture material).
BULK_KEYS_RE = re.compile(r"\"(encrypted_content)\"\s*:\s*\"(?!<)(?:[^\"\\]|\\.)*\"")


def local_identity():
    """This machine's own values (only meaningful where the check runs)."""
    out = []
    home = str(Path.home())
    if len(home) > 3:
        out.append(("home path", home))
    host = socket.gethostname().split(".")[0]
    if len(host) >= 4:
        out.append(("hostname", host))
    return out


def scan_text(text: str, where: str, errors: list):
    for label, rx in [
        ("home path", HOME_PATH_RE),
        ("temp path", TEMP_PATH_RE),
        ("email", EMAIL_RE),
        ("account identifier", ACCOUNT_KEYS_RE),
        ("secret", SECRET_VALUE_RE),
        ("image payload", IMAGE_RE),
        ("encrypted blob", BULK_KEYS_RE),
        ("timezone", TIMEZONE_RE),
        ("timezone", TIMEZONE_KEY_RE),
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


def scrub_line(line: str, pairs) -> str:
    """Scrubs one rollout line; the base instructions are replaced whole."""
    for old, new in pairs:
        line = line.replace(old, new)
    try:
        record = json.loads(line)
    except ValueError:
        record = None
    payload = record.get("payload") if isinstance(record, dict) else None
    if isinstance(payload, dict):
        changed = False
        if record.get("type") == "session_meta" and isinstance(payload.get("base_instructions"), dict):
            payload["base_instructions"]["text"] = "<BASE_INSTRUCTIONS>"
            changed = True
        # Developer messages are Codex's own instructions (vendor text, never a prompt).
        if payload.get("type") == "message" and payload.get("role") == "developer":
            for item in payload.get("content") or []:
                if isinstance(item, dict) and isinstance(item.get("text"), str) and item["text"] != "<DEVELOPER>":
                    item["text"] = "<DEVELOPER>"
                    changed = True
        if changed:
            line = json.dumps(record, ensure_ascii=False, separators=(",", ":"))
    line = TIMEZONE_RE.sub("<timezone>UTC</timezone>", line)
    line = TIMEZONE_KEY_RE.sub('"timezone":"UTC"', line)
    line = IMAGE_RE.sub(lambda m: f"data:image/{m.group(1)};base64,<IMAGE>", line)
    line = BULK_KEYS_RE.sub(lambda m: f'"{m.group(1)}":"<ENCRYPTED>"', line)
    line = EMAIL_RE.sub("fixture@example.invalid", line)
    line = ACCOUNT_KEYS_RE.sub(lambda m: f'"{m.group(1)}":"<REDACTED>"', line)
    line = SECRET_VALUE_RE.sub("<REDACTED>", line)
    return line


def scrub_text(text: str, pairs) -> str:
    out = []
    for line in text.splitlines():
        out.append(scrub_line(line, pairs) if line.strip() else line)
    return "\n".join(out) + ("\n" if text.endswith("\n") else "")


# ---------------------------------------------------------------- check


def rollout_files(d: Path):
    return sorted((d / "rollouts").glob("*.jsonl")) if (d / "rollouts").is_dir() else []


def check(out: Path) -> int:
    errors = []
    if not out.is_dir():
        print(f"check: fixture folder {out} is missing", file=sys.stderr)
        return 1
    names = sorted(p.name for p in out.iterdir() if p.is_dir())
    for name in REQUIRED:
        if name not in names:
            errors.append(f"{name}: scenario folder missing")
    for name in names:
        d = out / name
        texts = []
        mpath = d / "manifest.json"
        manifest = {}
        try:
            manifest = json.loads(mpath.read_text(encoding="utf-8"))
            for k in MANIFEST_KEYS:
                if k not in manifest:
                    errors.append(f"{name}/manifest.json: missing key {k}")
            if manifest.get("scenario") != name:
                errors.append(f"{name}/manifest.json: scenario is {manifest.get('scenario')!r}")
            texts.append((f"{name}/manifest.json", mpath.read_text(encoding="utf-8")))
        except (OSError, ValueError) as e:
            errors.append(f"{name}/manifest.json: unreadable ({e})")
        rollouts = rollout_files(d)
        if not rollouts:
            errors.append(f"{name}: no rollouts/*.jsonl")
        for p in rollouts:
            rel = p.relative_to(d).as_posix()
            if not re.fullmatch(r"rollout-[A-Za-z0-9T_.:-]+\.jsonl", p.name):
                errors.append(f"{name}/{rel}: not a rollout-*.jsonl name")
            t = p.read_text(encoding="utf-8")
            texts.append((f"{name}/{rel}", t))
            for i, line in enumerate(t.splitlines(), 1):
                if not line.strip():
                    continue
                try:
                    json.loads(line)
                except ValueError:
                    errors.append(f"{name}/{rel}: line {i} is not valid JSON")
        for where, t in texts:
            scan_text(t, where, errors)
        if not manifest.get("simulated") and not any(CANARY in t for w, t in texts if "rollouts/" in w):
            if not manifest.get("no_canary"):
                errors.append(f"{name}: no {CANARY} canary string in its rollouts")
    if errors:
        for e in errors:
            print("check: " + e, file=sys.stderr)
        print(f"check: FAILED ({len(errors)} problems)", file=sys.stderr)
        return 1
    print(f"check: ok ({len(names)} scenarios in {out})")
    return 0


def rescrub(out: Path) -> int:
    if not out.is_dir():
        print(f"rescrub: fixture folder {out} is missing", file=sys.stderr)
        return 1
    pairs = scrub_pairs(machine_values())
    for d in sorted(p for p in out.iterdir() if p.is_dir()):
        for p in rollout_files(d) + [d / "manifest.json"]:
            if p.is_file():
                text = p.read_text(encoding="utf-8")
                p.write_text(scrub_text(text, pairs) if p.suffix == ".jsonl" else scrub_plain(text, pairs), encoding="utf-8")
    print(f"rescrub: done ({out})")
    return check(out)


def scrub_plain(text: str, pairs) -> str:
    for old, new in pairs:
        text = text.replace(old, new)
    return EMAIL_RE.sub("fixture@example.invalid", text)


def machine_values():
    values = [(str(Path.home()), "<HOME>")]
    try:
        import getpass

        values.append((getpass.getuser(), "<USER>"))
    except Exception:  # noqa: BLE001 - no user name is fine
        pass
    host = socket.gethostname()
    values += [(host, "<HOST>"), (host.split(".")[0], "<HOST>")]
    return values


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


def run_bounded(argv, timeout, env, cwd, on_tick=None):
    """Runs argv; on_tick(proc) is called every 0.25 s. Returns (code, stdout, stderr, timed_out)."""
    out_f = tempfile.TemporaryFile()
    err_f = tempfile.TemporaryFile()
    proc = popen_group(argv, stdin=subprocess.DEVNULL, stdout=out_f, stderr=err_f, env=env, cwd=cwd)
    deadline = time.monotonic() + timeout
    timed_out = False
    while proc.poll() is None:
        if time.monotonic() > deadline:
            timed_out = True
            kill_tree(proc)
            break
        if on_tick:
            on_tick(proc)
        time.sleep(0.25)
    out_f.seek(0)
    err_f.seek(0)
    return proc.returncode, out_f.read().decode("utf-8", "replace"), err_f.read().decode("utf-8", "replace"), timed_out


# ---------------------------------------------------------------- capture


class PreflightError(Exception):
    def __init__(self, reason, detail=""):
        super().__init__(reason)
        self.reason = reason
        self.detail = detail


VERSION_RE = re.compile(r"(\d+\.\d+\.\d+(?:-[A-Za-z0-9.]+)?)")


def source_codex_home() -> Path:
    env = os.environ.get("CODEX_HOME")
    return Path(env) if env else Path.home() / ".codex"


def child_env(home: Path, codex_home: Path):
    keep = ["PATH", "SYSTEMROOT", "SystemRoot", "COMSPEC", "PATHEXT", "TERM", "LANG", "OPENAI_API_KEY"]
    env = {k: os.environ[k] for k in keep if k in os.environ}
    env.update(
        {
            "HOME": str(home),
            "USERPROFILE": str(home),
            "CODEX_HOME": str(codex_home),
            "TMPDIR": str(home / "tmp"),
            "GIT_CONFIG_NOSYSTEM": "1",
            "NO_COLOR": "1",
        }
    )
    return env


def classify_failure(text: str) -> str:
    low = text.lower()
    if any(k in low for k in ("not logged in", "login", "unauthorized", "401", "api key")):
        return "not-logged-in"
    if any(k in low for k in ("network", "connect", "dns", "timed out", "stream disconnected")):
        return "no-network"
    return "codex-failed"


def make_repo(repo: Path, env):
    (repo / "sub").mkdir(parents=True)
    (repo / "README.md").write_text("# Fixture repo\n\nA throwaway repo for Traction fixtures.\n")
    (repo / "sub" / "hello.txt").write_text("hello\n")
    git = ["git", "-c", f"user.name={FIXTURE_GIT_NAME}", "-c", f"user.email={FIXTURE_GIT_EMAIL}",
           "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"]
    for args in (["init", "-q"], ["add", "."], ["commit", "-q", "-m", "fixture"]):
        subprocess.run(git + args, cwd=repo, env=env, check=True, capture_output=True)


class Sandbox:
    """A temp HOME + CODEX_HOME (holding a copy of auth.json) + repo."""

    def __init__(self, auth_src: Path):
        self.auth_src = auth_src
        self.root = Path(tempfile.mkdtemp(prefix="traction-codex-"))
        self.home = self.root / "home"
        self.codex_home = self.home / ".codex"
        self.repo = self.root / "repo"
        (self.home / "tmp").mkdir(parents=True)
        self.codex_home.mkdir()
        self.original = None
        if auth_src.is_file():
            self.original = auth_src.read_bytes()
            shutil.copyfile(auth_src, self.codex_home / "auth.json")
        self.env = child_env(self.home, self.codex_home)
        make_repo(self.repo, self.env)

    def rollouts(self):
        return sorted((self.codex_home / "sessions").rglob("rollout-*.jsonl"))

    def close(self):
        copy = self.codex_home / "auth.json"
        if self.original is not None and copy.is_file():
            refreshed = copy.read_bytes()
            # Copy a refreshed login back only over the unchanged original.
            if refreshed != self.original and self.auth_src.read_bytes() == self.original:
                tmp = self.auth_src.with_name(self.auth_src.name + ".traction-tmp")
                tmp.write_bytes(refreshed)
                os.replace(tmp, self.auth_src)
                print("capture: Codex refreshed the login; copied the new auth.json back", file=sys.stderr)
        shutil.rmtree(self.root, ignore_errors=True)


def exec_argv(prog, turn: Turn, model, thread_id=None):
    argv = [prog, "exec"]
    if thread_id:
        argv += ["resume", thread_id]
    argv += ["--json", "--skip-git-repo-check"]
    if turn.oss:
        argv += ["--oss"]
    else:
        argv += ["-m", turn.model or model]
    if not thread_id:
        argv += ["-s", "workspace-write"]
    argv += turn.flags + ["-c", 'approval_policy="never"', turn.prompt]
    return argv


THREAD_RE = re.compile(r'"thread_id"\s*:\s*"([0-9a-f-]{36})"')


def preflight(prog_arg: str, model: str, timeout: float):
    prog = shutil.which(prog_arg) or (prog_arg if Path(prog_arg).is_file() else None)
    if not prog:
        raise PreflightError("codex-missing", f"{prog_arg!r} is not on PATH")
    try:
        r = subprocess.run([prog, "--version"], capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired) as e:
        raise PreflightError("codex-missing", str(e))
    m = VERSION_RE.search(r.stdout + r.stderr)
    if r.returncode != 0 or not m:
        raise PreflightError("codex-missing", "cannot read `codex --version`")
    version = m.group(1)
    auth = source_codex_home() / "auth.json"
    if not auth.is_file() and "OPENAI_API_KEY" not in os.environ:
        raise PreflightError("not-logged-in", "no auth.json in CODEX_HOME and no OPENAI_API_KEY")
    box = Sandbox(auth)
    try:
        code, out, err, timed_out = run_bounded(
            exec_argv(prog, Turn("Reply with the single word OK."), model), timeout, box.env, box.repo
        )
    finally:
        box.close()
    if timed_out:
        raise PreflightError("timeout", f"`codex exec` took over {timeout:.0f}s")
    if code != 0 or '"turn.completed"' not in out:
        raise PreflightError(classify_failure(out + err), (err or out).strip()[-300:])
    return prog, version


def capture_scenario(sc: Scenario, prog, version, out: Path, timeout, model):
    box = Sandbox(source_codex_home() / "auth.json")
    runs = []
    try:
        thread_id = None
        for turn in sc.turns:
            cwd = box.repo / turn.subdir if turn.subdir else box.repo
            state = {"sent": None}

            def tick(proc, turn=turn, state=state):
                if turn.interrupt_after is None or state["sent"]:
                    return
                if state.get("seen") is None and any(
                    '"function_call"' in p.read_text(encoding="utf-8", errors="replace")
                    or '"custom_tool_call"' in p.read_text(encoding="utf-8", errors="replace")
                    for p in box.rollouts()
                ):
                    state["seen"] = time.monotonic()
                if state.get("seen") and time.monotonic() - state["seen"] >= turn.interrupt_after:
                    interrupt(proc)
                    state["sent"] = True

            code, stdout, stderr, timed_out = run_bounded(
                exec_argv(prog, turn, model, thread_id), timeout, box.env, cwd, on_tick=tick
            )
            # Let Codex finish writing the rollout after an interrupt.
            time.sleep(1.0)
            m = THREAD_RE.search(stdout)
            if m and not thread_id:
                thread_id = m.group(1)
            runs.append({"exit_code": code, "timed_out": timed_out, "interrupted": bool(state["sent"])})
        rollouts = box.rollouts()
        if not rollouts:
            print(f"capture: {sc.name}: no rollout written; skipped", file=sys.stderr)
            return False
        pairs = scrub_pairs(
            [
                (str(box.repo), "<REPO>"),
                (str(box.codex_home), "<CODEX_HOME>"),
                (str(box.home / "tmp"), "<TMP>"),
                (str(box.home), "<HOME>"),
                (str(box.root), "<TMP>"),
            ]
            + machine_values()
        )
        target = out / sc.name
        if target.exists():
            shutil.rmtree(target)
        (target / "rollouts").mkdir(parents=True)
        originators, threads = set(), []
        for p in rollouts:
            text = p.read_text(encoding="utf-8")
            for line in text.splitlines():
                try:
                    r = json.loads(line)
                except ValueError:
                    continue
                if r.get("type") == "session_meta" and isinstance(r.get("payload"), dict):
                    originators.add(str(r["payload"].get("originator")))
                    threads.append(str(r["payload"].get("id")))
            (target / "rollouts" / p.name).write_text(scrub_text(text, pairs), encoding="utf-8")
        manifest = {
            "scenario": sc.name,
            "codex_version": version,
            "captured_at": datetime.date.today().isoformat(),
            "os": {"darwin": "macos", "win32": "windows"}.get(sys.platform, "linux"),
            "os_release": platform.release(),
            "simulated": False,
            "note": sc.note,
            "model": "oss" if any(t.oss for t in sc.turns) else model,
            "prompts": [t.prompt for t in sc.turns],
            "thread_ids": sorted(set(threads)),
            "originators": sorted(originators),
            "rollouts": [p.name for p in rollouts],
            "runs": runs,
        }
        (target / "manifest.json").write_text(
            scrub_plain(json.dumps(manifest, indent=2) + "\n", pairs), encoding="utf-8"
        )
        print(f"capture: {sc.name}: {len(rollouts)} rollout(s), runs {runs}")
        return True
    finally:
        box.close()


def local_provider_available():
    return shutil.which("ollama") is not None or shutil.which("lms") is not None


def capture(args) -> int:
    try:
        prog, version = preflight(args.codex, args.model, args.preflight_timeout)
    except PreflightError as e:
        print(f"preflight: {e.reason}: {e.detail}", file=sys.stderr)
        return 2
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    wanted = args.scenario or SCENARIO_NAMES
    failed = 0
    for sc in SCENARIOS:
        if sc.name not in wanted:
            continue
        if any(t.oss for t in sc.turns) and not local_provider_available():
            print(f"capture: {sc.name}: no local provider installed; skipped (tests use an edited copy)")
            continue
        try:
            if not capture_scenario(sc, prog, version, out, args.timeout, args.model):
                failed += 1
        except Exception as e:  # noqa: BLE001 - report and move on
            print(f"capture: {sc.name}: failed ({type(e).__name__}: {e})", file=sys.stderr)
            failed += 1
    code = check(out)
    return 1 if failed or code else 0


def import_rollout(args) -> int:
    src = Path(args.import_path)
    if not re.fullmatch(r"rollout-.*\.jsonl", src.name) or not src.is_file():
        print("import: expected a rollout-*.jsonl file", file=sys.stderr)
        return 2
    if not args.name or not args.repo:
        print("import: --name and --repo are required", file=sys.stderr)
        return 2
    pairs = scrub_pairs(
        [(str(Path(args.repo)), "<REPO>"), (str(source_codex_home()), "<CODEX_HOME>")]
        + [(str(Path.home()), "<HOME>")]
        + machine_values()
    )
    text = src.read_text(encoding="utf-8")
    originators, threads, version = set(), [], ""
    for line in text.splitlines():
        try:
            r = json.loads(line)
        except ValueError:
            continue
        if r.get("type") == "session_meta" and isinstance(r.get("payload"), dict):
            originators.add(str(r["payload"].get("originator")))
            threads.append(str(r["payload"].get("id")))
            version = version or str(r["payload"].get("cli_version", ""))
    target = Path(args.out) / args.name
    if target.exists():
        shutil.rmtree(target)
    (target / "rollouts").mkdir(parents=True)
    (target / "rollouts" / src.name).write_text(scrub_text(text, pairs), encoding="utf-8")
    manifest = {
        "scenario": args.name,
        "codex_version": version,
        "captured_at": datetime.date.today().isoformat(),
        "os": {"darwin": "macos", "win32": "windows"}.get(sys.platform, "linux"),
        "simulated": False,
        "note": "hand-captured with synthetic prompts on a throwaway repo",
        "thread_ids": sorted(set(threads)),
        "originators": sorted(originators),
        "rollouts": [src.name],
    }
    (target / "manifest.json").write_text(scrub_plain(json.dumps(manifest, indent=2) + "\n", pairs), encoding="utf-8")
    return check(Path(args.out))


def main(argv=None) -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--check", action="store_true", help="check the fixtures on disk (no codex call)")
    p.add_argument("--rescrub", action="store_true", help="re-apply the scrub rules, then check")
    p.add_argument("--import", dest="import_path", help="import a hand-captured rollout-*.jsonl")
    p.add_argument("--name", help="scenario name for --import")
    p.add_argument("--repo", help="the throwaway repo path the imported rollout used")
    p.add_argument("--out", default=str(DEFAULT_OUT))
    p.add_argument("--codex", default="codex", help="the codex program")
    p.add_argument("--model", default=DEFAULT_MODEL)
    p.add_argument("--timeout", type=float, default=240.0, help="wall-clock limit per codex call")
    p.add_argument("--preflight-timeout", type=float, default=120.0)
    p.add_argument("--scenario", action="append", choices=SCENARIO_NAMES)
    args = p.parse_args(argv)
    if args.check:
        return check(Path(args.out))
    if args.rescrub:
        return rescrub(Path(args.out))
    if args.import_path:
        return import_rollout(args)
    return capture(args)


if __name__ == "__main__":
    sys.exit(main())
