# Codex fixtures

Codex rollouts captured with synthetic prompts on throwaway Git repos. Most are from
`codex exec`. The `t3-linked-worktree` fixture uses lifecycle records from Codex app-server
under T3 Code with a loopback provider. See the [capture evidence](../../../../../docs/t3-attribution.md#ticket-25-evidence).
The Codex rollout tailer tests (`tests/codex_rollouts.rs`) replay the captures.

## Usage

```sh
# Capture (local only, never in CI; uses your Codex login, cheapest model by default):
python3 scripts/codex_fixtures.py
#   --scenario NAME   capture only some scenarios (repeatable)
#   --model MODEL     default: gpt-5.6-luna
#   --timeout SECS    hard wall-clock limit per codex call (default 240)

# Re-apply the scrub rules to fixtures already on disk (no codex call), then check:
python3 scripts/codex_fixtures.py --rescrub

# Check the committed fixtures (no codex needed; runs in CI):
python3 scripts/codex_fixtures.py --check

# Import a hand-captured Codex Desktop (or TUI) rollout made with synthetic prompts
# on a throwaway repo; it is scrubbed and checked like the others:
python3 scripts/codex_fixtures.py --import ~/.codex/sessions/YYYY/MM/DD/rollout-….jsonl \
    --name desktop-normal --repo /path/to/throwaway-repo

# Tests for the script itself
python3 -m unittest discover -s scripts -p 'test_*.py'
```

Each scenario runs with a fresh temp `HOME` and `CODEX_HOME` holding only a copy of your
`auth.json` (a refreshed login is copied back over an unchanged original), and a fresh temp
Git repo. A preflight (`codex` on `PATH`, parseable `--version`, a login, one short
`codex exec`) runs first and exits non-zero with `codex-missing`, `not-logged-in`,
`no-network` or `timeout`, writing nothing.

## Layout

```text
<scenario>/
  manifest.json            Codex version, capture date, OS, model, prompts, thread IDs, originators
  rollouts/rollout-*.jsonl the rollout file(s) Codex wrote under $CODEX_HOME/sessions/
```

Scenarios: `normal-multi-tool`, `tool-failure`, `apply-patch`, `interrupted-turn` (SIGINT a few
seconds after the first tool call), `api-error` (a model id the API rejects), `cwd-change`
(the second turn resumes from `<REPO>/sub`), `two-turns`. `local-provider` (`--oss`) is
captured only when ollama or LM Studio is installed; the tests cover the provider rule with an
edited copy.

Scrubbing replaces the temp repo, Codex home, home, temp dir, hostname and username with
`<REPO>`, `<CODEX_HOME>`, `<HOME>`, `<TMP>`, `<HOST>`, `<USER>`; redacts account and user IDs,
emails, tokens and keys; replaces base64 image payloads (`<IMAGE>`), `encrypted_content`
(`<ENCRYPTED>`), the timezone (`UTC`) and Codex's own instruction text (`<BASE_INSTRUCTIONS>`,
`<DEVELOPER>`). Thread, turn and call IDs are kept (the deterministic `event_id` needs them).
Prompts carry `TRACTION-CANARY-<scenario>` strings; `--check` fails on any leftover.

## Findings (codex-cli 0.169.0, `gpt-5.6-luna`, macOS, 2026-12-02)

- **Originator:** `codex exec` writes `originator: "codex_exec"`, `source: "exec"`,
  `history_mode: "paginated"`.
- **Record order of a turn:** `task_started`, developer messages (instructions), a user
  `<environment_context>` message (injected), `turn_context`, then the typed user `message`
  within milliseconds. The held `PROMPT_SUBMIT` rule holds.
- **Code mode:** every tool call is one `custom_tool_call` named `exec` (a script that calls
  `tools.exec_command` / `tools.apply_patch`). Its output is a list of `input_text` items
  starting `Script completed`. There is no exit-code header: a failing command is visible only
  when the script prints the `exec_command` result object (`{"chunk_id", "exit_code", …}`), as
  in `tool-failure`. Disabling code mode (`--disable code_mode_host`) breaks the tool instead of
  falling back to `exec_command`.
- **Interrupt:** the open call's output becomes `"aborted by user after …"`, an injected
  `<turn_aborted>` user message follows, then `turn_aborted` with `reason: "interrupted"`.
- **API error:** `task_complete` carries `error: {message, codex_error_info: "model_not_found"}`;
  no separate error record is written.
- **Resume:** `codex exec resume <thread>` appends to the same rollout file; run from another
  folder, its `turn_context.cwd` (and `<environment_context>`) is that folder.
