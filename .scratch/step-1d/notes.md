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
