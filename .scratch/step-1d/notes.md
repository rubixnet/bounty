# Step 1d grill notes (OpenCode + Codex Adapters)

Grilled 2026-12-01 against `docs/steps.md`, `docs/protocol.md`, `docs/adr/`, `docs/criteria.md` and the
Claude Code Adapter in `crates/traction-daemon/src/claude_code/` + `coverage.rs`.

## Facts found (not decisions)

Local evidence (record types/keys only, no content read):
- 18 local rollouts, all `originator: "Codex Desktop"`, `cli_version` 0.126–0.171 alpha; installed `codex-cli 0.169.0`.
- Each tool call appears as `response_item` `function_call`/`custom_tool_call` (+`_output`, `call_id`) AND as
  `event_msg` `item_completed`. `function_call_output` records exist with no `call_id` (only `name`/`namespace`).
- Tool outputs have many shapes: plain text (with or without an `Exit code`/`Process exited with code` line),
  `input_text`/`input_image` lists, JSON strings (`{metadata, output}`, `{page_id}`, …). No structured status field.
- OpenCode 1.19.6 installed; `opencode.db` has `session`/`message`/`part` with `time_created`/`time_updated`;
  tool parts are rewritten in place as `state.status` moves pending → running → completed/error.

codex-rs (`main` @18cf9ef, same at `rust-v0.171.0`):
- Persisted `event_msg`: `task_started`, `task_complete`, `turn_aborted`, `token_count`, `thread_settings_applied`,
  `thread_goal_updated`, `thread_rolled_back`, filtered `item_completed`. `user_message`/`agent_message`/… only when
  `session_meta.history_mode` is `legacy` (the default; app-server clients may pick `paginated`).
- `Error`/`StreamError`/`Warning`/`ItemStarted`/`ExecCommandBegin/End` are never persisted. Errors appear only as
  `task_complete.error: Option<ErrorEvent{message, codex_error_info}>` and optional `turn_aborted.error`.
- `TurnAbortReason`: `interrupted`, `replaced`, `review_ended`, `budget_limited`.
- Originators: `codex_cli_rs` (default), `codex-tui` (newer TUI via embedded app-server, inferred), `codex_exec`,
  `Codex Desktop`, `codex_vscode`, SDK/app-server/mcp-server values; override env `CODEX_INTERNAL_ORIGINATOR_OVERRIDE`.
- File name `rollout-<ts>-<thread_id>.jsonl`; after `thread/revert`, `rollout-<ts>-<thread_id>_<rollout_id>.jsonl`.
  Rollouts older than 7 days are recompressed to `.jsonl.zst` (the `.jsonl` disappears). `CODEX_HOME` is honoured.
- Subagent rollouts are separate files: `source.subagent` = `review | compact | thread_spawn{parent_thread_id,…} |
  memory_consolidation | other(..)`; `guardian` is the automatic approval reviewer.
- `model_provider` built-in local ids: `ollama`, `lmstudio`, legacy `ollama-chat`.

OpenCode (`v1.19.6` = f4e363c, `main` @cb61b68):
- 1.19.x is the legacy V1 line (npm `opencode-ai`). V2 is `@opencode/cli` 2.4.3 (2.0.0 on 2026-09-11), same binary
  name. **V1 plugins do not run in V2.** V2 reads both `plugin` and `plugins` keys.
- V1 loads `{plugin,plugins}/*.{ts,js}` from `~/.config/opencode/` and `.opencode/`, under Bun.
- V1 hooks: no supported way to block a prompt or command; a throwing hook fails the command with an error.
  `permission.ask` has no call site in 1.19.6. V1 `event` hook only sees events for the plugin's directory.
- DB since v1.2.0 at `xdgData/opencode/opencode.db` (`~/.local/share/opencode` on every OS, inferred);
  overrides `OPENCODE_DB`, channel builds use `opencode-<channel>.db`. V2 keeps `opencode.db` (schema unchecked).
- Tool part `state.status`: `pending | running | completed | error`, with `time.start/end`.

## Decisions — Round 1

