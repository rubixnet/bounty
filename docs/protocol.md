# Traction Wire Protocol & Cryptographic Spec (v1)

## 1. Local Ingestion Bus (Daemon)

- **Unix (macOS/Linux):** `$XDG_RUNTIME_DIR/traction.sock` (fallback `~/.traction/daemon.sock`, mode `0600`)
- **HTTP Loopback (All OS):** `http://127.0.0.1:41937/v1/event`
- **Community Adapters:** [Open Traction Ingestion Spec v1](open-ingestion.md) defines normalized HTTP submissions, `traction ingest`, and a working example.
- **Auth:** `Authorization: Bearer <token>` read from `~/.traction/daemon.token` (auto-generated 32-byte random hex, mode `0600`).
- **Request Hardening:** Reject any request whose `Host` header is not `127.0.0.1:41937` or `localhost:41937`, and any request carrying an `Origin` header other than the daemon's own Review UI origin (blocks DNS rebinding and browser CSRF). The `Host` check applies to loopback HTTP only: Unix-socket requests skip it (no TCP origin; the socket is `0600`) but still pass the `Origin` and token checks (see `docs/adr/0003-uds-skips-host-check.md`).
- **Source Policy:** after validation the bus refuses, with `400`, any `FILE_MUTATION` (`external_file_mutation`; only the daemon's own watcher produces them), `attribution_source: file_watcher` (`internal_attribution_source`) and the reserved `browser_extension`, `editor_extension` and `manual_pick` (`reserved_attribution_source`).
- **Claude Code hooks:** `POST /v1/hooks/claude-code` accepts Claude Code's native HTTP hook payloads, with the same `Host`, `Origin`, bearer-token and Unix-socket rules and error codes as `/v1/event` (`403 forbidden_host` / `forbidden_origin`, `401`, `404`, `405`). Its body cap is **8 MiB** (hook payloads embed whole tool outputs); above it the answer is `413 body_too_large`, which Claude Code treats as a non-blocking hook error. The body is parsed into an allowlist (`session_id`, `hook_event_name`, `cwd`, `prompt`, `tool_name`, `model`, `new_cwd`, `directory`); every other field (tool input and output, assistant messages, error text) is skipped and never kept, the prompt is reduced in memory to `prompt_char_len` (Unicode scalar values) and `has_stacktrace`, and the buffer is dropped before anything is queued. Each hook becomes at most one Traction Event (`harness_id: claude-code`, `attribution_source: harness_hook`, `network_class: cloud_api`, a fresh UUIDv7 `event_id`, `timestamp_ms` = the daemon's receive time, `repo_symbol_hits` / `exit_code` / `diff_lines_delta` always `null`):

  | Hook | Traction Event | Kept metadata |
  |---|---|---|
  | `SessionStart` | `SESSION_START` | `cwd`, `model_id` (`model`, when it is a safe identifier of at most 64 bytes) |
  | `UserPromptSubmit` | `PROMPT_SUBMIT` | `prompt_char_len`, `has_stacktrace` |
  | `PermissionRequest` | `PERMISSION_REQUEST` | `tool_name` |
  | `PreToolUse` / `PostToolUse` / `PostToolUseFailure` | `TOOL_PRE` / `TOOL_POST` / `TOOL_FAIL` | `tool_name` |
  | `SubagentStart` / `SubagentStop` | `SUBAGENT_START` / `SUBAGENT_STOP` | — |
  | `CwdChanged` | `CWD_CHANGE` | `cwd` = `new_cwd` (later events route to its Project) |
  | `DirectoryAdded` | Registers `directory` as a Project when Device Pause allows live tracking | — |
  | `Stop` | `TURN_END` (`end_reason: completed`) | — |
  | `StopFailure` | `STOP_FAILURE` | — |
  | `SessionEnd` | `SESSION_END` | — |
  | anything else (never `WorktreeCreate`) | none | — |

  `tool_name` is cut to 64 bytes and dropped (the event kept) unless it is a safe identifier. Ordinary hooks that pass the request checks receive `200 {}`, sent once the event is queued to the Project Router and never after a SQLite commit: a body that is not JSON, lacks `session_id` or `hook_event_name`, or fails Traction Event validation, and a hook outside the table, all get `200 {}` with nothing stored. A full Router queue also answers `200 {}`; the event is dropped and counted in the daemon log. A hook is never told to block, except by the Session Pause commands below.

  **Session Pause (`/stop-track`, `/resume-track`).** A `UserPromptSubmit` whose `prompt`, trimmed of surrounding whitespace, equals exactly `/stop-track` or `/resume-track`, or equals exactly the body text of the matching Traction command file (`Traction: pause tracking for this session.` / `Traction: resume tracking for this session.`, defined once in `crates/traction-daemon/src/claude_code/pause.rs` and written by the installer), is a pause command. No other hook and no other prompt can pause: `what does /stop-track do?` is a normal prompt. A pause command gets `200 {"decision":"block","reason":"Traction tracking paused for this session."}` (or `"…resumed…"`), and no Traction Event is stored for it. The daemon publishes the pause to capture immediately and waits up to 750 ms for SQLite to commit. A repeated command still waits for any pending write. If the daemon cannot confirm the commit, it blocks the prompt with `Traction could not confirm the tracking change. Try again.` A command already accepted by the Router may finish after that answer. Pause is per `(harness_id, session_id)`, stored as spans in `session_pause (harness_id, session_id, from_ms, to_ms)` (`to_ms` null while open, at most one open span per session) through the single writer, and loaded by the Router at startup, so it survives a restart. An event whose timestamp falls in a span of its session is not stored, but still feeds the Attribution Windows; a `FILE_MUTATION` claimed by a paused session is dropped. A mutation outside every window is Manual Work as usual.

  Verified with Claude Code 2.1.332 and the command files installed (Step 1c ticket 01, `crates/traction-daemon/tests/data/claude-code/README.md`): `UserPromptSubmit` receives the **literal** `/stop-track` / `/resume-track`, not the expanded command body (the body match is a fallback for other versions), and the block answer stops the model call: `num_turns: 0`, `duration_api_ms: 0`, no `user` transcript record, only a `system` record with `promptSubmitEnding.ending.kind: "blocked_by_hook"`.
