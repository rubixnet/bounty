# OpenCode fixtures

Real OpenCode output, captured from the real `opencode run` with synthetic prompts on a throwaway Git repo, for
both majors the Traction plugin supports: `v1/` (`opencode-ai@1.19.6`) and `v2/` (`@opencode/cli@2.4.3`). They feed
the plugin-post and `opencode.db` poller tests. They never come from anyone's real work.

## Usage

```sh
# Capture (local only, never in CI). Needs npm, a built traction-daemon and a login in
# ~/.local/share/opencode/auth.json; uses the free model pinned in the script.
cargo build -p traction-daemon
python3 scripts/opencode_fixtures.py
#   --scenario NAME / --major v1|v2   capture only some (repeatable)
#   --daemon PATH  --auth PATH  --npm PROG  --timeout SECS

python3 scripts/opencode_fixtures.py --rescrub   # re-apply the scrub rules, then check
python3 scripts/opencode_fixtures.py --check     # runs in CI
python3 -m unittest discover -s scripts -p 'test_*.py'
```

Each run uses a fresh temp `HOME`, XDG dirs, `OPENCODE_DB` and Git repo. Only `auth.json` is copied in (and
deleted with the temp dir); your own OpenCode database, sessions and config are never read. The plugin is installed
with `traction-daemon install opencode --config-dir <temp>` (so the installer's own major rule decides which command
files exist) and posts to a loopback capture server (`TRACTION_PORT`, a dummy `TRACTION_TOKEN`) that records every body
verbatim and answers like the daemon (`{"paused":true}`, `{"resumed":true}`, else `{}`). Preflight (`not-logged-in`,
`daemon-missing`, `npm-missing`, npm install, version pin) writes nothing on failure.

## Layout

```text
<major>/<scenario>/
  posts.jsonl    every plugin post body, in arrival order
  db.json        sqlite_master DDL + rows of the V1 (session/message/part) and V2 (session_v2/session_message/session_part)
                 tables that exist; read mode=ro after the run; `data` columns parsed as JSON
  manifest.json  versions, model, prompts, commands, post kinds, message counts after each step, process names, runs
```

Scenarios (both majors): `normal-multi-tool`, `tool-failure` (a failing shell command plus a read of a missing
file), `interrupted-turn` (SIGINT two seconds after the first `tool_pre` post), `api-error` (a model id that does not
exist), `two-turns` (`--continue`-style second run on the same session), `stop-resume-track` (a prompt, then
`/stop-track` and `/resume-track` against its session). `v2/command-collision` is V2 with the V1 command files
installed too, and records which command won (`winner: markdown`).

V1 runs commands with `opencode run --command NAME --session ID`; V2's `run` has no such flag and treats `/stop-track`
as prompt text, so the V2 commands go through `opencode api --standalone POST /api/session/ID/command`.

`--check` fails on: a missing scenario or manifest key, invalid JSONL, leftover home/temp paths, emails, account
identifiers, secrets, or this machine's username/hostname/home; no `TRACTION-CANARY` string in a scenario's posts; and,
for `stop-resume-track`, anything but exactly one `pause`, one `resume`, one `prompt` post, one stored user message, and
no assistant message beyond the first turn's (the commands stored no user message and made no model call).

Scrubbing replaces the temp repo, config dir, home, temp root, hostname and username with `<REPO>`,
`<OPENCODE_CONFIG>`, `<HOME>`, `<TMP>`, `<HOST>`, `<USER>`, and redacts emails, account keys, and tokens. Session,
message and call ids are kept.

## Findings

See `.scratch/step-1d/notes.md`, "1d-ii fixture capture findings". Short form: one dual-export `traction.ts` loads on
both majors; on 2.4.3 a markdown `/stop-track` shadows the plugin's, so major 2 gets no command files; V2 processes are
`opencode` + `opencode.exe`; V2 prompt posts carry no model; V1 wraps `run` messages in JSON quotes.
