# Step 1d-ii: OpenCode Adapter (V1/V2 plugin + read-only DB poller + unified live coverage)

Status: done (Step 1d Exit Gate signed off; evidence: CI run 47261221880, 8/8 jobs green on Windows, macOS and Linux)

Source: `.scratch/step-1d/notes.md` (facts "1d-ii grill", decisions D7, D8, D9, D10, D17, D20–D30; D18 and D19 are
superseded by D20 and D25), `docs/roadmap.md` (Step 1d), `docs/steps.md` (Step 1, Build item 4 "OpenCode" and the
Exit Gate), `docs/protocol.md` sections 1 and 2 ("`FILE_MUTATION` attribution windows", "Hook coverage", "Codex
rollout mapping"), `docs/criteria.md`, and the AGENTS.md invariants "OpenCode Plugin", "Zero Raw Content
Persistence", "Zero LLM Trust Boundary", "`FILE_MUTATION` Attribution" and "Local Ingestion Bus Hardening".

Gate items this sub-step owns (from the Step 1 Exit Gate):

- [x] Integration tests verify normalized event ingestion across realistic Claude Code, OpenCode and Codex fixtures
  (real Harness runs, synthetic prompts, throwaway repo) with zero duplicate events and zero raw prompt text in
  SQLite. This closes the cross-Harness "all 3 fixture sets" check left open by 1d-i.
- [x] Stopping the daemon does not block or error out OpenCode (15 ms plugin timeout).
- [x] `/stop-track` halts recording for OpenCode sessions (V1 and V2).
- [x] (OpenCode half) Restarting the daemon resumes the DB poller from its saved cursor with zero lost and zero
  duplicate events.

Gate evidence plan:

- 3-OS CI runs every automated test below against committed fixtures, plus `pnpm test && pnpm typecheck` for the
  plugin package. No CI job calls a model API or installs OpenCode.
- Fixtures are captured locally with the user's own OpenCode login on the cheapest model, against OpenCode
  `1.19.6` (V1) and `2.4.3` (V2) installed into temp prefixes, and pass a scrubber `--check`.

## Problem Statement

After 1d-i, Claude Code and Codex users are tracked, but OpenCode users are invisible. Every edit OpenCode makes is
credited to the teen as Manual Work, because no OpenCode session ever opens an Attribution Window. Their AI use
disappears from the record, which is exactly the undeclared-AI failure `criteria.md` calls out.

OpenCode is two incompatible products under one binary name:

- **V1** (`opencode-ai`, 1.19.x) loads plugins that return a hooks object. No hook can cleanly block a prompt; a
  throwing hook aborts the command with a generic "Unexpected server error". `permission.ask` is never called.
- **V2** (`@opencode/cli`, 2.x) loads only `export default { id, setup(ctx) }` plugins with a typed `ctx` API
  (session/tool/permission hooks, an event stream, plugin-defined commands). V1 plugins fail to load there.
- Both write `opencode.db` at the same path, with different table sets (`session`/`message`/`part` vs
  `session_v2`/`session_message`/`session_part`), and V2 migrates V1 history into its own tables.

A plugin can be absent (never installed, failed to load, OpenCode started before the daemon), so a passive fallback
is needed. It must never lock or write OpenCode's database, must not poll while OpenCode is not running, and must not
store the same turn twice when the plugin was also live. A stopped daemon must never slow OpenCode down, and
`/stop-track` must pause tracking without sending anything to the model.

## Solution

- **One plugin file for both majors.** `traction-daemon install opencode` drops a single zero-dependency
  `traction.ts` into the user's OpenCode `plugins/` folder. Its default export carries both a V1 `server` function and
  a V2 `setup` function, so it needs no version detection. It sends small, allowlisted, fire-and-forget JSON posts
  (15 ms timeout) to a new bus route `/v1/hooks/opencode`. Only prompt hooks carry text (the prompt), which the daemon
  reduces to metrics in memory and drops. Tool input and output never leave OpenCode.
- **The daemon maps these posts** to content-free Traction Events with `attribution_source: harness_plugin`. Turns
  and tool calls open exact Attribution Windows, so OpenCode's edits stop being credited as Manual Work.
- **`/stop-track` and `/resume-track` work on both majors.** On V2 they are plugin-defined commands whose code only
  forwards the pause, so they never reach the model. On V1 they are command files whose `command.execute.before`
  forwards the pause, shows a toast where a TUI exists, and throws. The throw aborts the command before any model
  call or user message.
- **A read-only DB poller is the fallback.** It wakes on `opencode.db` WAL changes, checks for a live `opencode`
  process, then opens the DB with `mode=ro` and `query_only`. It reads whichever of the V1/V2 table sets exist, each
  from its own cursor, and emits `attribution_source: harness_db_poll` events.
- **One "live coverage" rule (renamed from "hook coverage")** treats plugin posts like Claude hooks and poller rows
  like tailed records. Turns the plugin already reported are never stored twice, and a gap while the plugin was absent
  is filled from the DB.
- **One cross-Harness gate test** replays all three fixture sets through one daemon. It proves zero duplicates and
  zero raw text.

## User Stories

1. As a teen using OpenCode, I want my turns tracked after a one-time `traction-daemon install opencode`, so that tracking is passive afterwards.
2. As a teen on OpenCode 1.19.x, I want the same plugin to work, so that I don't have to upgrade.
3. As a teen who upgrades OpenCode from 1.x to 2.x, I want tracking to keep working without reinstalling, so that the upgrade can't silently stop it.
4. As a teen, I want edits OpenCode makes during a turn or tool call attributed to that OpenCode session, so that they aren't credited to me as Manual Work.
5. As a teen, I want my own hand edits between OpenCode turns to stay Manual Work, so that my real coding is credited to me.
6. As a teen, I want every OpenCode tool call recorded as `TOOL_PRE`/`TOOL_POST` with only its tool name, so that reviewers see the shape of the work without its content.
7. As a teen whose OpenCode tool call errored, I want it recorded as `TOOL_FAIL`, so that my debugging loops count as friction.
8. As a teen, I want an interrupted OpenCode turn recorded as `TURN_END{aborted}` and a failed one as `STOP_FAILURE`, so that windows and Agent Compute timers close at the right moment.
9. As a teen, I want my OpenCode prompts' length, stack-trace flag and repo symbol hits recorded, so that specific prompts earn struggle credit like Claude and Codex prompts.
10. As a teen, I want OpenCode permission prompts recorded as `PERMISSION_REQUEST` (V2), so that reviewers see when I was asked to approve something.
11. As a teen using OpenCode subagents, I want child sessions linked to their parent through `parent_orchestrator_id`, so that one task isn't read as unrelated sessions.
12. As a teen running OpenCode against a local model (`ollama`, `lmstudio`), I want my events marked `local_model`, so that offline work is tracked fully and not flagged.
13. As a teen, I want `/stop-track` to pause tracking for my OpenCode session without sending anything to the model, so that pausing costs nothing and leaks nothing.
14. As a teen, I want `/resume-track` to resume tracking the same way, so that I control my own session.
15. As a teen in the OpenCode TUI on 1.19.x, I want a toast that says tracking paused (or that Traction was busy), so that I know the command worked even though OpenCode shows an error.
16. As a teen running `opencode run` headless on 1.19.x, I want `/stop-track` still to block the model call even with no TUI to show a toast, so that headless use is safe too.
17. As a teen without the plugin loaded, I want `/stop-track` to answer harmlessly rather than pass a real instruction to the model, so that a broken install never does anything surprising.
18. As a teen whose daemon is stopped, I want OpenCode to behave exactly as without Traction (at most 15 ms per hook, no errors), so that Traction can never slow down or break my agent.
19. As a privacy-conscious user, I want the plugin to send only ids, tool names, statuses, exit codes, cwd, model ids and (for prompts only) the prompt text, never tool input or output, so that installing Traction exposes nothing.
20. As a privacy-conscious user, I want no prompt text, model output, tool input or output ever written to SQLite or the daemon log, so that the database holds metadata only.
21. As a teen who started OpenCode before the daemon, or whose plugin failed to load, I want my turns read from OpenCode's database instead, so that coverage doesn't silently drop.
22. As a teen, I want a turn reported by both the plugin and the database stored once, so that my hours aren't inflated.
23. As a teen who stops the daemon, keeps working in OpenCode, then restarts it, I want the missed turns read from the database on restart with nothing lost or duplicated, so that daemon restarts are harmless.
24. As a teen with months of OpenCode history, I want the first daemon start to skip it, so that Traction never backfills time it didn't observe live.
25. As a teen whose OpenCode 2.x migrates my 1.x history into new tables while the daemon runs, I want none of that migrated history counted, so that an upgrade can't inflate my hours.
26. As a user on a 10-year-old laptop, I want the poller to do nothing while OpenCode isn't running or isn't writing, so that idle CPU stays under 1%.
27. As a user, I want the poller never to lock, write or migrate `opencode.db`, so that Traction can't corrupt OpenCode's state or block it.
28. As a user who sets `OPENCODE_DB` or `XDG_DATA_HOME`, I want the poller to find my database, so that custom layouts are tracked.
29. As a user with `OPENCODE_DB=:memory:`, I want the poller simply off, so that nothing errors.
30. As a user without OpenCode installed, I want the poller to wait cheaply for the database folder to appear, so that installing OpenCode later just works.
31. As a user re-running `traction-daemon install opencode`, I want it to be idempotent and never touch my own `plugin`/`plugins` settings, so that my config is safe.
32. As a user whose `opencode` isn't on PATH or whose version is unusual, I want the installer to warn but still install, so that I can fix the PATH later.
33. As a user who registered Traction another way, I want the installer to warn me about the duplicate registration, so that I don't double-report.
34. As a security reviewer, I want the bus to reject plugin posts without the bearer token, with a foreign `Origin`, or with a wrong `Host`, like every other route, so that a web page can't forge OpenCode events.
35. As a reviewer, I want OpenCode sessions on the timeline with `harness_id: opencode`, their turns, tools and pauses, so that I can tell agent work from human work.
36. As a developer, I want a fixture script that captures real `opencode run` traffic (plugin posts and DB rows) for 1.19.6 and 2.4.3 in temp homes with synthetic prompts, so that fixtures never come from anyone's real work.
37. As a developer, I want a CI-safe `--check` mode that fails on any home path, username, hostname, token or account id in committed fixtures, so that nothing private lands in the repo.
38. As a developer, I want the plugin package tested and type-checked with `pnpm test && pnpm typecheck` on all 3 OSes, so that a broken plugin never ships.
39. As a maintainer, I want the OpenCode mapping, the V1/V2 versions it was checked against and the live-coverage rule documented in `docs/protocol.md`, so that the wire behaviour is defined in one place.
40. As a maintainer, I want the three hooks `steps.md` lists but v1 deliberately skips recorded as a deviation, so that the gap is visible, not silent.

## Implementation Decisions

**Plugin package (`@traction/opencode-plugin`).**

- One source file, written in TypeScript with erasable syntax only, loaded as `.ts` by both majors (both run under
  Bun and discover `plugins/*.ts`). No runtime dependencies. Dev dependencies are limited to `typescript` and
  `@types/node`. Tests use Node's built-in test runner with type stripping.
- Default export `{ id: "traction", server, setup }`. V1's loader takes `server(input)` and returns a hooks object;
  V2's schema takes `setup(ctx)` and ignores `server`. The fixture runs must prove both majors load the file (D20);
  if either refuses it, fall back to two files picked by `opencode --version` (D18), and note it in the spec.
- **Transport.** It posts to `http://127.0.0.1:<port>/v1/hooks/opencode`, port 41937 unless `TRACTION_PORT` is set,
  with `Authorization: Bearer $TRACTION_TOKEN`. Each post is fire-and-forget, gets `AbortSignal.timeout(15)`, and
  swallows every error. No post is awaited by a hook, except the V1 pause, which awaits within the same 15 ms budget.
  With no token in the environment, the plugin does nothing.
- **Allowlist (D24).** It sends only the fields listed below. Tool `input`/`args`/`output`/`result`/`error` text, part
  text other than the user prompt, system prompts, messages and diffs are never read into the payload.

  | Field | Meaning |
  |---|---|
  | `major` | `1` or `2` |
  | `kind` | the mapped kind: `session_start`, `prompt`, `tool_pre`, `tool_post`, `tool_fail`, `permission`, `turn_end`, `turn_abort`, `stop_failure`, `session_end`, `pause`, `resume` |
  | `session_id`, `parent_session_id`, `message_id`, `call_id` | ids |
  | `tool` | tool name |
  | `exit_code` | integer, only when present as a number in tool metadata |
  | `cwd` | the session or plugin directory |
  | `model_id`, `provider_id` | model identifiers |
  | `prompt` | prompt text, `prompt` kind only |
  | `ts` | the plugin's `Date.now()` |

- **V2 map (D22).**

  | V2 source | `kind` |
  |---|---|
  | `session.hook("prompt")` | `prompt` |
  | `tool.hook("execute.before")` | `tool_pre` |
  | `tool.hook("execute.after")` | `tool_post`, or `tool_fail` when `status: error` |
  | `permission.hook("evaluate")` with `effect: ask` | `permission` |
  | `session.created` event (child sessions carry the parent id) | `session_start` |
  | `session.execution.succeeded` / `.interrupted` / `.failed` events | `turn_end` / `turn_abort` / `stop_failure` |
  | `session.deleted` event | `session_end` |

  The event stream comes from `ctx.event.subscribe()`, consumed in a background loop the plugin cleans up on dispose.
  `/stop-track` and `/resume-track` are registered with `ctx.command.transform`, and their `execute` only posts
  `pause`/`resume`.
- **V1 map (D23).**

  | V1 source | `kind` |
  |---|---|
  | `chat.message` (user text parts joined in memory) | `prompt` |
  | `tool.execute.before` | `tool_pre` |
  | `tool.execute.after` | `tool_post` |
  | `event` hook: tool part in `error` state | `tool_fail` |
  | `event` hook: `session.created` | `session_start` |
  | `event` hook: `session.idle` | `turn_end` |
  | `event` hook: `session.error` | `stop_failure`, or `turn_abort` for an abort error |
  | `event` hook: `session.deleted` | `session_end` |

  `command.execute.before` handles `stop-track`/`resume-track` (see Session Pause). Not hooked:
  `permission.ask`, `experimental.chat.messages.transform`, `experimental.text.complete`.

**Daemon route `/v1/hooks/opencode` (D7, D24).**

- Same pipeline and checks as `/v1/hooks/claude-code`:
  - Host, Origin, bearer token, body cap;
  - allowlisted deserialisation that ignores unknown fields;
  - prompt reduced to `TextMetrics` (`prompt_char_len`, `has_stacktrace`, `repo_symbol_hits`) inside the
    deserializer;
  - at most one Traction Event per post, queued without waiting;
  - always `200 {}` unless it is a pause.
- Events carry `harness_id: opencode`, `attribution_source: harness_plugin` and `timestamp_ms` = daemon receive time.
  `network_class` follows the D17 local-provider rule (`ollama`, `lmstudio` and OpenCode's built-in local provider ids
  → `local_model`).
- **Event IDs:** for tools, `(opencode, session_id, call_id, phase)`; for prompts, `(opencode, session_id,
  message_id, "prompt")` when a message id exists; fresh otherwise. They are chosen so the poller derives the *same*
  id for the same fact where both see it.
- A `pause`/`resume` post applies Session Pause for `(opencode, session_id)` exactly as the Claude path does and
  answers `200 {"paused":true}` / `{"resumed":true}`, or `503` when the Router is busy, so the V1 plugin can pick its
  toast.

**Session Pause (D25).**

- **V1.** The installer writes `stop-track.md` and `resume-track.md` into the OpenCode `command/` folder. Their body
  is a harmless line ("Traction isn't running; tracking was not paused.") for when the plugin is not loaded.
  `command.execute.before` for those two commands:
  1. awaits the pause post (15 ms budget);
  2. calls `client.tui.showToast` inside `try/catch` with "Traction tracking paused for this session." (or "resumed"),
     or "Traction is busy or not running and did not change tracking." when the post failed;
  3. **always throws**, so the command aborts before `prompt()`: no model call, no user message stored. A headless
     run with no TUI still throws because the toast failure is swallowed.
- **V2.** Plugin commands only; no files, no throw, no model call.
- The poller applies no pause of its own (D19's rule is dropped). Pause spans keyed by `(opencode, session_id)` drop
  poller rows in a paused span as they already do for tailed records.

**Live coverage (D8, renamed from "hook coverage").**

- The existing coverage mechanism generalises from `harness_hook` to "live" sources (`harness_hook` and
  `harness_plugin`). Its partner widens from `harness_log` to "tailed" sources (`harness_log` and `harness_db_poll`).
  The per-run `first_live_ms` span rule, `HOOK_COVERAGE_SKEW` and the stored per-run rows are unchanged; only the
  source predicates widen. Existing rows keep working, so no migration is needed unless a column is renamed (prefer
  not renaming columns).
- The Router's "one `SESSION_START` per session" rule applies to poller sessions too.

**DB poller (D9, D10, D26, D27, D28).**

- **Path.** `$OPENCODE_DB` (absolute, or relative to the data dir; `:memory:` turns the poller off), else
  `<$XDG_DATA_HOME or ~/.local/share>/opencode/opencode.db` on all three OSes. It is a daemon config option shaped
  like the Codex one (`None` turns it off). Channel databases are a documented v1 gap.
- **Wake and liveness.** A file watcher on the DB's folder (or its nearest existing ancestor until it exists) reacts
  to changes of `opencode.db` / `-wal`. On a wake it checks once for a live process named `opencode` / `opencode.exe`
  (name only; any V2 background server name confirmed by the fixture capture is added), then queries. No
  notifications means no checks and no queries. Queries are at least 2 s apart, coalescing wakes.
- **Opening.** Each query opens the DB `mode=ro` with `PRAGMA query_only = ON`, reads, and closes. It never writes,
  migrates, checkpoints or holds a long transaction, and never touches any other OpenCode file.
- **Two table sets with independent cursors.** On each query it reads `sqlite_master` for the V1 set
  (`session`/`message`/`part`) and the V2 set (`session_v2`/`session_message`/`session_part`). Each set present gets
  its own cursor. Cursor rules:
  - **Seed at start.** When the poller starts and the DB exists, every set without a stored cursor is seeded at once
    (one read of `max(time_updated)`, no liveness gate): cursor = max + 1, or the poller's start time if the set is
    empty. The first session after install is therefore read; only rows already there are history.
  - **Later appearance.** A DB created after the daemon started: a set first seen later starts at the poller's start
    time and is read from there. Only a set appearing in a DB where another set was already seeded (the V1 to V2
    migration) is first seen at `max(max(time_updated) + 1, now)` and nothing of it is read, so migrated history is
    never backfilled.
  - **Lookback.** Reads use `time_updated >= cursor - 3 s` (never below the set's seed point); ids already handed over
    are remembered for that window and dropped before the Router, so a row committed late with a slightly older
    timestamp is still read once. A V1 user message with no text part yet is held (cursor kept at or before it) until
    its text lands or it is older than the grace period, then emitted with null metrics.
  - **Paging.** Each table is read in pages of 512 rows ordered by `(time_updated, key)`; a page never ends inside one
    millisecond. Memory is bounded by a page.
  - A wake answered from a fresh "not running" scan schedules one trailing rescan when the answer expires.
  The cursor is persisted per batch through the single writer (new migration; shipped migrations are never edited).
- **Mapping** (`attribution_source: harness_db_poll`, `timestamp_ms` = the row's own time):

  | Row | Traction Event |
  |---|---|
  | session (V1 `session` / V2 `session_v2`) | synthesized `SESSION_START` with `cwd` = directory and `parent_orchestrator_id` from the parent id |
  | user message | `PROMPT_SUBMIT`, metrics computed in memory from its text parts and dropped |
  | tool part `running` | `TOOL_PRE` |
  | tool part `completed` / `error` | `TOOL_POST` / `TOOL_FAIL` |
  | finished assistant message | `TURN_END{completed}` |
  | aborted assistant message | `TURN_END{aborted}` |
  | errored assistant message | `STOP_FAILURE` |
  | V1 `pending` and V2 `streaming` tool states, text and reasoning parts | nothing |

  The exact JSON paths per major are pinned by the captured fixtures. `event_id`s are record-derived: V1 from
  `(part.id, status)` / `message.id`, V2 from `(message_id, ordinal, status)` / message id, normalised so that a tool
  call yields the same `(session_id, call_id, phase)` id the plugin route produces wherever the call id is available.
- Malformed rows are skipped and logged by reason code only. No row content ever reaches a log.

**Installer `traction-daemon install opencode [--config-dir <dir>] [--opencode-program <path>]` (D21).**

- Config dir: `--config-dir`, else `<$XDG_CONFIG_HOME or ~/.config>/opencode` on all three OSes.
- It writes the plugin file into `plugins/traction.ts` (embedded in the daemon binary at build time, so the two can't
  drift) and the two V1 command files into `command/`. Each file is overwritten idempotently and only when it carries
  the Traction marker.
- It never edits `opencode.json`/`opencode.jsonc`.
- It sets `TRACTION_TOKEN` in the user's environment the same way the Claude installer does, reusing that code.
- It warns but still installs when:
  - `opencode --version` fails or is missing;
  - the major isn't 1 or 2;
  - another Traction registration exists: a `plugin`/`plugins` entry naming traction, or another file in the plugins
    folders containing the Traction plugin id.

**Docs.**

- `docs/protocol.md`:
  - rename "Hook coverage" to "Live coverage" with the widened source predicates;
  - add an "OpenCode mapping" subsection with the plugin payload allowlist, the V1/V2 plugin and poller tables, the
    versions checked (1.19.6 = anomalyco/opencode `v1.19.6`, 2.4.3 = `dev` @a092283), the pause behaviour and the
    spike result;
  - add the route to section 1.
- `docs/steps.md`: OpenCode bullet updated, with the three skipped hooks recorded as a deviation (D23). The gate boxes
  are ticked only after the 3-OS CI run.

## Testing Decisions

- **What makes a good test.** It drives external behaviour only: HTTP posts to a real in-process daemon, real SQLite
  files built from captured DDL and rows, and stored rows read back from the daemon's SQLite. No test asserts on
  internal structs. Fixtures are real captures with placeholders swapped for temp paths. Nothing stubs the bus, Router,
  writer, watcher, SQLite or ID derivation.
- **Seam A (main): the in-process daemon.** Prior art is the Claude hooks, coverage and pause tests, and the Codex
  rollout tests, with their shared test daemon and poll-until helpers.
  - **Plugin route.** Each captured V1 and V2 scenario's post stream maps to the exact event sequence. Also: bus
    hardening (no token / foreign Origin / bad Host refused); pause and resume replies and their effect; zero raw text
    (no fixture prompt substring in any table or the log); and attribution (a `FILE_MUTATION` inside a tool window
    carries the session, one after `TURN_END` + `WINDOW_CLOSE_GRACE` is Manual Work).
  - **Poller.** Each scenario's captured DB maps to the exact event sequence. Also:
    - first-ever start skips history;
    - a V2 table set appearing later (a migration copied into the same DB) is not backfilled, while the V1 set keeps
      its cursor;
    - restart resume with zero lost and zero duplicate rows;
    - same-millisecond rows are never skipped;
    - `OPENCODE_DB` and `:memory:`;
    - no query runs when no `opencode` process is alive (the test controls this with a real child process named
      `opencode`);
    - the DB is never written: its bytes and mtime are unchanged, and a concurrent writer is never blocked.
  - **Live coverage.** The same session reported by plugin posts and DB rows stores each fact once. Rows from a span
    where the plugin was absent (daemon down, then up) are filled from the DB. Existing Claude coverage tests pass
    unchanged.
  - **Gate test.** Claude, Codex and OpenCode fixtures are replayed through one daemon with every source live. It
    asserts unique `event_id`s, the expected per-Harness counts, and zero raw text across all tables and the log.
- **Seam B: the plugin package.** `node --test` against a real loopback HTTP server:
  - both default-export shapes;
  - each hook/event emits exactly the allowlisted payload, with no tool input or output fields even when present in
    the input;
  - with the server stopped or slow, every hook returns within the 15 ms budget plus scheduling slack and never
    throws, except the V1 pause path;
  - the V1 pause throws whether or not `client.tui.showToast` exists or throws;
  - the V2 commands post without calling `session.prompt`;
  - no token means no request.

  `pnpm typecheck` runs `tsc --noEmit` against hand-written minimal ambient types for the V1/V2 surfaces actually
  used. No OpenCode packages are installed.
- **Seam C: installer.** Prior art is the Claude installer tests: temp config dir, idempotent re-run, non-Traction
  files untouched, `opencode.json` untouched, duplicate-registration warning, missing-`opencode` warning, and the
  embedded plugin bytes equal the package source.
- **Fixture script.** Python unittest for the scrubber and `--check`, and `--check` over the committed fixtures in
  CI (prior art: the Claude and Codex fixture script tests).
- Everything runs in the 3-OS CI matrix under `cargo test --workspace` (fmt and clippy `-D warnings` clean), plus a
  pnpm job for the plugin on all 3 OSes.

## Out of Scope

- OpenCode channel databases (`opencode-<channel>.db`) and user-defined localhost providers as `local_model`
  (documented gaps).
- V1 `PERMISSION_REQUEST` (`permission.ask` has no call site in 1.19.6).
- `experimental.chat.messages.transform`, `experimental.text.complete`, V2 `http.*`/`ws.*`/`context` hooks.
- Editing `opencode.json(c)` or publishing the plugin to npm.
- A poller-side pause rule.
- Tray, auto-start and idle RSS/CPU (1e). T3 Code, Cursor, WakaTime (Step 6).

## Further Notes

- The dual-export file (D20) is verified only by the fixture capture. If V2 rejects it, the fallback is D18. The
  ticket that captures fixtures must record which happened in this spec and `notes.md`.
- The fixture capture also confirms the V2 background server's process name (D28) and the exact V1/V2 JSON paths the
  poller reads. Where a captured shape contradicts this spec, the capture wins, and the change is noted here.
- V1 shows "Unexpected server error (ref …)" after the pause throw. That is expected and documented; the toast is
  the user-facing confirmation.
- Spike evidence for D25: `opencode run --command stop-track` with a throwing `command.execute.before` on 1.19.6
  exited 1 with 1 session and 0 messages in a temp DB.
- **Fixture capture outcome (ticket 03; details in `notes.md`, "1d-ii fixture capture findings").** D20 holds: the one
  dual-export file loaded on 1.19.6 and 2.4.3. On 2.4.3 a `command/stop-track.md` file wins over the plugin's own
  `/stop-track`, so the installer writes the command files only for major 1 (or an unreadable version) and removes
  Traction-marked ones otherwise; the plugin's V2 commands then pause with one `pause` post, no model call and no stored
  user message (`--check` asserts this on both majors). D28: V1 process `opencode`; V2 `opencode` + `opencode.exe`
  (+ `opencode-pty` during shell tools). Plugin fixes: V2 command `execute` is async (2.4.3 chains `.then`), and V2
  prompts announce unseen sessions with a synthetic `session_start` (2.4.3 sends plugins no `session.created`). V2 prompt
  posts carry no `model_id`/`provider_id`. V2 has no headless slash command in `opencode run`; the fixtures use
  `opencode api POST /api/session/<id>/command`.