- **OpenCode plugin route:** `POST /v1/hooks/opencode` accepts the small posts of the Traction OpenCode plugin (one file for OpenCode 1.x and 2.x), with the same `Host`, `Origin`, bearer-token and Unix-socket rules, error codes and **8 MiB** body cap as the Claude Code hook route. The body is parsed into an allowlist (`major`, `kind`, `session_id`, `parent_session_id`, `message_id`, `call_id`, `tool`, `exit_code`, `cwd`, `model_id`, `provider_id`, `prompt`, `pid`, `ts`); unknown fields are skipped and never kept, the prompt is reduced in memory to `prompt_char_len`, `has_stacktrace` and `repo_symbol_hits`, and the buffer is dropped before anything is queued. A V1 `opencode run` prompt arrives wrapped in JSON quotes (`"\"text\""`, captured fixtures): for `major: 1`, a prompt that parses as one JSON string is measured as the decoded string. Each post becomes at most one Traction Event (`harness_id: opencode`, `attribution_source: harness_plugin`, `timestamp_ms` = the daemon's receive time, `parent_orchestrator_id` = `parent_session_id` when supplied, `network_class: local_model` when `provider_id` is `ollama`, `lmstudio` or `ollama-chat`, else `cloud_api`, also when absent):

  | `kind` | Traction Event | Kept metadata |
  |---|---|---|
  | `session_start` | `SESSION_START` | `cwd` (a repeat for a session already started is dropped by the Router) |
  | `prompt` | `PROMPT_SUBMIT` | `prompt_char_len`, `has_stacktrace`, `repo_symbol_hits`, `model_id` (when a safe identifier of at most 64 bytes; V2 prompt posts carry none) |
  | `permission` | `PERMISSION_REQUEST` | `tool_name` when present |
  | `tool_pre` / `tool_post` / `tool_fail` | `TOOL_PRE` / `TOOL_POST` / `TOOL_FAIL` | `tool_name` (safe identifier, cut to 64 bytes), `exit_code` (integer; a failing shell command is a `tool_post` with `exit_code: 1`) |
  | `turn_end` / `turn_abort` | `TURN_END` (`end_reason: completed` / `aborted`) | — |
  | `stop_failure` | `STOP_FAILURE` | — |
  | `session_end` | `SESSION_END` | — |
  | `pause` / `resume` | none: Session Pause for `(opencode, session_id)` | — |
  | anything else | none | — |

  `event_id`s are deterministic where the fact has an id, so a replayed post (and the DB poller, which derives the same id) is absorbed by `INSERT OR IGNORE`: tools from `(opencode, session_id, call_id, phase)` where `phase` is `TOOL_PRE` / `TOOL_POST` / `TOOL_FAIL`, prompts from `(opencode, session_id, message_id, "prompt")` when a `message_id` is present; every other event gets a fresh UUIDv7. Every answer is `200 {}` once the event is queued (an unusable body, an unknown `kind` and a full Router queue included), except `pause` / `resume`: `200 {"paused":true}` or `200 {"resumed":true}` after SQLite commits the command. The route waits up to 750 ms for the Router. A missing acknowledgement returns `503 {"error":"busy"}`. A failed commit returns `503 {"error":"pause_storage_failed"}`. Pause and resume apply to the session exactly as the Claude Code commands do; a post of a paused session is not stored.
- **Device Pause routes** (Step 1e): `POST /v1/pause`, `POST /v1/resume` and `GET /v1/pause`, with the same `Host`, `Origin`, bearer-token and Unix-socket rules, the same order of checks and the same 16 KiB body cap as `/v1/event`. They act on the whole device, not one session, and are the only way besides the tray and CLI to set it.
  - `POST /v1/pause` takes `{"for": "30m" | "2h" | null}`; `null` pauses until Resume. `for` is required and the set is closed: a missing `for`, an unknown field or a body that is not that object is `400 malformed_pause`; any other duration is `400 invalid_duration`. Nothing is paused on a `400`. The daemon stamps the pause with its own wall clock; no request carries a time. Reply `200 {"paused":true,"from_ms":<i64>,"until_ms":<i64|null>}`, sent after the span is committed through the single writer. Pausing while paused replaces the planned end (one open span).
  - `POST /v1/resume` replies `200 {"paused":false}` and is idempotent (a no-op when not paused). `GET /v1/pause` changes nothing and replies with either shape above: state and times only. A `405` on `/v1/pause` carries `Allow: GET, POST`.
  - The bus checks `Host` (HTTP only), `Origin`, authorization, path, method and body size before changing state. A full or unavailable Router or a 30 s timeout returns `503 busy`. A failed commit returns `503 pause_storage_failed`. A Pause already published in memory stays active while the writer retries.
  - **What a Device Pause drops.** The active pause suppresses live Harness events, automatic Project registration, file mutations, Presence Minutes, Git Commit Observations, Frame grabs and new automatic sync requests, even if the wall clock moves backward. Before confirming Pause, the daemon reaps any capture child and discards overlapping staged pixels. It also waits for any automatic sync POST already in flight. The commit observer refreshes its baseline after Resume. Stored spans govern historical events and minutes overlapping a pause. Tailers and the OpenCode DB poller still advance their checkpoints through the span. The finalizer continues sealing windows.
  - **On entry** the daemon closes every open Attribution Window (the path a `STOP_FAILURE` runs) and aborts every open Agent Compute timer by storing one synthetic `STOP_FAILURE` per open turn (see "Device Pause and open turns" in section 2c). After Resume a mutation is Manual Work until a Harness sends a new event.
  - **Storage.** `device_pause (from_ms INTEGER PRIMARY KEY, until_ms INTEGER, resumed_ms INTEGER)` (`STRICT`; `until_ms` the planned end, `NULL` = until Resume; `resumed_ms` an early Resume, `NULL` while open; at most one open row, by a partial unique index), written through the single writer and loaded by the Router at startup, listed beside `session_pause` and the other local tables. A span ends at the earlier of `until_ms` and `resumed_ms`, so an expired `2h` pause is simply closed after a restart, with no timer. The table holds integers only.
  - **CLI.** `traction-daemon pause [30m|2h]`, `traction-daemon resume` and `traction-daemon pause-status` (each with `--data-dir`, `--port`, `--socket-path`) read `<data dir>/daemon.token`, try the Unix socket first and fall back to loopback HTTP, with 5 s connect, read and write bounds. One stdout line (`Tracking`, `Paused until YYYY-MM-DD HH:MM UTC`, `Paused until Resume`). Exit `0` done, `1` a refusal, a bad duration or flag, or a missing or wrong token, `3` no daemon answers. `traction pause` in other docs means this binary until Step 6 packaging adds the short name.
- **Client Failure Policy:** All harness adapters MUST enforce a short timeout (15 ms for in-process plugins; `"timeout": 1` — seconds — for Claude Code HTTP hooks with `"onFailure": "continue"`) and never block the user's coding tool if the daemon is offline.

## 2. Normalized `TractionEvent` Payload

Raw prompt text, file contents, secrets, and raw tool stdout/stderr are **FORBIDDEN** in this payload.

```json
{
  "schema_version": 1,
  "event_id": "019a7c2e-8b4d-7000-8000-000000000001",
  "timestamp_ms": 1795432800000,
  "harness_id": "claude-code | opencode | codex-cli | codex-desktop | community | null (manual FILE_MUTATION only)",
  "session_id": "string | null (manual FILE_MUTATION only)",
  "parent_orchestrator_id": null,
  "event_type": "SESSION_START | PROMPT_SUBMIT | PERMISSION_REQUEST | TOOL_PRE | TOOL_POST | TOOL_FAIL | SUBAGENT_START | SUBAGENT_STOP | CWD_CHANGE | TURN_END | STOP_FAILURE | SESSION_END | FILE_MUTATION",
  "end_reason": "completed | aborted | null (TURN_END only)",
  "cwd": "/abs/path/to/working/dir | null",
  "project_id": "git:<64 hex> | dir:<64 hex> | null (see 2a)",
  "model_id": "optional-model-string",
  "network_class": "cloud_api | local_model | manual",
  "attribution_source": "harness_hook | harness_plugin | harness_log | harness_db_poll | file_watcher | browser_extension | editor_extension | manual_pick | community_adapter",
  "metrics_only": {
    "prompt_char_len": 142,
    "repo_symbol_hits": 3,
    "has_stacktrace": true,
    "tool_name": "Bash",
    "exit_code": 1,
    "diff_lines_delta": 24,
    "mutation_kind": "created | modified | removed | renamed | null (FILE_MUTATION only)"
  }
}
```

Field rules (still `schema_version: 1`; every rejection is a value-free reason code):

- Unknown fields are rejected at every level. Optional fields may be omitted or sent as `null`; canonical JSON always writes them as explicit `null`.
- `cwd` is optional (a browser tab has none). When present it is absolute, at most 4096 bytes, with no control characters (`invalid_cwd`).
- `project_id` is optional on the wire. When present it must be `git:<64 lowercase hex>` or `dir:<64 lowercase hex>` (`invalid_project_id`). The daemon's Project Router is authoritative and replaces any Adapter-supplied value with its own, so Adapters should omit it.
- `attribution_source` is required and closed (unknown spellings are `malformed_event`):
  - `harness_hook` (Claude Code HTTP hooks), `harness_plugin` (OpenCode plugin), `harness_log` (Codex rollout tailing), `harness_db_poll` (OpenCode read-only SQLite fallback), `file_watcher` (the daemon's own watcher; daemon-internal only).
  - `community_adapter` pairs with `harness_id: community` and a namespaced session ID. See the [community identity rules](open-ingestion.md#community-identity).
  - Reserved, accepted by `traction-core` but refused by the Local Ingestion Bus: `browser_extension`, `editor_extension` and `manual_pick`.
- `harness_id` and `session_id`: every event type except `FILE_MUTATION` requires both (`missing_harness`, `missing_session`). A `FILE_MUTATION` carries both (attributed to a Harness session) or neither (manual work); one without the other is rejected with the missing one's code. A manual `FILE_MUTATION` must have `network_class: manual` (`manual_mutation_not_manual`).
- `attribution_source: file_watcher` is valid only on `FILE_MUTATION` (`unexpected_file_watcher`), and a `FILE_MUTATION` must have `attribution_source: file_watcher` (`invalid_attribution_source`).
- `metrics_only.mutation_kind` is required on a `FILE_MUTATION` (`missing_mutation_kind`) and forbidden on every other event type (`unexpected_mutation_kind`).
- A `FILE_MUTATION` never carries the mutated file's path or name; its `cwd` is the Project Root.

### `FILE_MUTATION` attribution windows

The daemon's file watcher emits every `FILE_MUTATION` itself (never over HTTP; the bus refuses external ones). An observed mutation is attributed to a Harness session only inside that session's window, otherwise it is manual work (no Harness, no session, `network_class: manual`). Attribution is live-only: mutations while the daemon was down are never backfilled.

- `LOG_TAIL_HOLD` = **5 s**: each observed mutation is held this long (a delivery-lag buffer, not an attribution window) so late log-tailed events can still claim it.
- `LOG_TAIL_TRAILING_WINDOW` = **30 s**: the single "short fallback window" for sessions that never report turn boundaries; covers a mutation within 30 s after that session's latest event.
- `WINDOW_CLOSE_GRACE` = **1 s**: file-system notification latency grace. A mutation is stamped when its notification reaches the watcher, which can trail the edit, so a closed hook window or log-tailed turn window still claims a mutation stamped up to 1 s after its closing event (`TOOL_POST` / `TOOL_FAIL` / next `TOOL_PRE` / turn end). Later than that it is manual work.
- `STALE_TURN_TIMEOUT` = **10 min**: an open hook window or log-tailed turn window covers a mutation stamped at `t` only if its session's latest event timestamp (when the mutation is decided) is at or after `t − 10 min`. Any event of any type or source counts as activity, and a later event revives the still-open window. A crashed, `kill -9`ed or unterminated turn or tool call therefore stops claiming the user's hand edits instead of holding until a daemon restart. The rule is checked lazily when a held mutation is decided (no timer). Closed windows are unaffected (closing event + `WINDOW_CLOSE_GRACE`).
- Hook windows (`harness_hook` / `harness_plugin`) run from a `TOOL_PRE` sent while the session's turn is open (a `PROMPT_SUBMIT` with no later `TURN_END`, `STOP_FAILURE` or `SESSION_END`) to the matching `TOOL_POST` / `TOOL_FAIL`, a `PERMISSION_REQUEST` (edits while a prompt waits or after a refusal are the user's). No hook reports an approval, so when the approved tool's `TOOL_POST` / `TOOL_FAIL` arrives it adds a closed hook window from `LOG_TAIL_HOLD` before it (never before the request) to the result: the approved tool's own writes, still in their hold, go to the Harness, and only a hand edit in that last hold-length before the result can be credited to it, the session's next `TOOL_PRE`, or the turn's end.
- Log-tailed sessions (`harness_log` / `harness_db_poll`) that have ever reported a turn boundary (`PROMPT_SUBMIT` or `TURN_END`) get turn windows: from a `PROMPT_SUBMIT` to its `TURN_END` / `STOP_FAILURE` / `SESSION_END` (or still open). Those that never have get the trailing fallback window (`LOG_TAIL_TRAILING_WINDOW`) instead.
- Windows compare event `timestamp_ms` with the mutation's timestamp (its first observation), never arrival time, so a record delivered late but within `LOG_TAIL_HOLD` still claims the edit. They are scoped to the session's current Project (a session that moves to another Project ends its open windows on the old one), held only in daemon memory and never persisted: a restart starts with none open.
- A session's `network_class` is the latest one its events carried, except that `local_model` is never downgraded to `cloud_api` within the session (OpenCode's provider id rides only on the prompt post, so later tool events would otherwise flip it back); a later `local_model` still upgrades.
- Precedence: hook window, then log-tailed turn window, then trailing fallback window; among windows of one kind the most recently opened wins. The winner's `harness_id`, `session_id` and `network_class` are copied onto the mutation (`attribution_source` stays `file_watcher`).
- All four constants are public in `traction-daemon` (`LOG_TAIL_HOLD`, `LOG_TAIL_TRAILING_WINDOW`, `WINDOW_CLOSE_GRACE`, `STALE_TURN_TIMEOUT`); the daemon config allows test-only overrides of all but `WINDOW_CLOSE_GRACE`.

### Live coverage (formerly "Hook coverage")

A session can reach the daemon two ways: a **live** source that reports as it happens (Claude Code HTTP hooks, `harness_hook`; the OpenCode plugin, `harness_plugin`) and a **tailed** source that reads the Harness's own records after the fact (the Claude Code transcript and Codex rollouts, `harness_log`; the OpenCode DB poller, `harness_db_poll`). Together they must give exactly one set of events, and the tailed source must fill in what the live one missed. (This section was "Hook coverage"; the table `session_hook_run`, `HOOK_COVERAGE_SKEW` and the rule below keep their names. The Claude Code transcript and the OpenCode DB poller are both deduplicated against their live source by the one rule below; Codex has no live source.)

- The daemon stores a `daemon_run` row per start (`run_id`, `started_ms`, `last_alive_ms`); the single writer bumps `last_alive_ms` in every commit. Per session and run it stores `session_hook_run` (`harness_id`, `session_id`, `run_id`, `first_hook_ms`): the `timestamp_ms` of the session's first accepted live (`harness_hook` or `harness_plugin`) event in that run (live timestamps are the daemon's receive times).
- A tailed (`harness_log` or `harness_db_poll`) record is **dropped** when its `timestamp_ms` falls in `[first_hook_ms, last_alive_ms]` of any run for its session (the current run is open-ended). It is **emitted** otherwise: sessions whose hooks never authenticated, records before a run's first hook, and records from spans when the daemon was down. A tailed `SESSION_START` is also dropped when one is already stored for the session. Dropped records still advance the transcript's saved byte offset.
- `HOOK_COVERAGE_SKEW` = **1 s** (public in `traction-daemon`) widens only the start of a span, because transcript timestamps are Claude Code's write times, not the daemon's clock. A record up to 1 s before a run's first hook is treated as covered; one further out is stored. The end (`last_alive_ms`) is never widened: any record stamped after a run's last commit was written while the daemon was down and is stored.
- **Live-coverage assumption:** once a session's hooks authenticate in a run, they are assumed to keep delivering for the rest of that run. A hook dropped mid-run (full Router queue, a later `401`) is lost, not filled in from the transcript. This trades a possible gap for zero duplicates.
- Hooks may report a `transcript_path`. It is only a hint to the tailer: it is used only when it canonicalizes to a `.jsonl` file exactly one folder below `<claude config dir>/projects/` (no `..` or symlink escape, no subagent transcripts). Any other value is ignored and never opened.
- **Transcript mapping** (`harness_log`, Claude Code 2.1.332 fixtures): a `user` record with prompt text → `PROMPT_SUBMIT` (never one marked `isMeta`, `isCompactSummary`, `isVisibleInTranscriptOnly` or `isVirtual`, nor a task notification by `origin.kind` or `<task-notification>` prefix, which the `UserPromptSubmit` hook ignores too; without an `origin`, text starting `This session is being continued`, `<local-command-stdout>`, `<local-command-stderr>`, `<bash-stdout>`, `<bash-stderr>` or `Caveat:` is not a prompt); a record that is exactly the `<command-name>` wrapper of `/stop-track` or `/resume-track` (no arguments) applies that Session Pause command at the record's `timestamp_ms` and stores no event; an `assistant` `tool_use` block → `TOOL_PRE`; a `user` `tool_result` block → `TOOL_POST` (`TOOL_FAIL` when `is_error`; nothing when the record has `toolDenialKind`); an `assistant` record with `isApiErrorMessage: true` → `STOP_FAILURE`; the first event of a session is preceded by a synthesized `SESSION_START`. Nothing maps to `TURN_END` (the per-turn `system`/`stop_hook_summary` record exists only when a `Stop` hook is configured), so a tailed turn ends at the next prompt or by `STALE_TURN_TIMEOUT`. Every other record and every sidechain record maps to nothing. `event_id` is derived from the record, so a reread line gets the same ID.
- A tailed record inside a Session Pause span of its session is never stored (spans compare the record's own `timestamp_ms`), like a live event.

### Codex rollout mapping (Codex CLI and Codex Desktop)

Codex offers no hook Traction can use in v1 (no `notify` wrapper: it carries raw prompt text and may be owned by another tool), so the daemon tails the append-only rollout files Codex writes. Nothing is installed in Codex. Mapping pinned by real `codex exec` 0.169.0 fixtures (`crates/traction-daemon/tests/data/codex/`, `scripts/codex_fixtures.py`).

- **Files.** The primary root is `$CODEX_HOME/sessions`, the configured primary, or `~/.codex/sessions`. Extra Codex homes are opt-in through the profile's `codex-homes.json` or the platform path-list override `TRACTION_CODEX_EXTRA_HOMES`. Only `sessions/YYYY/MM/DD/rollout-*.jsonl` is read. Use independent absolute roots. Equivalent and overlapping session roots are skipped, and symlinks, reparse points and linked rollout files are refused. No Codex SQLite, WAL, SHM, history, archived sessions or settings enter the adapter. [Profile configuration](releases.md#configure-additional-codex-homes)
- **Resume state.** The shared tail engine uses inode or Windows file identity, byte offsets, complete lines, a `MAX_LINE_BYTES` skip and OS notifications. Windows opens with `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`. The original primary keeps its `codex-cli` offset key and event identity. Each other root uses a distinct device-local source key and its own first-enrollment and offset rows. Existing files are pinned at EOF at enrollment. Additional sources also exclude records dated before enrollment when an old file arrives later. For additional sources, session and event IDs are scoped to the root, so reused native thread and turn IDs stay independent. The root key itself never enters a Traction Event. The same daemon, Router and SQLite writer handle all sources.
- **Vanished file.** Codex recompresses rollouts older than 7 days to `.jsonl.zst` and removes the `.jsonl`. A tailed `.jsonl` that disappears has its offset row dropped; `.zst` files are never read. A file shorter than its offset, or with a new identity, is reread from 0 and the record-derived IDs absorb the repeats.
- **Session.** The primary uses `session_meta.payload.id` (the thread ID) as `session_id`. Additional sources use a per-thread opaque ID. `harness_id` comes from `session_meta.originator`: `Codex Desktop`, `codex_desktop` and `codex_work_desktop` → `codex-desktop`; every other value (`codex_cli_rs`, `codex-tui`, `codex-cli`, `codex_exec`, `codex_vscode`, `T3 Code`, SDKs, unknown) → `codex-cli`, an unknown one logged by reason code `unknown_originator`. `session_meta.source` is not used for this (Desktop writes `vscode`). `network_class` is `local_model` for `model_provider` `ollama`, `lmstudio` or `ollama-chat`, else `cloud_api` (a user-defined localhost provider is a documented v1 gap). A file first read mid-file (first sight, or a restart) learns its session from its first line, read once without moving the offset.
- **Skipped sessions.** A rollout whose `session_meta.source` is a `subagent` object (any kind: `review`, `compact`, `thread_spawn`, `memory_consolidation`, `other`, including the `guardian` approval reviewer) maps to nothing; the parent's open turn window covers its edits. No Codex `SUBAGENT_START`/`STOP` in v1.
- **Records** (`attribution_source: harness_log`; `timestamp_ms` is the record's own top-level `timestamp`):

  | Rollout record | Traction Event |
  |---|---|
  | `session_meta` | synthesized `SESSION_START` (`cwd` = `session_meta.cwd`, `model_id` = the first `turn_context.model` as a safe identifier ≤ 64 bytes), sent just before the session's first other event |
  | `turn_context` whose `cwd` differs from the session's current one | `CWD_CHANGE` with the new `cwd` (later events carry it) |
  | `event_msg` `task_started` | `PROMPT_SUBMIT`, held (below) |
  | `response_item` `function_call` / `custom_tool_call` | `TOOL_PRE`, `tool_name` = `namespace.name` (or `name`) as a safe identifier ≤ 64 bytes, else none |
  | the matching `function_call_output` / `custom_tool_call_output` (same `call_id`) | `TOOL_POST`, or `TOOL_FAIL` for a non-zero exit code in a pinned shape (below) |
  | `task_complete` / `turn_aborted` with a non-null `error` | `STOP_FAILURE` |
  | `task_complete` without `error` | `TURN_END{completed}` |
  | `turn_aborted` without `error` (any `reason`) | `TURN_END{aborted}` |
  | `item_completed`, `token_count`, `thread_settings_applied`, `user_message`, `agent_message`, `reasoning`, `compacted`, `world_state`, `token_usage_record`, `inter_agent_communication_metadata`, `additional_tools`, developer messages, unknown types, an output with no matching call (Desktop writes some with no `call_id`) | nothing |

- **Held `PROMPT_SUBMIT`.** A `task_started` is held until the turn's first non-injected user `message`; its `prompt_char_len`, `has_stacktrace` and `repo_symbol_hits` are then computed in memory (the same reducer and symbol index as Claude prompts) and the text dropped. It is flushed with null metrics at the first record of the turn that cannot be a prompt (`reasoning`, a tool call, an assistant `message` / `agent_message`), at a turn end or at a new `task_started`. End of file never flushes it. Injected user messages are a text block wrapped in one tag (`<environment_context>…</environment_context>`, `<user_instructions>`, `<turn_aborted>`, …) or the `# AGENTS.md instructions` block; they are never scored. In the fixtures the typed message follows `task_started` within milliseconds.
- **Held lines and resume.** The saved offset never passes a held `task_started` line, nor a tool call whose output has not been read, so a restart rereads them (the open call's `tool_name` is needed for its output). Open calls are cleared at the turn's end. A call whose output never matches (Desktop writes some outputs with no `call_id`) keeps the offset pinned until its turn ends; in a turn that never ends (a killed Codex) every restart rereads from that call, and the record-derived IDs absorb the repeats.
- **Exit codes.** Only two output shapes set `exit_code`, scanned in memory (only the integer is kept): (1) code-mode `exec` (Codex's default tool in 0.169: one script tool whose output is a list of `input_text` items): an item that is a stringified `exec_command` result object with `chunk_id` and an integer `exit_code` (the first non-zero, else the first); (2) a direct `exec_command` text output: a `Process exited with code N` or `Exit code: N` line in the header before `Output:`, or the last line of an output with no `Output:` header (a matching line in the command's own output never counts). Every other shape (including a code-mode script that prints only the command's output, and every `apply_patch` failure) is `TOOL_POST` with `exit_code: null`. The spec's guessed `exec` JSON `metadata.exit_code` shape does not occur: `metadata.exit_code` appears only on `apply_patch` outputs, which stay `TOOL_POST` in v1.
- **Event IDs.** Derived with the daemon's deterministic event ID helper from `(harness_id, thread_id, …, event_type)`: `"session_start"` for `SESSION_START`; `turn_id` for turn events; `(call_id, "pre" | "post")` for tools; `(turn_id, cwd)` for `CWD_CHANGE`; `(file identity, line offset)` only for a record without its own ID. A reread, a restart or a revert file replaying history therefore maps to the same IDs, and the events table's `INSERT OR IGNORE` and the Router's one-`SESSION_START`-per-session rule absorb them.
- **Error record (confirmed).** Codex never persists its `Error` / `StreamError` / `Warning` events in a rollout. A failed turn shows up only as a non-null `error` (`{message, codex_error_info}`) on `task_complete`, or on `turn_aborted`. Checked against codex-rs `main` @18cf9ef (= `rust-v0.171.0`) and seen in the `api-error` fixture (`codex_error_info: model_not_found`).
- **Attribution and coverage.** Codex sessions are log-tailed sessions that report turn boundaries, so they get turn windows with the shared `LOG_TAIL_HOLD`, `WINDOW_CLOSE_GRACE` and `STALE_TURN_TIMEOUT`. Codex never emits `SESSION_END`: a crashed turn stops claiming edits by `STALE_TURN_TIMEOUT`. Codex has no live source in v1, so live coverage never drops a Codex record. Session Pause spans keyed by `(codex-*, thread_id)` still apply to tailed records; no Codex pause command exists in v1 (the tray Pause covers Codex).

### T3 Code provenance

Live child process evidence can populate an otherwise empty `parent_orchestrator_id` with an opaque `t3:` identifier on a routed native Harness event. The OpenCode plugin supplies optional `pid` and `ts` hints for this purpose. The event timestamp is still the daemon's receive time. The tag leaves the native Harness, session, Project routing and clock inputs intact. See [T3 Code ancestry attribution](t3-attribution.md) for the platform rules and evidence.

### OpenCode mapping (plugin and DB poller)

OpenCode reaches the daemon two ways under the one live-coverage rule above: the Traction plugin posts as it happens (`harness_plugin`, the route and its answers are described under "OpenCode plugin route" in section 1; not repeated here), and the daemon's read-only DB poller reads OpenCode's own SQLite database after the fact (`harness_db_poll`) and fills what the plugin missed. Mapping pinned by real `opencode run` captures (`crates/traction-daemon/tests/data/opencode/`, `scripts/opencode_fixtures.py`).

- **Versions checked.** OpenCode 1.19.6 (`opencode-ai@1.19.6`, source `anomalyco/opencode` tag `v1.19.6`) is "V1"; 2.4.3 (`@opencode/cli@2.4.3`, source `dev` @a092283, the same commit as `@opencode/plugin` 2.4.3) is "V2". Both were run for real (model `opencode/hy4-flash-free`, temp HOME/XDG/`OPENCODE_DB`, synthetic prompts, throwaway repo) and the fixtures are checked by the script's `--check`. One file, `plugins/traction.ts` (embedded in the daemon binary, written by `traction-daemon install opencode`), loads on both majors: `export default { id: "traction", server, setup }`, where V1's loader takes `server(input)` and V2's takes `setup(ctx)`; no version detection. OpenCode runs plugins under Bun and loads the `.ts` directly (no build step).
- **Plugin payload allowlist** (what the plugin ever sends; the daemon allowlist-parses again): `major`, `kind`, `session_id`, `parent_session_id`, `message_id`, `call_id`, `tool`, `exit_code` (only when a number in tool metadata), `cwd`, `model_id`, `provider_id`, `prompt` (the `prompt` kind only), `ts` (ignored by the daemon). Tool `input` / `args` / `output` / `result` / `error` text, message and part text other than the user prompt, system prompts and diffs are never read into a payload. Transport: `http://127.0.0.1:<$TRACTION_PORT or 41937>/v1/hooks/opencode`, `Authorization: Bearer $TRACTION_TOKEN` (no token in the environment: the plugin does nothing), every post uses `AbortSignal.timeout(15)` and errors on redirects. Ordinary hooks send without waiting. Session Pause commands wait for confirmation within the same deadline.
- **V1 plugin hooks to `kind`** (hook names are OpenCode 1.x's):

  | V1 hook | `kind` |
  |---|---|
  | `chat.message` (user text parts joined in memory; a `opencode run` prompt arrives JSON-quoted) | `prompt` |
  | `tool.execute.before` / `tool.execute.after` | `tool_pre` / `tool_post` (`exit_code` from the tool metadata's `exit`: `bash` has one, `write` / `read` none) |
  | `event`: a tool part in `error` state | `tool_fail` |
  | `event`: `session.created` / `session.deleted` | `session_start` / `session_end` |
  | `event`: `session.idle` | `turn_end` |
  | `event`: `session.error` | `stop_failure` (an abort error: `turn_abort`) |
  | `command.execute.before` for `stop-track` / `resume-track` | `pause` / `resume`, then throws (Session Pause below) |

- **V2 plugin hooks to `kind`** (the `ctx` API of `@opencode/plugin` 2.4.3):

  | V2 source | `kind` |
  |---|---|
  | `session.hook("prompt")` (no model id in V2 prompt posts) | `prompt` |
  | `tool.hook("execute.before")` / `tool.hook("execute.after")` | `tool_pre` / `tool_post` (`tool_fail` when `status: error`) |
  | `permission.hook("evaluate")` with `effect: ask` | `permission` |
  | event `session.execution.succeeded` / `.interrupted` / `.failed` | `turn_end` / `turn_abort` / `stop_failure` |
  | event `session.deleted` | `session_end` |
  | event `session.created` (2.4.3 sends none to plugins: the first `prompt` of a session the process has not seen posts a synthetic `session_start` first; a second process continuing the session posts another, which the Router's one-`SESSION_START`-per-session rule absorbs) | `session_start` |
  | `ctx.command.transform` commands `stop-track` / `resume-track` | `pause` / `resume` |

  V2 tool names differ from V1 (`shell` where V1 has `bash`), and V2 also runs model calls through an `execute` code tool that wraps inner tool calls; the inner ones post their own `tool_pre` / `tool_post` with their own call ids. A failing shell command is a `tool_post` with `exit_code: 1` on both majors; `tool_fail` is only for a tool that errors (a `read` of a missing file) and, on V2, an interrupted tool. A V1 `session.error` is followed by `session.idle` (an API-error turn posts `stop_failure`, then `turn_end`); V2 posts `stop_failure` only. `permission.ask` (V1) and the V1 `PERMISSION_REQUEST` are not produced, see the gaps below.
- **Poller rows** (`attribution_source: harness_db_poll`, `timestamp_ms` = the row's own time, `network_class` `local_model` when the prompt's or assistant row's provider id is a built-in local one, as on the plugin route, else `cloud_api`). Each query reads whichever table sets `sqlite_master` shows, each with its own cursor; the JSON paths are extracted inside SQLite (`json_extract`), so tool output and reasoning never reach the daemon, and a prompt's text is reduced to metrics in memory and dropped.

  | Row | Traction Event |
  |---|---|
  | session (V1 `session`, V2 `session_v2`) | synthesized `SESSION_START` (`cwd` = the session directory, `parent_orchestrator_id` from the parent id) |
  | user message (V1 `message` with `data.role = user`, V2 `session_message` type `user`) | `PROMPT_SUBMIT` with `prompt_char_len`, `has_stacktrace`, `repo_symbol_hits` from its text parts (V1 text parts may land after the message row: the message is held until its text arrives or 10 s pass, then emitted with null metrics) |
  | tool part `running` (V1 `part`, V2 `session_part`) | `TOOL_PRE` |
  | tool part `completed` / `error` | `TOOL_POST` (`exit_code` from the tool metadata) / `TOOL_FAIL` |
  | finished assistant message (V1) or V2 `idle` message with outcome `succeeded` | `TURN_END{completed}` |
  | aborted assistant message / V2 `idle` outcome `interrupted` | `TURN_END{aborted}` |
  | errored assistant message / V2 `idle` outcome `failed` | `STOP_FAILURE` |
  | V1 `pending` and V2 `streaming` tool states, text and reasoning parts, `session_message` rows of other types | nothing |

  V2 stores one `assistant` row per model step plus an `idle` row (`data.outcome`); a V1 (1.19.6) database also holds the (empty) V2 tables, so a set is decided per set, never by one table name. Malformed rows are skipped and logged by reason code only; no row content is ever logged.
- **Event ids shared by plugin and poller.** Deterministic where the fact has an id, so the same fact from both sources is one row (`INSERT OR IGNORE`): a tool event from `(opencode, session_id, call_id, phase)` with `phase` `TOOL_PRE` / `TOOL_POST` / `TOOL_FAIL`; a prompt from `(opencode, session_id, message_id, "prompt")`. The poller derives its ids from `(part id or message id, status)` (V1) and `(message_id, ordinal, status)` (V2) and normalises tool calls to the plugin's tuple wherever the call id is present. `SESSION_START` is deduplicated by the Router's one-per-session rule. `TURN_END` / `STOP_FAILURE` ids are fresh UUIDv7s on the plugin route and record-derived on the poller, so they are deduplicated by live coverage, not by id (known gap below).
- **DB path.** `$OPENCODE_DB` (absolute, or relative to OpenCode's data folder; `:memory:` turns the poller off), else `<data folder>/opencode.db` where the data folder is `<$XDG_DATA_HOME>/opencode` (absolute values only) or `~/.local/share/opencode`, the same rule on all three OSes. The daemon config option `opencode_db` overrides it (`None` turns the poller off).
- **Liveness and wake.** A watcher on the database directory (or nearest existing ancestor) watches the configured basename and its `-wal` and `-shm` sidecars. On macOS, kqueue also watches the database and WAL for in-place writes. After seeding, a startup read catches up from stored cursors if OpenCode is running. The poller checks for a live `opencode` or `opencode.exe` immediately before every event read, including reads deferred by the two-second cooldown. Notifications coalesce into one trailing read. A fresh inactive result can schedule one trailing recheck on a subsequent wake.
- **Read-only open.** Each query opens the database `mode=ro` with `PRAGMA query_only = ON`, reads in one short snapshot transaction and closes. It never writes, migrates or checkpoints, holds no long transaction, and never touches another OpenCode file.
- **Cursors** (`opencode_poll_cursor`, one per table set, persisted per batch through the single writer):
  - *Seed at start.* When the poller starts and the database exists, each set without a stored cursor is seeded at once (no liveness gate): the initial cursor and floor are the set's `max(time_updated) + 1`, or the poller's start time if the set is empty. The first session after install is therefore read; only rows already there are history.
  - *Later appearance.* A database created after the daemon started: a set first seen later starts at the poller's start time and is read from there. A set appearing in a database where another set was already seeded (the V1 to V2 migration copying old rows into new V2 tables) is first seen at `max(max(time_updated) + 1, now)` and nothing of it is read, so migrated history is never backfilled.
  - *Lookback.* Reads use `time_updated >= cursor - 3 s` (never below the set's seed point); ids already handed over are remembered for that window and dropped before the Router, so a row committed late with a slightly older timestamp is still read once.
  - *Paging.* Each table is read in pages of 512 rows ordered by `(time_updated, key)`; a page never ends inside one millisecond, so memory is bounded by a page and no row is lost at a page edge.
  - *Restart.* The daemon restores each cursor and its floor. Intermediate chunks keep the previous cursor, or the initial floor on the first read. The final chunk advances the cursor. On upgrade, a cursor from a schema that lacked the floor uses its last saved checkpoint as its floor.
- **Session Pause (`/stop-track`, `/resume-track`)** applies to `(opencode, session_id)` through the plugin's `pause` / `resume` posts and drops events of the paused span like Claude Code's, including poller rows (spans compare the row's `timestamp_ms`); the poller has no pause rule of its own.
  - *V1.* The installer writes `command/stop-track.md` and `command/resume-track.md` (harmless body "Traction isn't running; tracking was not paused.", for when the plugin is not loaded). `command.execute.before` awaits the pause post within the same 15 ms budget, shows a toast through `client.tui.showToast` inside `try/catch` ("Traction tracking paused for this session.", or "Traction could not confirm the tracking change. Try again."), and **always throws**, so the command aborts before `prompt()`: no model call, no user message stored. A headless `opencode run --command stop-track` still throws (the toast failure is swallowed): exit 1. The user sees `UnknownError: Unexpected server error. Check server logs for details.` (the thrown text only reaches the server log); the toast is the confirmation. Spike and capture evidence on 1.19.6: 1 session, 0 messages, `v1/stop-resume-track` posts exactly one `pause` then one `resume`.
  - *V2.* Plugin commands registered with `ctx.command.transform`; their async `execute` awaits the bounded `pause` or `resume` request. It resolves on explicit daemon confirmation and rejects with a message if confirmation is unavailable. Neither outcome starts a model call or stores a user message. A `command/stop-track.md` file wins over the plugin's own command on V2 (the markdown body ran as a user prompt in `v2/command-collision`, and no `pause` post was sent), so the installer writes the command files only when `opencode --version` reports major 1 or is unreadable, and removes Traction-marked ones on any other major. V2 has no headless slash command in `opencode run`; the fixtures drive the command through `opencode api POST /api/session/<id>/command`.
- **Not hooked in v1.** `permission.ask` (no call site in 1.19.6), `experimental.chat.messages.transform` and `experimental.text.complete` (raw history and text, no signal Traction needs): see the deviation note in `docs/steps.md`.
- **Known v1 gaps.**
  - Channel databases (`opencode-<channel>.db`) are not read; set `$OPENCODE_DB` to point the poller at one.
  - A user-defined local provider (a custom localhost endpoint) is `cloud_api`; only the built-in `ollama`, `lmstudio` and `ollama-chat` ids are `local_model`.
  - V1 has no `PERMISSION_REQUEST` (`permission.ask` is never called by 1.19.6); V2 posts one from `permission.hook("evaluate")`.
  - A V1 turn interrupted by SIGINT posts nothing after `tool_pre` (the process dies first), so nothing closes the turn but the stale-turn timeout (the database holds no ended turn either); V2 posts `tool_fail` then `turn_abort`.
  - `TURN_END` ids are non-deterministic on the plugin route (fresh UUIDv7), so a turn end seen by both sources relies on live coverage, not id equality, to stay single.
  - A database on a UNC path (`\\server\share`) is not supported or tested.
  - Windows file-notification latency for `opencode.db-wal` is unverified (CI covers the poller through the same watcher, with no real OpenCode on Windows); the queries are rate-limited and the cursors make a late wake harmless.

## 2a. Project Identity

- A **Project** is a folder, Git or not (see `docs/adr/0001`). Project root resolution: Git repo root (worktrees collapsed via `--git-common-dir`) → nearest ancestor with a project marker → the Harness session's starting folder. System, home-root, cache, and dependency folders never become Projects.
- The daemon is the only place `project_id` is derived (the pure derivation lives in `traction-core`; all file system and Git work stays in the daemon). The exact formulas are under "Project ID derivation" below. The per-device secret is a 32-byte random file in the daemon data folder (`~/.traction/device.secret`, raw bytes, mode `0600`), separate from the bus token; a malformed one stops startup rather than being replaced, since a new secret would change every `dir:` ID.
- **ID pinning:** the first time a Git Project Root resolves with a commit, its `git:` ID is stored against the repo's canonical common dir and reused afterwards, even if `origin` changes later. Another device may compute a different ID if its remote was added at a different time; the website merge (Step 4b) reconciles that.
- `git:` IDs are used once a repo has a first commit. **Migration is alias-only:** when a registered `dir:` Project gains its first commit, the daemon records an alias (`dir:` ID → `git:` ID) in one transaction. Stored Traction Events are append-only and are never rewritten, so events hashed under the `dir:` ID keep verifying; new events (including late ones carrying the old `dir:` ID) are stored under the `git:` ID, and every Project query includes aliased IDs (through the daemon's `project_event` SQLite view, whose `project_id` is the final ID after following alias chains; cycles are refused) so history stays together.
- **Hardened Git:** every daemon `git` call is read-only plumbing (`rev-parse`, `rev-list`, `config --get`) through one wrapper with `--no-optional-locks -c core.fsmonitor=false -c safe.bareRepository=explicit` and a null `core.hooksPath`, killed after a **5 s** hard timeout (treated as "not a Git repo" for that resolution). Repos rooted at `$HOME` are skipped.
- **Registration:** `POST /v1/project` with a JSON body `{"path": "/abs/path"}` (unknown fields rejected, same size cap and same `Host`/`Origin`/token checks as `/v1/event`) registers the Project Root the path resolves to and answers `200 {"project_id": "..."}`. Excluded, missing or non-folder paths get `422` with a reason code: `excluded_path` (`$HOME`, a filesystem root, an OS/cache folder or a dependency folder such as `node_modules`), `user_excluded_path` (inside a folder listed in the daemon's global ignore file, `~/.traction/ignored-folders`), `path_not_found` or `not_a_folder`. A body that is not `{"path": <string>}` gets `400 malformed_registration`; a relative path gets `400 invalid_path`.
- Project metadata synced to the server (owner- and reviewer-visible; the public projection uses the checked repository basename):
  - `project_name` (folder basename by default, user-renamable)
  - `project_root_path` (absolute path)
  - `project_home_relative_path` (e.g. `~/code/my-game`)
  - `os_username`
  - `linked_repo` (optional `github.com/<owner>/<repo>`, set from the website)

### Project ID derivation

Derived only by the daemon's Router, using the pure functions in `traction-core` (`git_project_id`, `dir_project_id`, `normalize_origin`). `||` is byte concatenation, `0x00` is the fixed separator, and the digest is lowercase hex.

- `git:` = `"git:" || hex(SHA-256(lower(root_commit_hex) || 0x00 || normalize_origin(origin)))`. A missing or blank `origin` hashes as the empty string.
- `dir:` = `"dir:" || hex(SHA-256(device_secret || 0x00 || canonical_root_utf8))`. `device_secret` is the 32-byte per-device secret, so a `dir:` ID cannot be confirmed from a path alone.
- **Origin normalization:** trim whitespace; strip the scheme, userinfo and port; lowercase the host (path case is kept); rewrite scp-style `user@host:owner/repo` to `host/owner/repo`; strip any trailing `/` and `.git`. Local paths (`file://`, Windows drive paths) keep only their path. `https://github.com/A/B.git`, `git@github.com:A/B` and `ssh://git@github.com:22/A/B/` all normalize to `github.com/A/B`.

## 2b. Presence Minute (Presence Sensor)

One device-wide record per wall-clock minute, written by the daemon through the single SQLite writer into the append-only `presence_minute` table (no-update/no-delete triggers, like `traction_event`; primary key `minute_start_ms`). It never crosses the Local Ingestion Bus. It holds counts, ratios and closed enums only: no key code, character, pointer position, window title, URL or raw application identifier has a slot.

```json
{
  "minute_start_ms": 1795432800000,
  "key_events": 40,
  "pointer_events": 120,
  "injected_events": 0,
  "active_subslots": 5,
  "cadence_entropy_milli": 2750,
  "category_sec": {"ide": 30, "terminal": 20, "browser": 10, "ai_desktop": 0, "other": 0},
  "category_switches": 3,
  "idle_sec": 0,
  "telemetry_tier": "full"
}
```

- Unknown fields are rejected. **A field the minute's tier cannot fill is `null`, never `0`.**
- `telemetry_tier`: `full` (idle, category, real-vs-injected input counts), `reduced` (idle and category; `key_events`, `pointer_events`, `injected_events` and `cadence_entropy_milli` are `null`), `idle_only` (idle only; `category_sec` and `category_switches` are `null`), `none` (everything `null`). A `reduced`/`idle_only` minute is weaker evidence *for* the user and never evidence *against* them.
- Sampling is per 10 s sub-slot (six per minute): the OS idle timer and the foreground category are read once per sub-slot, so `category_sec` has 10 s resolution and `category_switches` counts changes between sub-slot reads. Input events arrive by OS notification (X11 only) and the sensor sleeps otherwise: with no input it wakes once per sub-slot.
- `key_events` / `pointer_events` count every input event of that kind, **injected ones included**; `injected_events` is the injected subset of them (so real input is `key_events + pointer_events - injected_events`, and the injected ratio is `injected_events / (key_events + pointer_events)`, at most 1).
- Sub-slots close on a fixed grid from the minute start. A stall (suspend, a stuck thread) closes the sub-slots it covered: one the sensor reached within a sub-slot of its end is sampled, a later one stays unobserved and adds nothing. A completed minute with any observation is written with only what was observed; a minute with none has no row (the rollup treats a missing row as tier `none`) and a warning is logged.
- `active_subslots` (0 to 6): `full` counts sub-slots with real (non-injected) input. `reduced` and `idle_only` derive it from the idle timer (the timer reset inside the sub-slot), so injected input cannot be told apart there.
- `idle_sec`: seconds in sub-slots whose idle timer was at or above `IDLE_THRESHOLD_SEC` (30). `SUBSLOT_SEC` (10) lives in `traction-core`; `IDLE_THRESHOLD_SEC` (30) and `MIN_CADENCE_SAMPLES` (8) are `idle_threshold_sec` and `min_cadence_samples` in the `traction-rules/1` Ruleset (section 3).
- `cadence_entropy_milli`: Shannon entropy (bits x 1000) of log2-binned intervals between consecutive real events inside the minute, `null` below `min_cadence_samples` intervals. Only a 16-counter histogram is kept; individual intervals are never stored.
- A minute the sensor joined more than a sub-slot late, or slept through (the clock jumped more than a sub-slot), is dropped. Nothing is written for time the daemon was down. A restart inside one minute keeps the first row. Tray and session pause do not stop presence.
- Category mapping is one compiled-in table per OS (macOS bundle IDs, Windows executable names, X11 `WM_CLASS`) resolving to `ide | terminal | browser | ai_desktop | other`, in memory. Unknown is `other`. The raw identifier is never stored or logged.

### Backends and spike outcomes

| OS | Foreground | Idle | Injection signal | Tier now |
|---|---|---|---|---|
| macOS | `NSWorkspace.frontmostApplication` bundle ID | `CGEventSourceSecondsSinceLastEventType` (combined session state) | none | `reduced` |
| Windows | `GetForegroundWindow` -> process executable (`QueryFullProcessImageNameW`) | `GetLastInputInfo` + `GetTickCount` | none yet | `reduced` |
| Linux X11 | `_NET_ACTIVE_WINDOW` -> `WM_CLASS` | XScreenSaver `QueryInfo` | XInput2 raw events; `sourceid` of an XTEST slave = injected. Only the event type and `sourceid` are read. | `full` (lowered on error) |
| Linux Wayland / no display | none | none yet | none | `none` |

- **macOS spike (run on macOS 26, no Accessibility/Input Monitoring granted): no prompt-free injection signal.** `CGEventPost` from an untrusted process (to the session and HID taps) is dropped by the OS: neither `CGEventSourceCounterForEventType(HIDSystemState, ...)` nor the `CombinedSessionState` counter moved after 40 posted events, so a `HIDSystemState` vs `CombinedSessionState` delta could not be shown to separate injected from hardware input. Showing it for a *trusted* poster would need Accessibility, which the product must not ask for. Decision: macOS is `reduced`; the counter-delta helper stays unit-tested (with a recorded wrap and race shapes) for a future opt-in. Idle and the frontmost bundle ID are readable with no prompt.
- **Windows spike: not run.** The development host was macOS, and the Raw Input `SendInput` check (`RAWINPUTHEADER.hDevice == NULL`) and the Defender/AV check on an unsigned build need a Windows machine. Decision: Windows ships `reduced` (the specified baseline) and no input hook of any kind exists in the crate (a test scans the sources). Open: run the spike on a Windows host before building the `full` tier.
- **Linux Wayland idle (`ext-idle-notify-v1`, `org.freedesktop.ScreenSaver`) is not built yet**, so Wayland reports `none`. Open follow-up; the tier model already carries `idle_only`.
- Wayland wins over an XWayland `DISPLAY`: XWayland only sees X clients.

## 2c. Work Buckets, Activity Rollups and Commit Observations (Three-Clock rollup)

A pure, deterministic function in `traction-core` (`rollup`, `work_buckets`, `activity_rollups`): Ruleset + Traction Events + Presence Minutes + Commit Observations in, 60 s Work Buckets and 120 s Activity Rollups out. No I/O, no clock, no floats; inputs are sorted by `(timestamp_ms, event_id)` first, so any input order gives byte-identical canonical JSON. The daemon collects inputs and finalizes; the Step 4 server recomputes with the same code.

### Ruleset

One `Ruleset` struct and two consts, `TRACTION_RULES_1` (`ruleset_id = "traction-rules/1"`) and `TRACTION_RULES_2` (`"traction-rules/2"`), listed in `KNOWN_RULESETS` and looked up with `ruleset_by_id`. Nothing else in the workspace defines these numbers; changing any means a new ID. Every Work Bucket and Activity Rollup records its `ruleset_id`.

**`traction-rules/2`** (Step 5a) is `traction-rules/1` with every number above unchanged, plus signed change evidence: `carries_change_evidence = true` and `file_mutations_per_minute_max = 10000` (rules/1: `false` and `0`). The daemon seals new windows under rules/2.

**Coexistence rule.** A sealed row keeps verifying under the Ruleset ID it was sealed with. The two new Work Bucket fields are `Option`s skipped on serialization when absent, so a rules/1 row's canonical JSON and row digest are byte-identical to what was sealed. `validate_*` requires both fields present on a rules/2 bucket and absent on a rules/1 bucket. Absent means "no evidence", never zero: it can never yield a Zero-Change Stretch or any pin. Chains mixing rules/1 and rules/2 rows verify, and the finalizer resumes after the earlier Ruleset's cursor so sealed minutes are never re-rolled.

| Field | Value | Meaning |
|---|---|---|
| `unverified_after_sec` | 90 | Agent time this far past the last verified presence is Unverified Autonomous Time |
| `min_active_subslots` | 3 | Real-input sub-slots (of 6) for verified presence |
| `injected_ratio_flag_milli` | 500 | Injected share of input events (per mille) that flags a minute |
| `robotic_entropy_max_milli` | 500 | Cadence entropy below this is robotic (the sensor already reports `null` below `min_cadence_samples`) |
| `permission_latency_cap_ms` / `_floor_ms` | 120000 / 300 | Clamp and machine-speed floor for approvals |
| `auto_approver_min_fast` | 2 | Floor-fast approvals in one minute bucket that set `auto_approver_suspected` |
| `presence_project_lookback_ms` | 300000 | Window for assigning a present minute to a Project |
| `agent_quiet_ms` | 60000 | Quiet period before a commit counts as human |
| `commit_freshness_ms` | 60000 | Max committer-time distance from the observation |
| `bucket_settle_ms` | 120000 | A minute is finalized once this much older than now |
| `stale_turn_timeout_ms` | 600000 | A silent open turn closes at its last event |
| `activity_rollup_ms` | 120000 | Activity Rollup window (the Anchor cadence) |
| `idle_threshold_sec` / `min_cadence_samples` | 30 / 8 | Presence Sensor constants (section 2b) |
| `anchor_window_ms` / `drift_decay_ms` | 300000 / 600000 | Outcome Anchor window; `browser`/`other` decay span |
| `baseline_min_days` / `baseline_window_days` | 3 / 30 | History needed before comfort may reduce a weight; baseline length |
| `comfort_floor_milli` / `comfort_low_specificity_milli` | 500 / 300 | Lowest comfort weight; specificity below this is "low" |
| `steering_window_ms` | 120000 | Steering looks this close to an anchor |
| `weight_steering_milli` / `_specificity_` / `_friction_` / `_comfort_` | 150 / 250 / 400 / 200 | `verified_struggle` axis weights (sum 1000) |
| `verified_struggle_bar_milli` | 600 | A `verified_struggle` at or above this is "high" (Gate simulation) |
| `friction_revert_milli` / `churn_revert_window_ms` | 500 / 120000 | Friction of Manual Work right after Harness churn |
| `specificity_symbol_milli` / `specificity_stacktrace_milli` | 250 / 400 | Specificity per distinct repo symbol; added by a pasted trace |
| `terse_prompt_chars` / `large_turn_diff_lines` / `terse_big_turn_keep_milli` | 40 / 30 / 250 | A terse prompt launching a large turn keeps this share of its specificity |
| `index_max_entries` / `index_max_projects` / `index_max_name_bytes` / `index_max_prompt_candidates` | 4096 / 16 / 64 / 512 | File-name index caps (below) |
| `index_max_extension_chars` | 8 | Longest file extension stripped to get a stem |
| `index_min_word_chars` / `index_min_stem_chars` / `index_seed_visit_factor` | 3 / 4 / 8 | Shortest matched word; shortest stem or folder name matched alone; attach-time walk visits at most `index_max_entries x factor` entries |
| `degraded_idle_max_sec` / `degraded_tier_credit_milli` | 10 / 600 | A tier with no input counts is present when its OS idle timer ran past `idle_threshold_sec` for at most this many seconds of the minute; credit kept on `reduced`/`idle_only`/`none` minutes |

The persona pass marks (`PERSONA_MARKS_1`, per mille of a 60-minute wall clock) sit beside the Ruleset in `ruleset.rs`: honest debugger at least 600 (400 on `reduced`/`idle_only`); 59 s key-tapper at most 20; trivial-prompt spammer at most 50; Steer-style faker at most 20; its injected variant 0.

### Device Pause and open turns

The rollup ends an open turn only on a `TURN_END`, a `STOP_FAILURE`, a `SESSION_END` or `stale_turn_timeout_ms`, and it knows nothing of `device_pause`. So that an Agent Compute timer never runs on through a pause, the daemon writes, at Device Pause entry, one synthetic `STOP_FAILURE` for every turn it holds open (closing the turn at the rollup the way a Harness `STOP_FAILURE` does). It is stamped at the pause's `from_ms`, carries that session's own `attribution_source` and `network_class`, gets a fresh UUIDv7 and bypasses live coverage and the pause drop rule. It is indistinguishable from a Harness `STOP_FAILURE`: no `attribution_source` value names the daemon, and the schema stays `schema_version: 1`. A session already under Session Pause gets none.

**Restart caveat.** Attribution Windows and open turns live in memory. A turn open only in a previous daemon run has no `STOP_FAILURE` written at entry and falls back to `STALE_TURN_TIMEOUT`, so a short pause that spans a daemon restart can over-count Agent Compute Time up to that timeout. Accepted deviation (`.scratch/step-1e/notes.md`, decision 11).

### Work Bucket (Project x minute)

`project_id`, `minute_start_ms`, `ruleset_id`, `agent_compute_sec`, `idle_autonomous_sec`, `human_active_sec`, `permission_wait_ms`, `commits_human`, `commits_agent`, `injected_hid_detected`, `auto_approver_suspected`, `telemetry_tier`, `tier_limited`, `struggle_axes` (`steering`, `specificity`, `friction`, `comfort_delta`, each 0 to 1000), `verified_struggle` (0 to 1000), `struggle_credit_sec`, and, under `traction-rules/2` only, `file_mutations` and `agent_cloud_sec`.

- **`file_mutations`** (rules/2): the count of every `FILE_MUTATION` recorded for the Project in the minute, whatever its attribution (Manual Work and Harness edits alike), saturating at `file_mutations_per_minute_max`. Counts only. A minute with a mutation and no other time still yields a bucket. Absent under rules/1.
- **`agent_cloud_sec`** (rules/2): the part of `agent_compute_sec` that came from Harnesses whose `network_class` is `cloud_api` (a turn takes the class of its opening event; a second counts as cloud when any open turn in that Project is `cloud_api`). Never above `agent_compute_sec` (`validate_*` rejects it, and a bundle that breaks it fails `rows_mismatch`). Local-model Harnesses (`ollama`) and manual time contribute zero. Absent under rules/1.

- **`agent_compute_sec`**: union of open turn intervals per Project per minute. A turn opens at `PROMPT_SUBMIT` and closes at `TURN_END`, `STOP_FAILURE` or `SESSION_END` (the last two close every open interval of their session at their timestamp), or at its last event once `stale_turn_timeout_ms` passes. Subagents and parallel sessions never add time. A second belongs to an interval when its start lies inside it, so a minute-aligned 10 minute turn is exactly 600 s. Device-wide, a second with `k` active Projects is split `1/k` each (rounded down), so the sum over Projects never exceeds 60 s per minute.
- **Verified human presence** (a minute): `active_subslots >= min_active_subslots` (or, on a tier that reports no input counts at all, `idle_sec <= degraded_idle_max_sec`), not `injected_hid_detected`, and some foreground time in `ide`/`terminal`/`browser`/`ai_desktop`. The category clause is skipped when the tier is `idle_only`/`none` or `category_sec` is `null`, and the bucket sets `tier_limited`. A verified minute assigned to a Project is 60 `human_active_sec`.
- **`idle_autonomous_sec`**: agent seconds that are not within `unverified_after_sec` after a verified minute's end (a verified minute keeps its own 60 s plus 90 s fresh) or after an unflagged `PROMPT_SUBMIT`. Always `<= agent_compute_sec`.
- **`injected_hid_detected`**: injected ratio `injected_events / (key_events + pointer_events)` (the counts include injected events) at or above `injected_ratio_flag_milli`, or `cadence_entropy_milli` below `robotic_entropy_max_milli`. A flagged minute gives no verified presence, no anchor and 0 `human_active_sec`.
- **Presence to Project**: each present minute goes to exactly one Project, the one with the most recent Traction Event or Commit Observation in `[minute end - lookback, minute end)`; the later timestamp wins, equal timestamps go to the smaller `project_id`; otherwise none. So the sum of `human_active_sec` over Projects is at most 60 per minute.
- **`permission_wait_ms`**: `PERMISSION_REQUEST` to the session's next `TOOL_POST` / `TOOL_FAIL` / `PROMPT_SUBMIT` / turn close, clamped to `[0, cap]`. It adds to `human_active_sec` (never past the minute's 60 s) only when the span holds real input (`key + pointer - injected > 0`; on `reduced`/`idle_only`, `active_subslots > 0`) and the minute is not flagged. An approval with known zero real input, or `auto_approver_min_fast` approvals under the floor in one bucket, sets `auto_approver_suspected` and earns nothing. Unknown input (no Presence Minute, tier `none`) earns nothing and flags nothing.
- **`commits_human` / `commits_agent`**: a Commit Observation is human when its Project had no open turn and no Harness event (`harness_id` set) in the prior `agent_quiet_ms`; otherwise agent.
- A minute with no Presence Minute (daemon down, filled in by a tailer) is `telemetry_tier: none`, with 0 Human Active Time.

### Activity Rollup (device x 120 s window, aligned)

`window_start_ms`, `ruleset_id`, `minutes_observed`, `category_share_milli` (per category, per mille of category seconds), `switch_rate_milli` (switches per observed minute x 1000), `mean_cadence_entropy_milli`, `injected_ratio_milli`, `telemetry_tier` (the weakest tier among observed minutes). Only whole aligned windows holding at least one Presence Minute are produced.

### Commit Observation (daemon-local, not a Traction Event)

`(project_id, commit_oid, observed_ms)`. The observer polls each worktree’s HEAD reflog modification time and size on a monotonic deadline. Git filters new reflog entries by local commit action and returns only counts and object IDs. For each transition, the observer reads the first parent and committer time by immutable object ID. The parent must match the prior tip (or both must be absent for a root), and the time must fall within `commit_freshness_ms`. The observer retries an interrupted or changing read before advancing its baseline. Commit messages, authors and diffs never enter the daemon.

### Tables (append-only, except `struggle_baseline` and `rollup_cursor`)

- `commit_observation (project_id, commit_oid, observed_ms)`, key `(project_id, commit_oid, observed_ms)`.
- `work_bucket`, key `(project_id, minute_start_ms, ruleset_id)`, one column per Work Bucket field (`file_mutations` and `agent_cloud_sec` are nullable: `NULL` is a rules/1 row with no evidence).
- `activity_rollup`, key `(window_start_ms, ruleset_id)`.
- `struggle_baseline (day, friction_hist, specificity_hist)`: the local comfort baseline (see "Struggle signals and credit"). The one table exempt from append-only: a day's row is upserted as days are finalized and days past `baseline_window_days` are pruned. It holds 10-bin histogram counts only, never events or timestamps.
- `rollup_cursor (ruleset_id, finalized_through_ms)`: the finalizer's bookmark, the only mutable table of the three-clock output, written in the same transaction as the rows it covers.
- `chain_key (key_id, public_key, created_at_ms)` and `chain_link (key_id, seq, window_start_ms, ruleset_id, prev_hash, payload_digest, entry_hash, sealed_at_ms, clock_regressed, payload_json, signature)`: the signed chain of section 4, **append-only** (`BEFORE UPDATE`/`BEFORE DELETE` triggers abort). Each non-empty window is sealed in the same transaction as its rows and the cursor, so a finalized row is never unsealed. No mutable "tip" table exists: the Chain Tip is the current key's highest `seq`. The only tables that are not append-only remain `struggle_baseline` and `rollup_cursor`.

**Device Signing Key.** `<data dir>/signing.key` holds the 32 raw bytes of an Ed25519 seed (created from the OS CSPRNG, never the macOS Keychain or the Linux Secret Service, which can prompt or fail on a headless machine); `<data dir>/signing.pub` holds the public key as lowercase hex plus a newline, for the user to give a reviewer. `signing.key` is owner-only: mode `0600` on Unix (a looser mode is tightened and warned about), a protected DACL with one full-control ACE for the current user on Windows. It is distinct from `device.secret` (the `dir:` Project ID key) and the bus token, never logged or sent, and a malformed file stops startup instead of being replaced. A missing file while a chain exists starts a successor chain (section 4).

The finalizer computes each minute once `bucket_settle_ms` has passed over the end of everything the minute can depend on (aligned down to a whole rollup window). That forward context is derived from the Ruleset (`context_fwd_ms`: Anchors and steering neighbours out to `drift_decay_ms`, a friction loop closing up to `stale_turn_timeout_ms` later, a permission reply within the latency cap), so a minute is final about 12 minutes after it ends. Each batch runs the pure engine over the batch plus `context_back_ms` before it and `context_fwd_ms` after it, with all inputs of that span loaded, and keeps only its own minutes: finalizing in many small batches is byte-identical to one whole-range engine call (while the baseline holds fewer than `baseline_min_days` days; the baseline fold between batches is the one intended difference), writes buckets with `INSERT OR IGNORE`, and resumes after a restart from `rollup_cursor`. Later events never rewrite a finalized minute (attribution is live-only). Its first pass waits one settle period after daemon start, so a restarting tailer can add the down-time events first.

### Struggle signals and credit

Scored per Work Bucket by `traction-core` (pure, integer-only, no I/O). Every constant is a Ruleset field.

**Outcome Anchors** (a timestamp per Project): Manual Work (a `FILE_MUTATION` no Harness session owns); a Harness `FILE_MUTATION` inside an open turn that a human `PROMPT_SUBMIT` started (the prompt's minute must not be `injected_hid_detected`; a prompt in a flagged minute launches no anchor), with a strength equal to that prompt's `specificity` (a terse `"continue"` anchors nothing; every other anchor has strength 1000); a human commit (`commits_human`, anchored at its minute); the `TOOL_POST` that closes a friction loop; an approved permission that earned real-input credit.

**Credit.** `struggle_credit_sec = human_active_sec x weight`, `weight = anchor x comfort x tier`, where `tier` is `degraded_tier_credit_milli` on a `reduced`, `idle_only` or `none` minute and 1 otherwise (weaker evidence for the user, never against), so it never exceeds `human_active_sec`, which is kept unchanged for audit. A present minute's anchor weight is the strongest anchor inside it or within `anchor_window_ms` of it (each at its own strength, 0 to 1); with none in the window, 0. A minute whose foreground is mostly `browser`/`other` and holds no anchor of its own decays linearly from 1 to 0 over `drift_decay_ms` of distance to the nearest anchor (a 5-minute-old anchor leaves weight 0.5 and a 7-minute-old one 0.3; such a minute counts anchors out to `drift_decay_ms`, while every other minute counts them only inside `anchor_window_ms`).

**Open question (human decision).** An unflagged `PROMPT_SUBMIT` counts as a presence instant for the `unverified_after_sec` rule (it keeps the following 90 s of agent time verified) even when the Presence Minute it lands in is not itself verified. The submission is a deliberate act the daemon saw, but a hook-driven bot could replay it; whether to require a verified minute is undecided and the behaviour is left as is.

**Axes** (0 to 1000):

- `steering`: of the Project's present minutes within 2 minutes of the bucket, the share that switch between at least two of `ide`/`terminal`/`browser`/`ai_desktop` (`category_switches >= 1`) within `steering_window_ms` of an anchor.
- `specificity`: for the turn each `PROMPT_SUBMIT` starts, `min(1000, repo_symbol_hits x specificity_symbol_milli + (has_stacktrace ? specificity_stacktrace_milli : 0))`, multiplied by `terse_big_turn_keep_milli` when the prompt is shorter than `terse_prompt_chars` and the turn's summed `|diff_lines_delta|` is at least `large_turn_diff_lines`. A minute takes the maximum over the turns covering it. `"continue"`/`"fix all"` therefore score 0.
- `friction`: 1000 for each minute a verification loop spans, in event order within a session: `TOOL_FAIL`, then a `FILE_MUTATION` (Harness in that session, or Manual Work in the Project), then a `TOOL_POST` of the same `tool_name` within `stale_turn_timeout_ms`. The signal records a same-tool retry result. The rollup does not check its exit code. Code size is never read. A Manual Work minute within `churn_revert_window_ms` after a Harness `FILE_MUTATION` scores `friction_revert_milli` (the watcher sees no contents, so rework right after agent churn is the observable shape of a revert).
- `comfort_delta`: `1000 - familiarity`, where familiarity is the share of the baseline's present minutes that had no friction (bin 0) and specificity below `comfort_low_specificity_milli` (the smaller of the two shares). A minute with friction or real specificity, or any minute with fewer than `baseline_min_days` days of history, is 1000 and its comfort weight is 1. Otherwise the comfort weight is `1 - (1 - comfort_floor) x familiarity`: it falls smoothly toward `comfort_floor_milli` and never reaches 0.

`verified_struggle` is the weighted mean of the four axes (`weight_*_milli`).

**Baseline.** One `BaselineDay` per UTC day: two 10-bin (100 per mille wide) histograms of the present minutes' friction and specificity. The finalizer scores a batch against the stored baseline, then folds the batch's present minutes in and prunes to the newest `baseline_window_days` days, in the transaction that writes the batch.

**`repo_symbol_hits`.** The daemon keeps, per watched Project, an in-memory set of 64-bit hashes of lower-cased file names, file stems and folder names (never contents): a bounded breadth-first names-only walk when the Project is attached (honoring the watcher's exclusions, `.gitignore` and `.tractionignore`), then every mutation the watcher reports. Common words (`main`, `index`, `test`, ...) and stems under 4 characters never match alone. A Claude Code prompt (hook or transcript) is reduced in memory to at most `index_max_prompt_candidates` hashed words, counted against the index of the Project holding its `cwd`, and dropped with the text; the count is stored. `null` means no index covers the `cwd` (for example the Project's first prompt, which can arrive before registration), not zero.

## 3. Server Sync: the Per-Device Heartbeat (Every 2 Minutes, No PII)

The daemon's sync client (one task) sends **one heartbeat per device**, not per Project, to `POST /v1/anchors`. The wire types live in `traction-core::sync` (`deny_unknown_fields`, no floats) and are shared by the daemon, the server and the cross-platform test servers. The server never runs chain verification on a heartbeat (verify at submission, `docs/adr/0004`).

### Pairing (`traction login`)

1. `POST /v1/pairings` `{public_key, previous_key_id, device_label}` -> `{pair_code, poll_secret, login_url, expires_in_sec}`. The public key is the Device Signing Key's; `previous_key_id` names the key being replaced when a Successor Chain re-pairs.
2. The CLI opens `login_url` (`<server>/auth/login?pair=<code>`). The server authenticates the user through the `AuthProvider` (users are keyed by the provider's stable `sub`) and shows one plain HTML page with the pairing code and an **Approve device** button. A `GET` never approves; `POST /auth/approve` needs a double-submit CSRF token (`SameSite=Strict` cookie plus form field) and refuses a foreign `Origin`.
3. `POST /v1/pairings/poll` `{pair_code, poll_secret}` -> `{status: pending|approved|expired, device_token, device_id}`. The token (32 random bytes, 64 hex) is delivered exactly once. The server keeps only its SHA-256. On approval the server pins the public key in `device_keys`, where each public key has a single owning device. An approval from another account returns `409`. A successor key is added to the same device and **every historical `key_id` stays trusted**.
4. The device stores the token at `<data-dir>/server.token` (`0600`, an owner-only DACL on Windows), the server URL at `server.url`.

`DELETE /v1/devices/{id}` revokes a device's token and stops its keys being accepted for new Anchors; the keys stay trusted for history. Every authenticated call is rate limited per device (token bucket); a refusal is `429` with `Retry-After`.

### The heartbeat request

```json
{
  "tip": {"key_id": "ed25519:...", "seq": 41, "entry_hash": "<64 hex>", "window_start_ms": 1800000000000},
  "sync_mode": "realtime",
  "sent_at_ms": 1800000900000,
  "work_buckets": [ ...WorkBucket... ],
  "activity_rollups": [ ...ActivityRollup... ],
  "projects": [ {"project_id": "...", "project_name": "...", "project_root_path": "...",
                 "project_home_relative_path": "...", "os_username": "..."} ],
  "timeline_marks": [ ...TimelineMark... ]
}
```

- `tip` is the Chain Tip of this request (the newest Chain Link it carries) and its window. One request carries one key: a backlog never mixes two chains.
- `sync_mode` is `realtime` or `offline_buffered`. The daemon marks a request `offline_buffered` once its oldest window ended more than **20 minutes** ago (`OFFLINE_BUFFERED_AFTER`, the server's default `MAX_ANCHOR_LAG`).
- The rows are the Work Buckets and Activity Rollups (section 2c, unchanged) sealed since the last acknowledged window, in ordered chunks of at most **30 Chain Links** (`MAX_LINKS_PER_REQUEST`); `projects` is the metadata (section 2a) of the Projects those buckets and marks name. `linked_repo` is set from the website, never sent by the daemon. `timeline_marks` are the unsigned Timeline Marks of the same minutes (below); the field may be absent (older daemons).
- The server body cap is 2 MiB (`[anchor_policy] max_body_bytes`).

### The heartbeat reply and the Capture Nonce

The reply is `{anchor, server_received_at_ms, accepted, rejected, capture_nonce?}`. `capture_nonce` is optional (a server that predates Visual Proof Mode omits it) and is `{ "id": "<token>", "nonce": "<64 lowercase hex = 32 bytes>", "issued_at_ms": <server clock> }` (`traction_core::CaptureNonce`, `deny_unknown_fields`). The server rotates it **daily per device** (`[anchor_policy] capture_nonce_rotation_ms`, default one day), issues it inside the heartbeat's transaction, and keeps **every** nonce it ever issued in `capture_nonces` (migration `0005`; `REVOKE ALL ... FROM PUBLIC`, never served by any API; removed by `DELETE /v1/me`). The daemon stores the newest one in `<data-dir>/capture_nonce.json` (owner-only) together with the time it received it, and keeps it nowhere else: not in SQLite, a log or a bundle (`CaptureNonce`'s `Debug` prints `<secret>`). Section 4 derives the capture schedule from it; `docs/adr/0007-server-seeded-capture-schedule.md` says what that proves.

### The server's checks and answers

The server assigns a monotonic per-device `server_received_at` and stores the Anchor `(device, key_id, seq, entry_hash, window_start_ms, sync_mode, sent_at_ms, server_received_at)`.

- `(device, key_id, seq)` is **idempotent** when `entry_hash` and `window_start_ms` match (`anchor: "duplicate"`). A mismatch returns **`409 anchor_conflict`**. The reply keeps the original Anchor receipt time. Newly supplied buckets, current device skew, and Capture Nonce rotation use the current heartbeat's receipt time.
- The tip's key must be pinned for the calling device and derive the requested `key_id` (`403 key_not_pinned`). A revoked device or bad token is `401`.
- `422 future_window`: the tip window starts after `server_received_at + MAX_FUTURE_SKEW` (2 min). `422 window_too_old`: it is older than `MAX_BACKLOG_AGE` (45 days). Both are policy constants in `[anchor_policy]`, not part of the Ruleset.
- Each row is validated by pure `traction-core::sync` functions and answered `accepted` or `rejected` with a value-free reason code: `unknown_ruleset`, `human_active_over_minute` (`human_active_sec` > 60), `credit_over_human_active`, `idle_over_agent_compute`, `agent_compute_over_minute`, `misaligned_minute`, `misaligned_window`, `window_after_tip` (a window after the tip's), `invalid_project_id`, `window_too_old` (an item beyond `MAX_BACKLOG_AGE`) and `value_out_of_range`. `struggle_out_of_range` means an axis or the verified score exceeds 1,000. Rollups also reject `minutes_observed_over_window`, `category_share_out_of_range` (shares sum to more than 1,000 per mille), and `injected_ratio_out_of_range` (above 1,000 per mille).
- `422 value_out_of_range` rejects a tip sequence, window, or send timestamp outside PostgreSQL's signed 64-bit range. Project metadata containing a NUL returns `422 invalid_project_metadata` before any row is written.
- The daemon moves its `sync_cursor` past **terminal** rejections (`window_too_old`, per item or as a whole-request `422`), keeping a local count, and retries everything else with jittered backoff, honouring `Retry-After`.

### Timeline Mark (unsigned, outside the chain; `docs/adr/0005`)

```json
{"project_id": "dir:<64 hex>", "minute_start_ms": 1800000000000,
 "mutations_manual": 2, "mutations_harness": 1, "turns_started": 1, "tool_failures": 0,
 "harnesses": ["claude-code", "codex-cli"]}
```

- **Counts per Project and UTC minute**, computed by the daemon finalizer from stored events (the same events the bucket batch reads) and written once with that batch into the daemon's `timeline_mark` table, through the single writer. `mutations_manual` is `FILE_MUTATION` with no `harness_id`, `mutations_harness` is `FILE_MUTATION` attributed to a Harness, `turns_started` is `PROMPT_SUBMIT`, `tool_failures` is `TOOL_FAIL`. `harnesses` is the sorted set of `harness_id`s that produced any event in the minute. A minute with no event has no mark.
- **Content-free.** The type is `deny_unknown_fields` and holds counts and `harness_id`s only: never `cwd`, `model_id`, a session ID, a path or any text.
- **Unsigned.** A mark is not in a Chain Link and is never proof. The server stores it in a `timeline_marks` table partitioned on `minute_start_ms` (same partition policy as the other tables), and every API response labels marks `"integrity": "unsigned"`. Signing them could be a later `bundle_schema` bump.
- **Validation.** The server checks `project_id` (`invalid_project_id`), minute alignment (`misaligned_minute`), the tip window (`window_after_tip`), age (`window_too_old`) and the bounds (`invalid_timeline_mark`: a count above 100,000 or a repeated `harness_id`). A refused mark is answered like any rejected item (`item.kind: "timeline_mark"`), and the daemon never holds its cursor back or retries because of one.

### Timing flags, overlap merge and read APIs (server, S2)

- **`late_anchor`:** a `realtime` bucket first anchored more than `MAX_ANCHOR_LAG` (20 min) after its minute ended. **`offline_buffered`:** buckets of a request sent in `offline_buffered` mode are tagged and count as Logged Hours only, never as proof of timing. The tags are set when a row is first anchored and never change.
- **`clock_skew`:** the server stores `skew = server_received_at - sent_at_ms` on every Anchor and flags the device (`GET /v1/me`) while `|skew| > MAX_CLOCK_SKEW` (2 min) for its newest heartbeat.
- **Multi-device overlap merge (read time only):** one user's Human Active Time is capped at 60 s per UTC minute across devices and Projects. Every bucket in an over-cap minute shrinks by the same proportion (`60 / total`) with integer math and the largest-remainder rule, ties broken by `(device_id, project_id)`; `struggle_credit_sec` scales by the same proportion (floored, never above the merged human time); the minute is flagged `multi_device_overlap`. Agent Compute Time is never capped and stored rows are never changed. Live totals (`GET /v1/live`), the Project list and the timeline all report the merged figures.
- **Private history** is available to the owner, reviewers and admins (`[roles]` lists of provider `sub`s). Their `GET /v1/users/{user_id}/projects` includes all Projects with `project_id`, `project_root_path`, `project_home_relative_path`, `os_username` and `linked_repo`. `GET /v1/users/{user_id}/projects/{project_id}/timeline?from_ms&to_ms` (at most 7 days) lines up Work Buckets, Activity Rollups, commit oids and Timeline Marks per minute for the same authorized callers. `DELETE /v1/me` hard-deletes every row the user owns.
- **Public profiles** start with a random handle and can opt out at `/visibility`. `GET /api/public/profiles/{handle}` returns `handle`, `projects` and `totals` for `/u/{handle}`. Each public Project exposes the checked GitHub repository basename as `project_name` and its Human Active Time, Struggle Credit and Agent Compute Time. A Project needs a recorded public Linked Repo and sharing enabled. Every member of a merged group must meet the same condition and identify the same repository. Axum applies this policy to one database snapshot before overlap merge. The anonymous `GET /v1/users/{user_id}/projects` uses the same projection and keeps its `{visibility, projects}` response. Opted-out profiles return 404 by handle and an empty anonymous Projects list by user ID. Both responses use `no-store`.

**Build Stories and Craft Breakdown.** The owner dashboard reads synced Work Buckets whether or not the Project has a submission. Human Active and AI Leverage use the existing merged Logged Hours in seconds across all synced history. Human seconds share the 60-second cap across the eligible devices and Projects in each UTC minute. AI Leverage sums Agent Compute seconds and may overlap Human Active Time.

The debugging/verification read uses the 10,080 UTC minutes ending with the latest eligible synced minute, inclusive. A Project counts each UTC minute once after alias resolution, even when several devices or Rulesets contribute. A minute counts toward `verification_loop_minutes` if any bucket has full friction (1000). Otherwise it counts toward `rework_signal_minutes` if a bucket has its Ruleset's `friction_revert_milli`. These are counts of minutes with a signal. A signal can coincide with either clock and supplies no separate duration. Unsigned Timeline Marks are excluded.

A Build Story reports at most the latest full-friction evidence minute per Project as `verification_loop_minute_start_ms` (Unix milliseconds, UTC minute start). It indicates a tool failure, a change and a result from a same-tool retry. The bucket cannot identify a tool, command, specific bug or test, the retry exit status, the exact loop boundaries or how many times the tool was retried. Lower friction and absent evidence yield no story. Older `traction-rules/1` buckets still carry friction, and their absent change counts stay unavailable. Reduced or missing presence telemetry limits the clock detail and is flagged in the owner breakdown without changing the meaning of friction.

The public profile by handle exposes the evidence minute only when an eligible Project has a story. It applies the allowed original Project set to both the evidence window and the evidence rows, as well as to both passes of the time merge, in the same snapshot. The legacy Projects list retains the time-only projection.

- **Recorded GitHub visibility** drives public sharing. Both the link and the repository-wide check must record a public result strictly younger than `[github] public_visibility_ttl_sec` (default 900 seconds, capped at 3600, zero disables Project publication). Missing, expired or future-dated checks exclude the Project. A newly recorded private result withdraws that repository across links on subsequent reads. Link, sync and Submission Eligibility checks can refresh visibility. Anonymous reads use the stored checks in their database snapshot.

**Profile embeds.** The public profile response includes `profile_url` on the configured `[server] public_url` origin. Next.js uses the same anonymous profile read for `/u/{handle}/card.svg` and `/u/{handle}/badge.svg`. Both show Logged Human Active Time and link back to the profile. The card lists up to four published Project names and their time. Both SVGs are self-contained and use `no-store`. Withdrawing a Project changes subsequent origin responses, and withdrawing the profile returns 404 for both images.

**Deep-flow streak and comfort-zone growth.** Both dashboard metrics use synced Work Buckets with positive Human Active Time, a recorded Telemetry Tier other than `none`, and no injected-HID flag. Reduced and idle-only tiers count with their existing Human Active Time estimates. Both current Rulesets record the friction and specificity axes used here. The metrics describe available synced evidence, including offline work once synced. Missing minutes supply no evidence. Agent Compute Time and Timeline Marks supply neither active minutes nor signals.

- **Day boundary.** UTC days begin at 00:00. The reference day is the day of the latest eligible Work Bucket in the read. The displayed reference stays tied to synced work during an absence. On return, the new reference day advances both windows and any intervening missing day breaks the streak.
- **Deep-flow streak.** Count consecutive qualifying UTC days ending on the reference day, up to 30 days. A qualifying day has at least 30 consecutive UTC minute buckets in which at least one eligible row recorded all 60 seconds of Human Active Time. Simultaneous rows across Projects, devices and Rulesets qualify a minute once. Partial rows cannot be combined into a full minute because the buckets do not resolve their sub-minute overlap. A gap, a partial minute, or midnight breaks a run. These runs describe recorded activity at one-minute resolution. If the reference day has no qualifying run, the streak is zero. With no eligible buckets the dashboard reports that it has no synced Human Active Time for this metric.
- **Comfort-zone growth.** The observation period is the seven UTC days ending on the reference day, inclusive. The baseline is the 30 UTC days immediately before that period. In each period the denominator is distinct UTC minutes with any eligible row. The numerator is minutes with at least one eligible row recording positive friction or specificity of at least 300 per mille. Each minute counts once, including when both signals or multiple rows occur. Each period needs at least 30 active minutes across at least three distinct UTC days. If either sample falls short, growth is unavailable. Round each share to the nearest per mille, with ties rounded up, and display the difference in percentage points. The change describes the frequency of recorded signals. The device-local `comfort_delta` is a struggle-scoring axis that can default to 1000 with insufficient local history. This dashboard comparison uses the recorded friction and specificity signals directly.
- **Read model.** The owner dashboard and public profile by handle return `progress`, containing `as_of_day_ms` (UTC midnight in Unix milliseconds, or null), `deep_flow_streak_days` and `comfort_zone_growth` (null, or `baseline_per_mille` and `observation_per_mille`). Axum uses the same read snapshot and Project visibility filter for the reference day and the two metrics. Owner reads include all eligible Project work. Later public reads omit withdrawn Projects from the whole calculation. The legacy Projects list keeps its time-only response.

Stored buckets and rollups are typed columns that round-trip exactly to `WorkBucket` and `ActivityRollup` (no JSONB), so the later submission cross-check is struct equality. Live Logged Hours totals (`GET /v1/live`, Server-Sent Events, event `totals`; `resync` after a missed update) are sums of these synced, unverified buckets and are never proof.

The owner dashboard uses Axum's same-origin HttpOnly session. `GET /api/owner/dashboard` returns the display name, merged totals in seconds and named Projects with their merged totals. `GET /api/owner/live` emits a `refresh` SSE event when it connects, when new buckets arrive or when the fanout subscriber misses an update. Each refresh reads the current dashboard snapshot for the account identified by the session. Axum also uses this snapshot for the initial HTML and React responses, passing Next.js a one-time reference to the render data. The owner dashboard API, stream and personalized page responses use `no-store`.

## 4. Signed Hash-Chain & Redaction Tombstones

Step 3a (`traction-core::chain`, sealed by the daemon's single writer, verified by the same code in the `verify` command and, from Step 4, the server). Step 3b (S1) fills `frame_digest` with the window's Frame Records (see **Frames** below); the format is unchanged, so 3a chains and devices with Visual Proof Mode off still verify byte for byte.

**Domain separation.** Every hash and signature input starts with a fixed ASCII tag that ends in `0x00`. No tag is a prefix of another, so no byte string is valid in two domains. All JSON is canonical (sorted keys, no whitespace, no floats), all digests are SHA-256 in lowercase hex, signatures are 64 bytes of lowercase hex.

| Tag | Input after the tag |
|---|---|
| `traction/v1/key-id\0` | the 32-byte Ed25519 public key |
| `traction/v1/rows\0` | canonical JSON of one Project's rows in one window |
| `traction/v1/device-rows\0` | canonical JSON of the window's Activity Rollup, or `null` |
| `traction/v1/payload\0` | canonical JSON of the Link Payload |
| `traction/v1/link\0` | canonical JSON of the Link Header |
| `traction/v1/sig/link\0` | the 32-byte `entry_hash` (what Ed25519 signs) |
| `traction/v1/manifest\0` | canonical JSON of the bundle manifest body (and of the `chains` array, for `chains_digest`) |
| `traction/v1/sig/manifest\0` | the 32-byte manifest digest |
| `traction/v1/frame\0` | one Frame's WebP bytes then its 16-byte salt (`frame_hash`, Step 3b) |
| `traction/v1/frames\0` | canonical JSON of one window's Frame Records, sorted by `frame_id` (`frame_digest`, Step 3b) |

**Chain Link.** One per sealed 120 s Activity Rollup window that holds any row (a window with nothing in it gets no link).

```text
key_id         = "ed25519:" || hex(SHA256("traction/v1/key-id\0" || public_key)[..16])
rows_digest    = SHA256("traction/v1/rows\0" || canonical_json(ProjectWindowRows))
payload        = { window_start_ms, ruleset_id, device_rows_digest,
                   projects: [{ project_id, rows_digest }, ...],   # sorted by project_id, unique
                   frame_digest,                                   # the window's Frames; 32 zero bytes when none
                   supersedes }                                    # null, or the previous chain's tip (see below)
header         = { schema_version: 1, seq, prev_hash, payload_digest, key_id, ruleset_id,
                   window_start_ms, sealed_at_ms, clock_regressed }
payload_digest = SHA256("traction/v1/payload\0" || canonical_json(payload))
entry_hash     = SHA256("traction/v1/link\0" || canonical_json(header))
signature      = Ed25519.sign("traction/v1/sig/link\0" || entry_hash)
```

- `ProjectWindowRows = { project_id, work_buckets (sorted by minute), commit_oids (sorted, de-duplicated, lowercase 40/64 hex) }` for one Project in one window. Commit oids replace the old `git_diff_hash`: a Step 4 reviewer can cross-check them against the Linked Repo, and reading them needs no diff.
- `device_rows_digest` covers the window's Activity Rollup (counts and ratios only), device-wide.
- Genesis sentinel: `prev_hash` is 64 `'0'` characters exactly when `seq == 0`, and never otherwise. Later links carry the previous link's `entry_hash`.
- `frame_digest` replaces the old `frame_hash_n`: the digest of the window's Frame Records (see **Frames**), or 32 zero bytes when the window has none (every 3a link, and every device with Visual Proof Mode off).
- `sealed_at_ms` is the wall clock at sealing, stored as is. If it is earlier than the previous link's, the link sets `clock_regressed: true`: advisory, signed, counted in the report, never a failure on its own. `window_start_ms` must still strictly increase.

**Verification** (`verify_strict` only: it rejects small-order public keys and non-canonical `S`; a loaded public key must also not be weak). The checks run per link in this order and the first failure in chain order is returned, so the result is deterministic for any tamper. Each error has a stable `code`.

| # | Check | Error (`code`) |
|---|---|---|
| 1 | `schema_version == 1` | `unsupported_schema` |
| 2 | position: link 0 is `seq 0` with the genesis sentinel; link `i > 0` has `seq == i` | `truncated_genesis`, `duplicate_seq`, `seq_gap` |
| 3 | `key_id` is the chain's (and pinned) key | `unknown_key` |
| 4 | `payload_digest` recomputes; window and ruleset match the header; every digest the held rows cover recomputes (a Project in scope with rows but no entry, or an entry but no rows, also fails); when the caller holds Frame Records (`verify --data-dir`), `frame_digest` recomputes from them | `payload_hash_mismatch` (`part`: payload, device_rows, the Project, or frames) |
| 5 | `entry_hash` recomputes from the header | `entry_hash_mismatch` |
| 6 | the signature verifies strictly | `invalid_signature` |
| 7 | `prev_hash` is the previous `entry_hash` | `broken_prev_hash` |
| 8 | the window advances and is aligned to the window length | `window_order` |

After the walk: a row in a window between the first genesis and the last tip that no link covers is `unanchored_row`; an expected tip that differs from the last link is `tip_mismatch`. Rows after the last tip are reported as `pending`, rows before the first genesis as `legacy` (they predate Step 3; they are not proof and are left out of bundles).

**Key discontinuity and successor chains.** A device has one chain per Device Signing Key it ever held. A missing `signing.key` while a chain exists starts a **successor chain**: a new key, a new genesis at `seq 0`, and `payload.supersedes = { key_id, seq, entry_hash }` naming the previous chain's tip (only the new key can sign it, since the old key is gone). Chains are ordered by genesis window; a chain that starts before the previous one ends is `chain_overlap`, two chains with one key are `duplicate_chain`, and a `supersedes` that is not the previous tip is `supersedes_mismatch` (the old chain's tail was cut or changed). A successor shown without its predecessor never passes: rows before its genesis are `unanchored_row`, and with those removed too its `supersedes` is `supersedes_mismatch`. A successor genesis with `supersedes: null` is allowed (a key lost together with the database cannot name a tip) and is reported as an unlinked discontinuity. Several chains are **never merged silently**: the report lists every chain and every discontinuity, and there is no combined tip.

**`verify` output and exit codes.** `traction-daemon verify <bundle> | --data-dir <path> [--trusted-key <hex>]... [--expect-tip <key_id>:<seq>:<entry_hash>]` prints:

- `OK chains=<n> links=<n> tip=<key_id>:<seq>:<hash> pinned=<bool> clock_regressions=<n> pending=<n> legacy=<n>`
- one `WARN key_discontinuity from=<key_id> to=<key_id> at_window=<ms> linked=<bool>` per discontinuity
- a `NOTE` line when no `--trusted-key` was given (the keys are self-asserted by the input)
- or `FAIL <code> key=<key_id> seq=<n>` (`-` where a field does not apply; `part=` and `window=` follow for `payload_hash_mismatch` and `unanchored_row`).

Exit code **0**: verified, exactly one chain. **2**: verified, but more than one chain (a key discontinuity must never read as a clean pass). **1**: verification failed or the input was unreadable.

**Honest limits.**

- The local chain is tamper-evident *since sealing*: rows finalized before Step 3a, and rows a window after the tip, are not covered.
- Truncating the **tail** of a chain (or of a database) is invisible without a tip learned from outside (`--expect-tip`, or an Anchor the server holds from Step 4). A bundle's manifest tip stops edits only because the manifest is signed.
- Without `--trusted-key` the chain's own public key is trusted on first use, so a whole chain rebuilt under a fresh key verifies (with a different `key_id` and `pinned=false`). Pin the key from the user's `signing.pub`.
- `clock_regressed` and `sealed_at_ms` are the device's own clock; they flag, they do not prove.

**Frames (Step 3b, S1; spec `.scratch/step-3bc/spec.md` Q2, Q7, Q8).** With Visual Proof Mode on (`traction-daemon visual-proof enable`; off by default), the daemon runs a short-lived `traction-daemon capture-frame` child for each scheduled Frame. The child grabs the focused display (ScreenCaptureKit `SCScreenshotManager` on macOS 14+, GDI `BitBlt` on Windows, X11 `GetImage`; Wayland and older macOS report `unsupported`), re-checks focus right after the grab (`focus_changed` discards it), downscales to 720 px high (never up), computes a 64-bit dHash (9×8 grayscale) and stops **before encoding** when it is within `DHASH_SKIP_DISTANCE` (3) bits of the previous Frame's. Otherwise it encodes lossy WebP, draws a 16-byte salt and computes

```text
frame_hash   = SHA256("traction/v1/frame\0" || webp_bytes || salt)          # deviation 2: domain-tagged
FrameRecord  = { frame_id, frame_hash, captured_at_ms, trigger, scheduled_at_ms, nonce_id }
frame_id     = "<captured_at_ms>-<2-digit counter>"                         # [1-9][0-9]*-[0-9]{2} (or 0-NN)
trigger      = "scheduled" | "turn_start" | "tool_fail" | "focus_shift"
frame_digest = SHA256("traction/v1/frames\0" || canonical_json([FrameRecord...] sorted by frame_id))
             = 32 zero bytes when the window has no Frames
```

for the Frames whose `captured_at_ms` falls in the link's window. Vectors: `crates/traction-core/tests/frame_vectors.rs`. A record holds ids, hashes, times and closed enums only, never a title, path or file name. The child prints exactly one JSON line, `{"status":"written","frame_id","frame_hash","dhash","captured_at_ms","width","height"}` or `{"status":"duplicate","dhash"}` or `{"status":<permission_denied|unsupported|focus_changed|error>}`, and never opens SQLite. The daemon kills it after `CAPTURE_CHILD_TIMEOUT` (10 s), keeps only the dHash of the last successfully recorded Frame (8 bytes) and never decodes or holds pixels. The single writer stores the record in the append-only `frame` table (plus local `window_start_ms`, `width`, `height` and `pixels_state` ∈ `present|redacted|expired`, which is outside every digest because Redaction and expiry happen after sealing). The finalizer does not seal a window while a capture child for it is running. A Frame reported after its window was sealed is discarded with its Vault file and never re-sealed. At startup, Vault files without a record (a killed child, an uncommitted write) are deleted.

The default WebP quality is 15 (`visual_proof.json` `webp_quality`): measured on a real, text-dense 1280×720 macOS screen, q15 gives ~29 KB, q30 ~36 KB, q60 ~48 KB.

**Permission and platforms (S2, Q6).** Visual Proof Mode is off by default. `traction-daemon visual-proof enable` is the **only** code path that asks the OS for screen capture access (`CGRequestScreenCaptureAccess` on macOS, called from one place; a source scan pins it). Install, startup, the scheduler, the `capture-frame` child and every other command only *check* (`CGPreflightScreenCaptureAccess`, which never prompts). `visual-proof status` prints `on | off | permission_missing | unsupported(wayland) | unsupported(macos_version)`. A Wayland session (including XWayland) and macOS older than 14 are `unsupported`: `enable` refuses (exit 1, nothing stored) and the portal is never tried. While it is off, unsupported or not permitted there are no children, an empty Vault and a zero `frame_digest`.

**When a Frame is allowed (Q4).** All of: Visual Proof Mode is on; a Project is **active**, meaning a stored `FILE_MUTATION` or Harness event for a Project within `CAPTURE_ACTIVE_WINDOW` (5 min); no Device Pause is running; no session is paused (an open `session_pause` span from `/stop-track` without a `/resume-track`, however old: stored events stop while paused, so only a resume ends it); a window is focused; the denylist passes; and the focused app's category is `ide`, `terminal`, `browser` or `ai_desktop` (`other` is never captured). The child reapplies the focus policy immediately before and after the grab and discards changes to the window, display or title. A Device Pause, Session Pause or Visual Proof Mode change invalidates the current attempt, even across a quick resume. The daemon cancels the child and discards its staged pixels. It checks the same permission generation before publishing a file and queuing its record. An unreadable database counts as inactive and paused.

**Denylist (Q5), fail closed.** Nothing from it is stored or logged: a decision is a closed enum or an opaque focus token, and the title is dropped as soon as it is checked.
- *Password managers*, by app identity (never by title), refused whatever the category: macOS bundle-ID prefixes `com.1password.`, `com.agilebits.`, `com.bitwarden.`, `org.keepassxc.`, `org.keepassx.`, `com.keepassium.`, `com.hicknhacksoftware.macpass`, `com.dashlane.`, `com.lastpass.`, `me.proton.pass`, `com.apple.passwords`, `com.callpod.`, `com.enpass.`, `com.nordsec.nordpass`, `com.roboform.`; Windows executables `1password.exe`, `bitwarden.exe`, `keepass.exe`, `keepassxc.exe`, `dashlane.exe`, `lastpass.exe`, `protonpass.exe`, `proton pass.exe`, `keeper.exe`, `enpass.exe`, `nordpass.exe`, `roboform.exe`; X11 `WM_CLASS` (either string) `1password`, `bitwarden`, `keepassxc`, `keepass2`, `keepassx`, `dashlane`, `enpass`, `proton-pass`, `protonpass`, `nordpass`, `keeper`, `seahorse`, `org.gnome.seahorse.application`, `kwalletmanager5`. All case-insensitive (`presence::category`).
- *Private/incognito windows*, by title, case-insensitive substrings, every browser's set applied to every `browser` and `ide` window (an editor or IDE can open private windows or show a browser's title too): `incognito` (Chrome, Chromium, Arc, Opera), `inprivate` (Edge), `private browsing` (Firefox, Safari), `(private)`, `[private]`, `private window`, ` - private`, ` — private` (Brave, Vivaldi, Opera, Safari), `tor browser`.
- *Private state unknown (macOS browsers)*: macOS window titles carry no private-mode marker (a Safari private window reads `Start Page`, a Chromium-family incognito window reads the page title once a page is open), and nothing else readable without new permission prompts tells a private window from a normal one. So no macOS `browser` window is captured (`PrivateStateUnknown`), whatever its title; IDE, terminal and AI desktop windows are unaffected. macOS browsers include Comet (`ai.perplexity.comet`) and Chromium (`org.chromium.Chromium`).
- *Focused `.env` files*, by title in any captured app (editor, terminal or browser tab): the title is split into tokens at every character that cannot be part of a file name (anything but letters, digits, `.`, `-`, `_`), and a token matches when it holds `.env` at its start or after at least one character, followed by the end, `.`, `-` or `_`, or is `.envrc`: `.env`, `.env.local`, `.env.production`, `.env.development.local`, `.env-sample`, `.envrc`, `prod.env`, `config.env.local`. `.envelope`, `.environment.ts`, `envoy.yaml`, `environment.ts` and `env.rs` do not match.
- *Unreadable title*: for a `browser`, `ide` or `terminal` window whose title cannot be read, or reads empty, no Frame is taken. On X11 the title is read up to 1024 bytes; a longer one (the server reports bytes left over), one that is not valid UTF-8, or a `_NET_WM_NAME` of the wrong type is unreadable, never a prefix and never a fallback to `WM_NAME`. On macOS the title comes from the window list, which hides other apps' window names without Screen Recording, so a Mac without it takes no browser, editor or terminal Frames (and takes no Frame at all, since the grab needs the same permission).

**Triggers and rate (Q10).** A Frame can be triggered by a scheduled slot, a turn start (`PROMPT_SUBMIT`, the `TURN_START` of `docs/goal.md`), a `TOOL_FAIL`, or a focus shift that changes the app category, in that order of preference within one tick. Event triggers are read from the stored events (an event stamped more than `TRIGGER_FRESHNESS`, 10 s, before it is seen, such as a backfilled transcript, triggers nothing). One shared floor, `CAPTURE_MIN_GAP` (20 s), spaces every capture attempt from every trigger; a slot that falls under the floor is spent without a Frame. The daemon persists the last consumed slot per nonce before the capture decision and resumes strictly after it. dHash dedup (`DHASH_SKIP_DISTANCE`) applies to every trigger. Event Frames have `scheduled_at_ms: null` and `nonce_id: null`.

**Capture schedule (S2, choice E).** One `traction-core` function (`capture_schedule.rs`) serves the daemon and, from S3, the server:

```text
mac      = HMAC-SHA256(key = nonce (32 raw bytes), msg = tₖ as u64 big-endian (8 bytes))
interval = 60_000 + (u64::from_be_bytes(mac[..8]) % 30_000)        # ms, in [60_000, 89_999]
tₖ₊₁     = tₖ + interval
t₀       = the first 120_000 ms-aligned window boundary strictly after the daemon received the nonce
```

Vectors, cross-checked against Python `hmac`/`hashlib`: `crates/traction-core/tests/capture_schedule_vectors.rs`. A scheduled Frame records `scheduled_at_ms = tₖ` and the nonce's `id` as `nonce_id`. A skipped slot (inactive, denylisted, under the floor, duplicate, failed child) still advances the schedule. A newer nonce takes effect at its own `t₀`, and the old schedule stops there. A device restarted days after receiving a nonce resumes the same slots (the walk from `t₀` is deterministic); a slot more than 90 s overdue is skipped, not captured late. **Before the first nonce** the schedule is local jitter: the same reduction, `interval = 60_000 + (u64::from_be_bytes(r[..8]) % 30_000)`, over 32 bytes from the OS CSPRNG, `t₀` = the first boundary after Visual Proof Mode starts, `nonce_id: null` (reported as `local_jitter`). **Offline**, the last nonce keeps seeding the schedule for `CAPTURE_NONCE_MAX_AGE` (7 days after its `issued_at_ms`, by the daemon's clock), because the server still holds it; after that it is local jitter until a fresh nonce arrives.

**Retention (S2, Q11).** A job on the capture thread runs at startup and then every `RETENTION_INTERVAL` (24 h), whether or not Visual Proof Mode is on. It queues one write on the single writer, which sets `pixels_state = expired` and, once that commit succeeds, deletes the Vault file: for every Frame older than `VAULT_RETENTION` (45 days), then oldest first until the Vault is within `vault_max_bytes` (`[capture]`, default 2 GB). Frame Records are never deleted. A Frame belongs to every Project that had a Work Bucket or stored event in its 2-minute window; Frames of a **pinned** Project (`traction-daemon vault pin|unpin|pins <project_id>`, `<data-dir>/vault_pins.json`) or of a Project with a **pending submission** (`submit` holds a marker under `<data-dir>/pending-submissions/`, ignored after 6 h) are skipped by age and by the cap alike (they count toward the size). Constants: `CAPTURE_ACTIVE_WINDOW` 5 min, `CAPTURE_MIN_GAP` 20 s, interval 60 000-89 999 ms, `DHASH_SKIP_DISTANCE` 3, `CAPTURE_CHILD_TIMEOUT` 10 s, `CAPTURE_NONCE_MAX_AGE` 7 d, `TRIGGER_FRESHNESS` 10 s, `VAULT_RETENTION` 45 d, `vault_max_bytes` 2 GB, 720 px target height, WebP quality 15.

**Vault (Q7).** `<data-dir>/vault/` holds one file per Frame, `<frame_id>.bin = nonce (24 bytes) || XChaCha20-Poly1305(vault.key, salt || webp, aad = frame_id || frame_hash)`, written through a temp file and a rename, plus `vault.key` (32 random bytes, created by `visual-proof enable` with the same owner-only permissions as `signing.key`). The associated data binds each file to its name and record, so a file moved to another Frame or paired with an edited hash does not decrypt. A backup of the complete data directory contains the key and the metadata needed to decrypt the Frames. Protect that backup as you would the original pixels.

**Redaction and Expired Frames (Step 3c, choices A and B).** Redaction and expiry happen after sealing, so neither is in a Frame Record or in `frame_digest`; the record stays forever and `frame_digest` keeps recomputing.

- **User Redaction** (`export-bundle --redact <frame_id>`, and the Review & Redact page) records the choice in the append-only `frame_redaction` table (`frame_id`, `redacted_at_ms`), sets `pixels_state = redacted` and, once that commits, **permanently deletes** the Frame's Vault `.bin` (pixels and salt). It cannot be undone. A running daemon (the Review & Redact page) applies it on its single writer thread; the CLI needs the daemon stopped and takes the single-instance lock, so it is the only writer. A Vault file whose delete fails is removed by the startup Vault sweep, which deletes every file whose Frame is not `present`.
- **Expired Frame**: retention deleted the pixels (`pixels_state = expired`, see Retention above).
- **Before export, the daemon decides.** A Frame from a window exclusive to the exported Project whose Vault file is gone, does not decrypt, or does not hash to its record is exported as `{ "redacted": true }` with no files. Its `reason` is `"expired"` when `pixels_state = expired`, and `"user"` in every other case (a user Redaction, a hand-deleted or an undecryptable file); user cases count in `redacted_user_pct`.
- **After export, the archive is fixed.** An entry with `redacted: false` must ship both files and they must hash to its record; stripping or changing them fails (`frame_missing`, `frame_hash_mismatch`). The signed manifest's `frames_digest` covers every entry's `redacted` and `reason`, so flipping an entry to `redacted: true` fails too (`manifest_frames_mismatch`, or `manifest_signature_invalid` if the manifest was re-signed with another key).

**Review & Redact page (Step 3c S4, Q13).** The daemon serves a vanilla HTML/JS/CSS page, embedded in its binary, at `/submit` on the loopback HTTP port only (over the Unix socket `/submit` is `404`).

- **Session.** `traction-daemon submit --review --project <id> [--no-browser] [--port <n>]` calls `POST /v1/review` `{"project_id": "<id>"}` (bearer token, same `Host`/`Origin`/token checks as `/v1/event`; `422 unknown_project` for an id the data folder does not know), which answers `200 {"code": "<32 hex>"}`, a one-time 128-bit code. The CLI builds `http://127.0.0.1:<port>/submit?k=<code>`, checks it with `traction_core::secure_http_url` and refuses (exit 1, value-free message) before `open_in_browser` if the check fails; `--no-browser` prints it. `GET /submit?k=<code>` redeems the code once, within `REVIEW_CODE_TTL` (60 s), for a `traction_review` cookie (`HttpOnly; SameSite=Strict; Path=/submit; Max-Age=1800`, `REVIEW_SESSION_TTL` 30 min) and answers `303` to `/submit`, so the code leaves the address bar. At most 8 codes and 8 sessions are held (oldest dropped), only as secrets and expiry times.
- **Checks on every `/submit` request.** The bus's `Host` check first (`403 forbidden_host`). Then `Origin`: absent or exactly the daemon's own, else `403 forbidden_origin`; a same-origin `Origin` is accepted only with a valid session cookie, and every `POST` must carry it. This rule is scoped to `/submit`: the bearer-token routes (`/v1/*`) keep accepting the daemon's own `Origin` as in section 1, since the page never holds the bearer token and Step 1a callers rely on it. With no valid session every `/submit` route answers `401` with nothing but the "run `traction-daemon submit --review`" page. Every answer is `Cache-Control: no-store` with a strict CSP (`default-src 'none'`, scripts, styles and images from `'self'` only, `frame-ancestors 'none'`), `X-Frame-Options: DENY`, `nosniff` and `Referrer-Policy: no-referrer`.
- **API** (JSON answers carry ids, timestamps, closed enums, counts and percentages only, never a title, path or file name):
  - `GET /submit/api/frames`: `{project_id, frames: [{frame_id, captured_at_ms, trigger, pixels: present|redacted|expired, width, height}], frame_count, redacted_user, expired, redacted_user_pct, expired_pct}`, the Frames an export carries, oldest first. A `present` Frame whose Vault file is gone shows as `redacted` (choice B). The filmstrip, pixel reads and Redactions cover only sealed windows exclusive to the session’s Project. An export retains the signed records of every sealed window. Frames from mixed, other-Project or unassigned windows have the signed reason `out_of_scope` and carry no pixel or salt file.
  - `GET /submit/api/frames/<frame_id>`: that Frame's WebP, decrypted and verified against its record for this request only (`image/webp`, `no-store`), or `404 no_pixels`. The daemon caches no decrypted Frame.
  - `POST /submit/api/redact` `{"frame_ids": [...], "confirm": true}`: the user Redaction above, applied on the single writer and answered only once committed (`200 {"redacted": n}`). If that commit fails or takes over 30 s the answer is `503 redaction_pending`: the Redaction stays queued and still lands (asking again is harmless). Without `confirm: true` it is `400 confirmation_required`; an id that names no Frame redacts nothing (`422 unknown_frame`); at most 4096 ids.
  - `POST /submit/api/export`: writes `<data-dir>/exports/<export_id>.traction-bundle`, where `export_id` is `<project_id>-<exported_at_ms>` with every non-alphanumeric character turned into `-` (a valid file name on every OS), and answers the figures plus `export_id`. The page shows the full path.
  - `POST /submit/api/submit` `{"export_id": "..."}`: runs the `submit` flow (section 5) on that archive, which must be one of this session's Project's exports (`404 unknown_export` otherwise). Returns `200 {"bundle_id"}`, `409 unanchored_tail_too_large`, or `502 submit_failed`.

## 5. Audit Bundle and `.traction-bundle` Archive (Step 3a export / Step 3c archive / Step 4)

### Frame-less Audit Bundle (Step 3a)

`traction-daemon export-bundle --project <project_id> --out <file> [--data-dir <path>]` writes one canonical JSON file (suggested extension `.traction-bundle.json`). It opens SQLite `mode=ro` with `PRAGMA query_only = ON`, so it is safe while the daemon runs and never blocks its writer. An unknown Project ID is an error (exit 1).

```text
{
  "manifest":     { <manifest body>, "signature": "<hex>" },
  "chains":       [ { "public_key": "<hex>", "links": [ every Chain Link of that key, genesis to tip ] }, ... ],
  "project_rows": { "work_buckets": [ ... ], "commit_oids": { "<window_start_ms>": [ ... ] } },
  "device_rows":  { "activity_rollups": [ ... ] },
  "frames":       []
}
```

- `chains` holds every chain the device holds, in order, device-wide (see "Disclosure" below). `project_rows` holds the exported Project's rows only; `device_rows` holds the Activity Rollups (counts only). Rows before the first genesis window are not exported.
- Manifest body: `bundle_schema: 1`, `project_id`, `linked_repo: null` (Step 5 fills it), the current `key_id` and `public_key`, `chain_count`, `key_ids`, `first_window_ms`, `tip { key_id, seq, entry_hash }` (the last chain's), `link_count`, `bucket_count`, `ruleset_ids`, `exported_at_ms`, `chains_digest` (`SHA256("traction/v1/manifest\0" || canonical_json(chains))`). It is signed with the current Device Signing Key: `Ed25519.sign("traction/v1/sig/manifest\0" || SHA256("traction/v1/manifest\0" || canonical_json(body)))`.
- Verification order: manifest signature (`manifest_signature_invalid`), `chain_count`/`key_ids` against `chains` (`manifest_chains_mismatch`), then the chain checks of section 4 over this Project's rows (`scope = Project`) with the manifest tip as the expected tip, then the manifest's counts, `first_window_ms`, tip key and `chains_digest` (`manifest_chains_mismatch`). With `--trusted-key`, the manifest's signer must be pinned too. A malformed or non-bundle file is `malformed_bundle`.
- Step 3c (`bundle_schema: 2`) fills `frames` and wraps this same JSON as `bundle.json` inside the archive below; the digests do not change.

### Disclosure: other Projects in a device-wide bundle (`git:` ID trade-off)

One chain per device means each Link Payload carries a `{ project_id, rows_digest }` entry for **every** Project that was active in that window (needed to recompute `payload_digest`). A bundle therefore reveals, per sealed window, how many other Projects were active and their opaque `project_id`s, never their rows. `dir:` IDs are keyed by `device.secret` and cannot be linked to a path. A `git:` ID is `SHA-256(root_commit, normalized origin)`, so anyone who already knows a repository's root commit and origin can confirm that the user worked on it in that window. Do not export while a sensitive `git:` Project is tracked. A blinded per-bundle encoding is a possible later change (a new `bundle_schema`), not part of Step 3a.

### `.traction-bundle` archive and `bundle_schema: 2` (Step 3c)

`export-bundle --project <id> --out <file.traction-bundle> [--redact <frame_id>]...` writes a zstd-compressed tar (one zstd frame; ustar, regular files only) holding exactly (Step 3 deviation 1, replacing an earlier `manifest.json` + `buckets.jsonl` split):

```text
bundle.json                 the canonical JSON above, bundle_schema 2
frames/<frame_id>.webp      the Frame's WebP bytes      (unredacted Frames only)
frames/<frame_id>.salt      its 16-byte salt            (unredacted Frames only)
```

A path ending in `.json` gets the bare JSON instead (`.traction-bundle.json`: the same `bundle.json`, no files). `verify` reads `bundle_schema` 1 and 2 in either container; for bare JSON it checks every record and digest but cannot check Frame files, and says so (`files=not_checked`). `submit` sends only the archive, under blob key `bundles/<bundle_id>.traction-bundle`; the server refuses the bare JSON (`malformed_bundle`).

- **`frames`** (schema 2) holds, sorted by `frame_id`, one entry per Frame of every sealed window the bundle's chains cover (a link's `frame_digest` needs all of its window's records): `{ "record": FrameRecord, "redacted": bool, "reason": null | "user" | "expired" | "out_of_scope" }`, with `redacted: false` ⇔ `reason: null`. Schema 1 has `frames: []`.
- **Manifest** (schema 2) adds `frames_digest = SHA256("traction/v1/manifest\0" || canonical_json(frames))`, `frame_count`, `redacted_count` (entries with `reason: "user"`) and `expired_count` (`reason: "expired"`). In schema 1 these keys are absent (not `null`), so 3a signatures are unchanged.
- **Verification order** (first failure wins, stable codes): the manifest signature (`manifest_signature_invalid`); `chain_count`/`key_ids` (`manifest_chains_mismatch`), then `frames_digest` and the three counts against the entries (`manifest_frames_mismatch`); the chain checks of section 4 with, for schema 2, every entry's record per window (`payload_hash_mismatch part=frames`); the manifest's other counts and digests; the manifest signer must match the verified tip key. Schema 1 must verify with an empty Frame set. Every Frame must belong to a verified link. For archives, every unredacted entry has both files and a 16-byte salt and its `frame_hash` recomputes (`frame_missing`, `frame_hash_mismatch`), and no file lacks an unredacted entry (`frame_unexpected`, which also catches files shipped for a redacted entry).
- **Report.** `frame_count`, `redacted_user_pct` and `expired_pct` (percent of the in-scope `frame_count`) are computed from entries in windows exclusive to the Project, never from the manifest's counts. A `reason: "expired"` entry on a Frame captured less than 45 days (`VAULT_RETENTION`) before the earlier of the signed export time and the trusted verification time is counted as a user redaction, with the advisory `expired_claim_too_young`.
- **Archive hardening** (the same `traction-core` reader for the CLI and the server): decompression stops at `max_bytes × 4` (`ARCHIVE_DECOMPRESSION_FACTOR`; `max_bytes` is `[blob] max_bytes` on the server, 64 MiB in the CLI, so 256 MiB), at most `1 + 2 × 16 384` entries (`ARCHIVE_MAX_ENTRIES`), a zstd window of at most 8 MiB, and no bytes after the zstd frame or the tar's end. Only regular files named exactly `bundle.json` or `frames/<frame_id>.webp|salt` (the `frame_id` grammar checked) are allowed: no links, directories, PAX/GNU headers, prefixes, absolute paths, `..` or duplicates. Anything else is `malformed_bundle`.
- **Server.** `complete` unpacks the archive in memory under those caps, runs the core verifier against the pinned keys and stored Anchors, and stores `frame_count`, `redacted_user_pct` (as `redacted_owner_pct` in the anonymized input) and `expired_pct` with the verification summary. It then rechecks every scheduled Frame against the Capture Nonces issued to the device (`frame_timing_mismatch` when the `nonce_id` was never issued to it, `scheduled_at_ms` is not on the schedule from any `t₀` within `max_clock_skew_ms` of issuance, or `captured_at_ms` is before the slot or more than `[anchor_policy] capture_timing_tolerance_ms` (100 s) after it); `HeuristicEngine` makes it Yellow at or above `[heuristic] frame_timing_mismatch_share` (10 %) of nonce-scheduled Frames, informational below, never Red. Local-jitter Frames are counted (`local_jitter_frames`), never flagged. Finally the verified, unredacted WebP Frames of the Project's own windows are sampled evenly by capture time up to `[jev] max_frames` into `JevEngine`'s input; a failed bundle carries none and Jev never runs on Red.

### Submission Eligibility errors (Step 5a, `docs/adr/0002`)

`POST /v1/bundles` (upload start) refuses an ineligible Project before any blob is written. The Project, or one merged into it by alias, must have a Linked Repo whose stored visibility check is public and no older than `[github] check_staleness_sec` (default 900); an older check is redone live with the installation token and stored (`linked_repos.repo_private`, `checked_at_ms`; `sync` refreshes them). Ineligible is never a Triage colour.

| Code | Status | Meaning |
|---|---|---|
| `not_linked` | 422 | The Project has no Linked Repo. |
| `repo_not_public` | 422 | The Linked Repo is private. |
| `github_unavailable` | 502 at start, 503 with `Retry-After` at `complete` | GitHub could not answer (or a `github_rate_limited` / `github_not_configured` variant). The check fails closed: never a silent pass. At `complete` the bundle stays `pending`. |

`POST /v1/bundles/{id}/complete` always re-asks GitHub (the stored check is not trusted there) and refuses `repo_not_public` when the repo has since gone private. A later `sync` that finds the repo private after a submission was accepted stamps `bundles.repo_visibility_changed_at_ms` and sets `flags.repo_visibility_changed = true` on the submission's audit row: a reviewer flag only. Nothing is revoked, the Triage colour and pins are unchanged, and the owner never sees it. The daemon `submit` command prints the codes as readable messages.

### Post-Anchor submission allowance (Step 6)

After deterministic verification passes, `POST /v1/bundles/{id}/complete` counts signed 120-second Sealed Windows after the device's newest matching Anchor. Each window counts once across all Projects and Successor Chains. Idle gaps consume no allowance. Set the maximum with `[anchor_policy] max_unanchored_tail_windows` (default 5, with 0 requiring a fully anchored bundle).

A nonempty tail within the limit contributes Yellow `unanchored_tail` and a reviewer pin. A larger tail returns HTTP 409 `unanchored_tail_too_large` and leaves the upload pending without Triage, a submission audit or a Jev charge. Existing verification failures still take precedence. To recover, reconnect and leave the daemon running to sync its backlog. Open Review & Redact, review the Frames, export a fresh bundle, then submit. Committed Redactions carry over to the fresh export.

### Audit report and Anomaly Pins (Step 5a)

At `complete` the server stores one `submission_audits` row per bundle, in the same transaction as its Triage decision (`bundle_id`, `pins` JSONB, `flags` JSONB, `created_at_ms`). It is a pure function of the anonymized `TriageInput`, the engine's `Triage` and the `[heuristic]` thresholds; unsigned Timeline Marks never reach it (ADR 0005). Never shown to the owner. A Green submission with nothing to flag stores `pins: []`.

An Anomaly Pin (`traction-core::audit::AnomalyPin`, canonical lower-snake JSON):

```text
{ "kind": "chain_failure" | "redacted_share" | "impossible_offline_cloud_session"
        | "synthetic_hid" | "zero_change_stretch" | "static_frames" | "frame_check_failed" | "engine_reason",
  "start_ms": u64, "end_ms": u64 (exclusive; 0..0 when the bundle has no minutes),
  "severity": "info" | "yellow" | "red",
  "reason_code": "<stable code>",
  "minutes": u32,
  "magnitude": u64 (optional; ranking weight, integer only) }
```

`kind` and `severity` are closed enums; `reason_code` is a stable string (a `decision::reasons` constant or a verification failure code). There is no free-text slot, so a pin cannot carry a prompt, path, window title or commit message. Ranking (`rank_pins`): severity (highest first), then magnitude (largest first, absent is zero), then earliest start, then kind and reason code for a total order.

| Pin | Source | Severity | Per |
|---|---|---|---|
| `chain_failure` | verification failure code (`anchor_missing`, `anchor_mismatch`, `rows_mismatch`, `tip_mismatch`, ...) | red | the failure (the only pin; Red before any engine runs) |
| `redacted_share` | `% redacted` (user Redactions only; Expired Frames counted apart) at or above `[heuristic] redacted_yellow_pct` | yellow, never red | submission |
| `impossible_offline_cloud_session` | server `offline_buffered` AND signed `agent_cloud_sec > 0` | yellow when the Project's offline share of `agent_cloud_sec` is at or above `impossible_offline_share`, else info; never red | run of minutes (magnitude: cloud seconds) |
| `synthetic_hid` | signed `injected_hid_detected` minutes | red or yellow by `red_injected_share` of the injected minutes' signed time (an injected minute credits no Human Active Time, so its whole `human + agent` time counts) | run of minutes |
| `zero_change_stretch` | signed `file_mutations`, `commits_human`, `commits_agent` vs `human_active_sec`, `agent_compute_sec` | yellow | stretch of at least `zero_change_stretch_minutes` (magnitude: minutes) |
| `static_frames` | decoded verified Frame pixels, in memory only (`frame_static`): near-uniform images (luma stddev at or below `static_frame_max_luma_stddev`) and repeats of an earlier Frame's pixels or `frame_hash` | yellow | static Frames at or above `static_frame_share` of at least `static_frame_min_frames` checked Frames (magnitude: static Frames). Yellow only; a flat idle desktop can trip it. The check samples at most `static_frame_max_checked` Frames evenly and stops at `static_frame_pixel_budget` decoded pixels, so the share is over the Frames actually checked |
| `frame_check_failed` | the static Frame check (`frame_static`) did not run to completion: its blocking task panicked or was cancelled, or a hash-verified Frame would not decode (undecodable, animated or oversize); skips for the sample or pixel budget never raise it | yellow | `FrameStatic.check_failed` or `undecodable_frames > 0` (magnitude: undecodable Frames). Yellow only, never Red on its own: a Frame the check cannot see must not read as a clean one |
| `engine_reason` | a reason with no stretch of its own: `clock_skew`, `key_discontinuity`, `late_anchor`, `frame_timing_mismatch` (info below its share), `multi_device_overlap`, `self_built`, `low_credit_ratio`, `unanchored_tail`, and Jev rubric results, Frame hints, `frame_skip_share` and `engine_error` | by the individual reason, with Jev Frame hints at info | submission |

**`HeuristicEngine` (`heuristic/3`).** Pure function of `TriageInput`, zero network. Buffering is informational. Offline cloud triage uses signed cloud seconds. A signed injection flag sets a Yellow floor, and Red still uses the injected seconds share. Reason codes: `zero_change_stretch` (Yellow), `impossible_offline_cloud_session` (Yellow), `redacted_share` (Yellow), `repo_visibility_changed` (flag only, never changes the colour). `long_run_without_marks` is retired (`docs/adr/0008`). `JevEngine` can escalate and is skipped when Red. Its window rubrics receive signed change counts when available. Timeline Marks appear only as unsigned reviewer context.

**`[heuristic]` thresholds** (server config, never the core Ruleset): `zero_change_stretch_minutes` (default 30, must be positive), `redacted_yellow_pct` (25.0, in (0, 100]), `impossible_offline_share` (0.10, in (0, 1]), `static_frame_share` (0.50, in (0, 1]), `static_frame_min_frames` (4, positive), `static_frame_max_luma_stddev` (2.0, in 0..=64), `static_frame_max_checked` (64, positive), `static_frame_pixel_budget` (128000000, positive), alongside the existing `red_injected_share`, `red_late_share`, `multi_device_overlap_share`, `yellow_credit_ratio` and `frame_timing_mismatch_share`. Unknown keys are refused, so a stale `long_run_*` key is a config error. `[github] check_staleness_sec` (900) bounds how old a stored visibility check may be at upload start.


The reviewer timeline uses the verified Work Buckets and Activity Rollups saved at completion. The submitted claim uses the merged Human Active Time and signed Agent Compute Time, capped at 60 seconds for each minute. The view reports the full timeline extent and serves pages covering at most seven days. The Frame index contains only Frames from windows exclusive to the submitted Project. Before returning pixels, the Frame route checks the accepted archive's SHA-256 digest, the Frame's salted hash, and whether it decodes within the server's WebP limits.

Verdict exports use the GitHub repository identity checked at completion, including links resolved through aliases. The server includes a URL only after confirming that GitHub still reports that repository as public.