- **D1 Split.** 1d becomes **1d-i: Codex rollout tailer** (Rust only, first) and **1d-ii: OpenCode plugin + DB
  poller** (TS + Rust), each with its own spec and tickets under `.scratch/step-1d/`. The "zero duplicates across
  all 3 fixture sets" gate item is checked at the end of 1d-ii.
- **D2 Codex tool events from `response_item` only.** `function_call`/`custom_tool_call` → `TOOL_PRE`, matching
  `*_output` (by `call_id`) → `TOOL_POST`/`TOOL_FAIL`. `event_msg` `item_completed` is ignored entirely (it
  duplicates tool calls in paginated mode). An output with no matching call emits nothing.
- **D3 Codex subagent rollouts are skipped.** Any rollout whose `session_meta.source` is `subagent` (incl.
  `guardian`, `thread_spawn`) emits nothing, not even `SUBAGENT_START`/`STOP`; the parent's open turn window covers
  their edits. Known v1 gap: no Codex subagent events.
- **D4 Codex `PROMPT_SUBMIT` carries prompt metrics.** `task_started` → `PROMPT_SUBMIT` stamped with
  `task_started`'s timestamp, with `prompt_char_len`, `has_stacktrace`, `repo_symbol_hits` computed in memory from
  the turn's first non-injected user `message` (same reducer as Claude, text dropped immediately). Injected context
  (`<environment_context>`, `<user_instructions>`, AGENTS.md blocks) is excluded like Claude's `isMeta`. Hold/flush
  rule: see Round 2.
- **D5 Codex reuses the tailer engine.** Extract the generic inode + byte-offset tail engine from
  `claude_code/tailer.rs` into a shared module; per-Harness line mapping stays separate. Same rules: first-ever start
  begins at the end of existing files, later files start at 0, offsets persisted through the single writer, Windows
  share flags, notify-driven with no polling. `transcript_offset` gains a `harness_id`. Watch root
  `$CODEX_HOME/sessions` (default `~/.codex/sessions`); never touch `*.sqlite`. A vanished `.jsonl` (recompressed to
  `.jsonl.zst` after 7 days) is not a truncation: its offset row is dropped and `.zst` is never read.
- **D6 Codex session/cwd.** `session_meta` → synthesized `SESSION_START` (`cwd`, `model_id` from `turn_context.model`).
  A `turn_context` whose `cwd` differs from the session's current one → `CWD_CHANGE`. Codex writes no session end, so
  Codex sessions never emit `SESSION_END`; turns close via turn-end records or `STALE_TURN_TIMEOUT`.
- **D7 OpenCode plugin is a thin forwarder.** New `POST /v1/hooks/opencode` takes the plugin's raw hook payloads,
  allowlist-parses them like `/v1/hooks/claude-code`, reduces prompt text in memory and maps in Rust. The plugin is
  ~100 lines of zero-dependency TS.
- **D8 One "live coverage" rule for all Harnesses.** `harness_plugin` counts as live (like `harness_hook`),
  `harness_db_poll` as tailed, in the existing `HookCoverage` rule, renamed "live coverage" in `docs/protocol.md`;
  `HOOK_COVERAGE_SKEW` kept. Poller `event_id` derived from `(part.id, state.status)` / `message.id`.
- **D9 Poller liveness.** A file watcher on the `opencode.db` folder (`-wal` changes) wakes the poller; on wake it
  checks once for a live `opencode` process (name match only) before querying; no notifications → no checks, no
  queries. Minimum 2 s between queries. DB opened `mode=ro` + `PRAGMA query_only = ON` only per query, then closed.
- **D10 Poller cursor.** First-ever start sets the cursor to `max(time_updated)` over `session`/`message`/`part` (no
  history backfill); cursor persisted per batch through the single writer; compared with `>=` plus deterministic IDs
  so same-millisecond rows are never skipped.
- **D11 Fixtures.** `scripts/codex_fixtures.py` (real `codex exec`, temp `CODEX_HOME` + temp repo) and
  `scripts/opencode_fixtures.py` (real `opencode run`, 1.19.x and the latest major), each with a CI-safe `--check`
  mode like `scripts/claude_fixtures.py`. Codex Desktop rollouts captured by hand on a throwaway repo with synthetic
  prompts and run through the same scrubber. Captures bill to the user's own Codex and OpenCode logins on the
  cheapest/fastest model of each.

## Decisions — Round 2

Taken as recommended: the user went straight to `/to-spec` after round 2 without objecting. R2-Q7 and R2-Q8 are
OpenCode-only and get re-checked in the 1d-ii grill.

- **D12 Held `PROMPT_SUBMIT`.** A `task_started` is held until the turn's first non-injected user `message`
  (metrics filled), or flushed with `null` metrics at the first record of the turn that cannot be a prompt
  (`reasoning`, a tool call, an assistant `message`/`agent_message`) or at any turn end or new `task_started`.
  EOF never flushes. The saved offset never moves past a held `task_started` line, so a restart re-reads it.
- **D13 `TOOL_FAIL` from a narrow output parser.** Only shapes pinned by fixtures set `exit_code`: `exec_command`
  text whose last line is `Process exited with code N` / `Exit code: N`, and `exec` JSON `metadata.exit_code`.
  Non-zero → `TOOL_FAIL`; every other shape → `TOOL_POST` with `exit_code: null`. Output text is scanned in memory
  and dropped; only the integer is kept. `apply_patch` failures stay `TOOL_POST` in v1.
- **D14 Codex turn ends.** Any `task_complete`/`turn_aborted` with a non-null `error` → `STOP_FAILURE` only;
  `task_complete` without one → `TURN_END{completed}`; `turn_aborted` without one (any reason) →
  `TURN_END{aborted}`. This is the confirmed Codex error record (codex-rs @18cf9ef), recorded in `protocol.md`.
- **D15 Harness by `originator`.** `Codex Desktop` / `codex_desktop` / `codex_work_desktop` → `codex-desktop`;
  everything else (`codex_cli_rs`, `codex-tui`, `codex-cli`, `codex_exec`, `codex_vscode`, SDKs, unknown) →
  `codex-cli`; an unknown value is logged once per session as `unknown_originator`. `session_meta.source` is not
  used (Desktop writes `vscode`).
- **D16 Record-derived Codex event IDs.** `session_id` = thread id. `event_id` from `(thread_id, turn_id, kind)` for
  turn events, `(thread_id, call_id, phase)` for tools, `(thread_id)` for `SESSION_START`; `(file identity, offset)`
  only when a record lacks those ids. A `thread/revert` file (`…_<rollout_id>.jsonl`) replaying history adds no rows.
- **D17 `network_class`.** Built-in local provider ids (`ollama`, `lmstudio`, `ollama-chat`; OpenCode's equivalents)
  → `local_model`; everything else → `cloud_api`. User-defined localhost providers are a documented v1 gap.
- **D18 OpenCode V1 + V2.** (1d-ii) One shared forwarder module and two entry points (V1 hooks object, V2 `ctx` API);
  `traction-daemon install opencode` picks by `opencode --version` and drops one file into
  `~/.config/opencode/plugins/`, leaving user `plugin`/`plugins` registrations alone and detecting a duplicate
  Traction one.
- **D19 OpenCode Session Pause.** (1d-ii) Command files for `/stop-track` / `/resume-track`; the plugin forwards the
  pause on `command.execute.before` and throws "Traction tracking paused for this session." if a spike shows that
  stops the model call visibly, else lets the body through. The poller also applies a pause for a user message that
  is exactly `/stop-track` / `/resume-track`.

## 1d-ii grill — facts found (2026-12-03)

Sources: OpenCode `v1.19.6` (anomalyco/opencode tag) and `dev` @a092283 (= `@opencode/cli`/`@opencode/plugin` 2.4.3),
plus a local spike on the installed `opencode 1.19.6` (throwaway project, temp `OPENCODE_DB`, no user config touched).

- **V1 loader** (`plugin/index.ts`, `plugin/shared.ts`): a module whose `default` is an object with `id`/`server` is
  read as a module plugin (`server(input, options)` → hooks); otherwise every export must be a hook function.
- **V2 loader** (`core/src/plugin/module.ts`): `default` must be `{ id, setup(ctx) }` (or `{ id, effect }`); discovery
  reads `plugin/` and `plugins/` (`*.ts`/`*.js`, dirs, symlinks) under each config root. A V1-only file fails with
  `LoadError` (logged; OpenCode keeps running).
- So one file `export default { id, server, setup }` is plausibly loadable by both (V1 takes `server`, V2's schema takes
  `setup`, excess keys ignored) — **unverified until fixtures run on both majors**.
- **V2 `ctx` API** (`@opencode/plugin` promise domain): `session.hook("prompt" | "context" | "retry" | "experimental.idle"
  | …)`, `tool.hook("execute.before" | "execute.after")` (after carries `status: completed | error`, `id` = call id),
  `permission.hook("evaluate")` (`effect`), `command.transform(e => e.add({ name, description, execute }))`,
  `event.subscribe()` (async iterable). Events include `session.created`, `session.deleted`, `session.execution.started
  | succeeded | failed | interrupted`, `session.tool.called | success | failed`, `session.error`, `session.idle`.
- **V2 commands are code**: `Command.execute` just runs the definition; a command reaches the model only if its
  `execute` calls `session.prompt` (built-ins `/init`, `/review` do). A plugin command can pause with no model call.
- **V1 command hook** (`session/prompt.ts` ~L1460): `command.execute.before` is triggered after template expansion and
  *before* `prompt()`; `Plugin.trigger` wraps hooks in `Effect.promise`, so a throw is a defect that aborts the command.
- **Spike (V1 1.19.6, `opencode run --command stop-track`, throwing `command.execute.before`)**: exit 1, DB has 1
  session and **0 messages** (no model call, no user message stored). The user sees `UnknownError: Unexpected server
  error. Check server logs for details. (ref err_…)`, not the thrown text; the text is only in the server log. V1
  `PluginInput.client` has `tui.showToast` for a visible message in the TUI.
- **V2 DB**: same path rule (`OPENCODE_DB` ?? `opencode.db` for latest/dev/beta/next/prod channels, else
  `opencode-<channel>.db`, resolved against the data dir; `:memory:` allowed) but **different tables**: `session_v2`,
  `session_message` (`id`, `session_id`, `type`, `seq`, `time_created`, `time_updated`, `data`), `session_part`
  (PK `(message_id, ordinal)`, `type`, `call_id`, `time_*`, `data`). V2 tool state: `streaming | running | completed |
  error`. V2 ships a V1→V2 migration (`database/v1-migration.bun.ts`).
- V1 `permission.ask` still has no call site in 1.19.6 (unchanged from Round 1).

## Decisions — 1d-ii grill (2026-12-03)

Approved as recommended, with two guardrails (D25, D26).

- **D20 One dual-major plugin file (revises D18).** `traction.js` = `export default { id: "traction", server: <V1
  hooks>, setup: <V2 ctx> }`; no version detection. Fixture runs on 1.19.6 and 2.4.3 must prove both majors load it;
  if either rejects it, fall back to D18 (two files picked by `opencode --version`).
- **D21 Installer.** `traction-daemon install opencode [--config-dir <dir>]` writes
  `<$XDG_CONFIG_HOME or ~/.config>/opencode/plugins/traction.js` (same rule on all 3 OSes), idempotently overwrites
  its own file, never edits `plugin`/`plugins` keys. It warns but still installs when `opencode` is missing, its
  major is not 1 or 2, or another Traction registration is found.
- **D22 V2 hook map.** `session.hook("prompt")` → `PROMPT_SUBMIT`; `tool.hook("execute.before"/"execute.after")` →
  `TOOL_PRE` / `TOOL_POST` (`TOOL_FAIL` when `status: error`); `permission.hook("evaluate")` with `effect: ask` →
  `PERMISSION_REQUEST`; events `session.created` → `SESSION_START`, `session.execution.succeeded` →
  `TURN_END{completed}`, `.interrupted` → `TURN_END{aborted}`, `.failed` → `STOP_FAILURE`, `session.deleted` →
  `SESSION_END`. A child session (`parentID`) sets `parent_orchestrator_id`.
- **D23 V1 hook map.** `chat.message` → `PROMPT_SUBMIT`; `tool.execute.before/after` → `TOOL_PRE`/`TOOL_POST`;
  `TOOL_FAIL` from the `event` hook's tool-part `error` state; `session.idle` → `TURN_END{completed}`; `session.error`
  → `STOP_FAILURE` (abort error → `TURN_END{aborted}`); `session.created`/`session.deleted` → start/end. Not hooked:
  `permission.ask` (no call site in 1.19.6), `experimental.chat.messages.transform`, `experimental.text.complete`
  (raw history, no signal) — recorded as a deviation in `docs/steps.md`.
- **D24 Plugin-side allowlist (tightens D7).** The plugin POSTs only hook name, ids, tool name, status, exit code,
  cwd, model/provider ids, and prompt text on prompt hooks only. Never tool input or output. The daemon still
  allowlist-parses.
- **D25 Session Pause (replaces D19).** V1: installer writes `stop-track.md`/`resume-track.md` command files;
  `command.execute.before` awaits the pause POST within the 15 ms budget, then calls
  `client.tui.showToast("Traction tracking paused for this session.")` (or "Traction is busy or not running and did
  not change tracking" on failure) **inside `try/catch`**, so a headless run (`opencode run`, no TUI) still throws and
  blocks the model call; it always throws. The command-file body is a harmless line ("Traction isn't running;
  tracking was not paused") for when the plugin is not loaded. V2: `ctx.command.transform` registers both commands;
  `execute` only forwards the pause (no throw, no model call, no file). D19's poller pause rule is dropped.
- **D26 Poller reads both table sets.** Each query checks `sqlite_master` and reads V1 (`session`/`message`/`part`)
  and/or V2 (`session_v2`/`session_message`/`session_part`). **Each table set has its own cursor, initialised at its
  own `max(time_updated)` the first time that set is seen**, so a live V1→V2 migration never backfills migrated
  history. V2 `event_id` from `(message_id, ordinal, status)`; V2 `streaming` state ignored.
- **D27 DB path.** `$OPENCODE_DB` (resolved against the data dir; `:memory:` → poller off), else
  `<$XDG_DATA_HOME or ~/.local/share>/opencode/opencode.db` on all 3 OSes. Channel DBs are a documented v1 gap.
- **D28 Liveness.** Process named `opencode` / `opencode.exe`; the V2 background server's name is confirmed at fixture
  capture and added if different.
- **D29 Fixtures.** `scripts/opencode_fixtures.py` installs `opencode-ai@1.19.6` and `@opencode/cli@2.4.3` into temp
  prefixes, runs real `opencode run` with temp HOME/XDG + temp `OPENCODE_DB`, copies only the user's `auth.json` in
  (deleted after), records plugin POST bodies via a capture server and DB rows for the poller. Scenarios: multi-tool,
  tool failure, interrupted, API error, two turns, `/stop-track`. Cheapest model pinned; CI-safe `--check`.
- **D30 Gate test.** One integration test replays Claude, Codex and OpenCode fixtures through one daemon (plugin +
  poller live together) asserting unique `event_id`s, zero raw prompt text in SQLite, and correct live-coverage dedupe
  — closes "zero duplicates across all 3 fixture sets".

## 1d-ii fixture capture findings (ticket 03, 2026-12-03)

Real `opencode run` on `opencode-ai@1.19.6` (V1) and `@opencode/cli@2.4.3` (V2), model `opencode/hy4-flash-free`
(free tier on both; about 16 model calls in the final capture plus about 10 in probing), temp HOME/XDG/`OPENCODE_DB`,
plugin installed by `traction-daemon install opencode`, posts recorded by a loopback capture server. Fixtures:
`crates/traction-daemon/tests/data/opencode/{v1,v2}/<scenario>/{posts.jsonl,db.json,manifest.json}`.

- **D20 settled: yes.** The single dual-export `traction.ts` loaded on both 1.19.6 (`server`) and 2.4.3 (`setup`);
  every scenario on both majors produced posts. No D18 fallback needed. (V2 loads a `.ts` file from `plugins/`
  directly; no build step.)
- **V2 `/stop-track` collision: the markdown file wins.** `v2/command-collision` (V1-style `command/stop-track.md`
  installed next to the plugin): the command ran the markdown body as a user prompt (a `prompt` post carrying "Traction
  isn't running; tracking was not paused.", 2 user messages stored), and no `pause` post was sent. Fallback
  implemented: the installer writes the command files only when `opencode --version` is major 1 or unreadable, and
  removes Traction-marked ones on any other major (`install_opencode` tests). With the plugin command alone
  (`v2/stop-resume-track`): exactly one `pause` then one `resume` post, no model call, no stored user message.
- **No headless slash command on V2.** `opencode run "/stop-track"` sends the literal text to the model, and `run` has
  no `--command` flag. The fixtures drive the command through the real server API instead:
  `opencode api --standalone POST /api/session/<id>/command -d '{"name":"stop-track","text":""}'` (`text` is
  required). V1 uses `opencode run --command stop-track --session <id>`.
- **Both majors: `/stop-track` stored no user message and made no model call.** Asserted by `--check` on
  `*/stop-resume-track` (user messages stay 1, assistant messages equal the count after the first turn, exactly one
  `prompt` post). V1 exits 1 (`UnknownError: Unexpected server error`, the thrown text only reaches the server log);
  V2 exits 0.
- **D28 process names** (`ps -o comm`, basename, tree of the `opencode run` child): V1 `opencode` only (plus its tool
  children `zsh`, `sleep`, `git`). V2 `opencode` (launcher) and `opencode.exe` (the real binary, the name on macOS
  too), plus `opencode-pty` while a shell tool runs. `run` left no background process behind, but `opencode models` on
  V2 starts a detached `opencode.exe serve --service` (ppid 1) that outlives the command. So the liveness match must
  accept both `opencode` and `opencode.exe` (as D28 already says); `opencode-pty` needs no entry (it only lives while a
  shell tool runs, beside `opencode.exe`).
- **Plugin fixes made (both found by the captures):**
  1. V2 command `execute` returned `undefined`; 2.4.3 chains `.then` on it and answered HTTP 500 (`CommandExecutionError`)
     although the `pause` post had been sent. `execute` is now `async`.
  2. V2 2.4.3 emits no `session.created` event to plugins, so no `session_start` was ever posted. The first `prompt`
     hook of a session the process has not seen now posts a synthetic `session_start` before the `prompt` (a second
     process continuing the session posts another one; the daemon keys SESSION_START by session id).
- **Shapes that differ from the spec or the plugin's extraction (not changed):**
  - V2 `session.hook("prompt")` carries no model: `model_id`/`provider_id` are absent on V2 prompt posts (the model is
    only in `session.step.started` events and in the DB assistant row). V1 prompt posts carry both.
  - V1 `opencode run` wraps the message in JSON quotes: the V1 `prompt` post and the stored text part are
    `"\"<message>\""`.
  - V1 `tool.execute.after` metadata has `exit` (plugin reads it): `bash` gives `exit_code`; `write`/`read` have none.
    A non-zero bash exit is a `tool_post` with `exit_code: 1` on both majors; `tool_fail` appears only for a tool that
    errors (a `read` of a missing file) and, on V2, for an interrupted tool.
  - V1 `session.error` is followed by `session.idle`: an `api-error` turn posts `stop_failure` then `turn_end`. V2 posts
    `stop_failure` only (`session.execution.failed`).
  - V1 interrupted by SIGINT posts nothing after `tool_pre` (the process dies first; exit signal 2). V2 posts
    `tool_fail` then `turn_abort` (exit 130).
  - V2 tool names differ from V1: `shell` (V1 `bash`); V2 also runs the model's calls through an `execute` code tool
    that wraps inner tool calls (inner ones post their own `tool_pre`/`tool_post` with their own call ids).
  - V1 DB (1.19.6) also contains the V2 tables, and an empty `session_message`; only the V1 set holds rows. The V2 DB
    has no V1 tables. The poller must decide per set by `sqlite_master` AND rows/cursors, not by one table name.
  - V1 `message`/`part` carry the role/type in the JSON `data` (`data.role`, `data.type`; tool parts `callID`,
    `state.status`); V2 `session_message.type` is `user | assistant | idle | system`, and one V2 turn stores one
    `assistant` row per model step plus an `idle` row (`data.outcome`); `session_part` has `call_id`, tool state
    `status: completed | error`.
