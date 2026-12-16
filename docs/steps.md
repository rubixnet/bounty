# Traction — Staged Agent Execution Guide

> **Strict Agent Operating Rules:**
> 1. **One Step (or Sub-Step) Per Session:** Execute **strictly one step at a time**, split into sub-steps (e.g. 1a, 1b) each with its own `.scratch/<step>/spec.md` and tickets so no session exceeds ~150k tokens. Do NOT start Step N+1 until every Exit Gate checkbox in Step N passes automated tests on Windows, macOS, and Linux CI and the human signs off.
> 2. **No Early Frontend:** Do NOT create or touch `apps/web/` (landing page, Hack Club login UI, public profile UI, comparison page) until **Step 6**. Premature UI work hides broken tracking mechanics.
> 3. **No Scope Creep in v1:** Do NOT implement WakaTime compatibility, T3 Code, Cursor, or extra harnesses in Step 1. Nail **Claude Code, OpenCode, and Codex CLI/Desktop** first.
> 4. **Anti-Mocking Rule:** Never stub OS HID/window APIs, harness parsers, or hash verification with `todo!()` or hardcoded `true` values on the host OS. Ship real implementations + deterministic integration tests with realistic harness payloads and red-team fixtures on every step.
> 5. **Zero LLM Trust Boundary:** Never create a `.md` instruction file or MCP tool asking an LLM to self-report activity.

## Target Workspace Layout

```text
./  (repo root = workspace root)
├── Cargo.toml                    # Rust workspace root
├── LICENSE                       # AGPLv3
├── crates/
│   ├── traction-core/            # Shared schemas, canonical JSON, salted hash-chain, struggle math
│   ├── traction-daemon/          # Native daemon, tray, OS HID/window, 3 harness adapters, SQLite WAL, localhost review UI
│   └── traction-server/          # Axum API, Postgres SQLx, R2 presigned URLs, DecisionEngine (Heuristic + Jev)
├── packages/
│   ├── opencode-plugin/          # Zero-dep TS plugin (@traction/opencode-plugin)
│   └── ui/src/design-seam/       # ONLY folder allowed to import @hackclub/* packages (Step 6)
├── apps/
│   └── web/                      # Next.js 16+ (React 19) — DO NOT TOUCH UNTIL STEP 6
└── docs/
    ├── criteria.md
    ├── goal.md
    ├── steps.md
    ├── design-tokens.md
    ├── protocol.md
    └── adr/
```

---

## Step 1: Passive Core Daemon, OS Auto-Start & 3-Harness Event Bus
**Objective:** Build the Rust workspace (`traction-core` + `traction-daemon`) that runs silently (<15 MB RAM, <1% CPU idle) and reliably ingests normalized lifecycle events from **Claude Code**, **OpenCode**, and **Codex CLI/Desktop** with zero manual timers.

### Build
1. **Workspace & Core Schemas (`traction-core`):**
   - Initialize AGPLv3 repo, Rust workspace (pinned via `rust-toolchain.toml`), `docs/protocol.md`, and a GitHub Actions matrix (`windows-latest`, `macos-latest`, `ubuntu-latest`) running fmt, clippy, tests, and the RSS/CPU benchmark on every push.
   - Define the normalized `TractionEvent` struct (raw prompt text, raw tool output, and file contents must **never** exist in this struct; compute prompt specificity metrics in memory and discard raw text immediately):
     ```text
     TractionEvent {
       event_id, timestamp_ms, harness_id, session_id, parent_orchestrator_id?,
       event_type: SESSION_START | PROMPT_SUBMIT | PERMISSION_REQUEST | TOOL_PRE | TOOL_POST | TOOL_FAIL | SUBAGENT_START | SUBAGENT_STOP | CWD_CHANGE | TURN_END | STOP_FAILURE | SESSION_END | FILE_MUTATION,
       end_reason?: completed | aborted,
       cwd, project_id, model_id?, network_class,
       metrics_only: { prompt_char_len, repo_symbol_hits, has_stacktrace, tool_name, exit_code?, diff_lines_delta }
     }
     ```
2. **Daemon Core & Crash-Safe Storage (`traction-daemon`):**
   - Single-instance OS file lock in the data directory so two daemon processes cannot use it concurrently.
   - SQLite in WAL mode behind a dedicated single-writer channel/thread (batched 5s commits + graceful flush on `SIGINT`/`SIGTERM`).
   - Local Ingestion Bus: Unix Domain Socket (macOS/Linux) + loopback HTTP `127.0.0.1:41937` protected by a local per-user bearer token stored with `0600` permissions.
3. **Project Router (every folder, Git or not — see `docs/adr/0001`):**
   - Resolve every active `cwd` to its **Project root**: the Git repo root via `.git` / `--git-common-dir` (collapsing worktrees into one Project) without ever acquiring `.git/index.lock`; otherwise the nearest ancestor containing a project marker (`package.json`, `Cargo.toml`, `pyproject.toml`, `go.mod`, `*.sln`, `.traction-project`, …); otherwise the folder the Harness session started in.
   - Never create Projects for system, cache, or dependency folders (OS dirs, `~` itself, `node_modules`, `target`, `.venv`, `.git`).
   - When a non-Git Project later gets `git init` + a first commit, migrate its Project ID to the repo ID, keeping all history.
   - **Passive manual-coding coverage:** Watch the files of known Projects (recursive OS file notifications, honoring `.gitignore` / `.tractionignore`) and emit metadata-only `FILE_MUTATION` events, so hand-coding with no AI session open is still tracked.
4. **Wire the 3 Initial Harnesses:**
   - **Claude Code:**
     - Installer merges non-blocking HTTP hooks into `~/.claude/settings.json` with `"onFailure": "continue"` and `"timeout": 1` (seconds; token via `allowedEnvVars` header interpolation) for `SessionStart`, `UserPromptSubmit`, `PermissionRequest`, `PreToolUse`, `PostToolUse`, `PostToolUseFailure`, `SubagentStart`, `SubagentStop`, `CwdChanged`, `DirectoryAdded`, `Stop`, `StopFailure`, and `SessionEnd`.
     - `PreToolUse` → `TOOL_PRE` and `PostToolUse`/`PostToolUseFailure` → `TOOL_POST`/`TOOL_FAIL` give every tool call an exact hook window for `FILE_MUTATION` attribution.
     - **DO NOT hook `WorktreeCreate`** (replaces native worktree creation).
     - `UserPromptSubmit` handler matches **only** exact `/stop-track` and `/resume-track` user commands, flips local session pause state, and returns `{ "decision": "block", "reason": "Traction tracking paused for this session." }` without blocking automated turns.
     - Fallback passive inode + byte-offset JSONL tailer on `~/.claude/projects/` (prefer the hook's `transcript_path`) handling partial lines, rotation, async write lag, and daemon restarts. Mapping: prompt → `PROMPT_SUBMIT`, `tool_use`/`tool_result` → `TOOL_PRE`/`TOOL_POST`/`TOOL_FAIL`, `isApiErrorMessage` → `STOP_FAILURE`; no `TURN_END` (ends at the next prompt or `STALE_TURN_TIMEOUT`). Live-covered spans are deduplicated (`docs/protocol.md`, "Live coverage").
   - **OpenCode (`packages/opencode-plugin` + fallback):**
     - Zero-dependency `@traction/opencode-plugin`: one TypeScript file with a dual export (`export default { id: "traction", server, setup }`) that loads on OpenCode 1.x (`server`) and 2.x (`setup`) with no version detection, installed by `traction-daemon install opencode [--config-dir <dir>]` into `<$XDG_CONFIG_HOME or ~/.config>/opencode/plugins/traction.ts` (never editing `opencode.json`'s `"plugin"`/`"plugins"` keys; it warns but still installs when `opencode` is missing, the major is not 1 or 2, or another Traction registration exists). Strict 15ms fire-and-forget timeout; the plugin posts only an allowlist of ids, tool name, exit code, cwd, model/provider ids and prompt text (prompt hooks only) to `POST /v1/hooks/opencode`.
     - V1 hooks: `chat.message`, `tool.execute.before`, `tool.execute.after`, `command.execute.before` and the generic `event` hook (`session.created`/`idle`/`error`/`deleted` and tool-part errors; TUI commands arrive there). V2 `ctx` API: `session.hook("prompt")`, `tool.hook("execute.before"/"execute.after")`, `permission.hook("evaluate")`, `ctx.command.transform` and the `session.*` event stream. V2 table names: `session_v2`, `session_message`, `session_part`.
     - **Deviation recorded (1d-ii):** `permission.ask`, `experimental.chat.messages.transform` and `experimental.text.complete` are deliberately **not** hooked in v1. `permission.ask` has no call site in OpenCode 1.19.6, so a hook would never fire (V2's `permission.hook("evaluate")` covers permission requests); the two `experimental.*` hooks hand the plugin raw message history and generated text, which carry no signal Traction needs and would put raw content in reach of a process the Zero Raw Content Persistence rule says to keep clean.
     - `/stop-track` and `/resume-track`: V1 command files written by the installer, whose `command.execute.before` posts the pause, toasts and throws (no model call); V2 plugin commands. The installer writes the V1 command files only for major 1 or an unreadable version (on V2 a markdown file would shadow the plugin command).
     - Safe read-only SQLite fallback poller on `~/.local/share/opencode/opencode.db` (or `$OPENCODE_DB`; `mode=ro`, `PRAGMA query_only = ON`), reading both table sets (V1 `session`/`message`/`part`, V2 `session_v2`/`session_message`/`session_part`) with one cursor on `time_updated` per set (seeded at start, no backfill of a migrated set, 3 s lookback, 512-row pages), active only while a process named `opencode`/`opencode.exe` is running and woken by file-system notifications. Plugin and poller share event IDs and the one live-coverage rule, so a session seen by both is stored once. Wire behaviour, versions checked (1.19.6 and 2.4.3) and known gaps: `docs/protocol.md`, "OpenCode mapping". CI fixtures for OpenCode 1.19.x and the latest major.
   - **Codex CLI & Codex Desktop:**
     - Primary passive Rust inode + byte-offset tailer on `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*.jsonl` (default `~/.codex`; handles Windows `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`), sharing the tail engine with the Claude transcript tailer. Map `event_msg` `task_started` → `PROMPT_SUBMIT` (held for the typed prompt's metrics), `task_complete` → `TURN_END{completed}`, `turn_aborted` → `TURN_END{aborted}`, either with a non-null `error` → `STOP_FAILURE`, `function_call`/`custom_tool_call` (+ `_output`) → `TOOL_PRE`/`TOOL_POST`/`TOOL_FAIL`; ignore `event_msg` `item_completed` (it duplicates tool calls in paginated history); tolerate `compacted`, `world_state`, `token_usage_record`; distinguish Desktop via `session_meta.originator`; skip subagent (incl. `guardian`) rollouts. Error record confirmed against codex-rs @18cf9ef (`rust-v0.171.0`): Codex persists no `Error` event, only `task_complete.error` / `turn_aborted.error` (`docs/protocol.md`, "Codex rollout mapping").
     - Stale-turn timeout (shared with every Harness, built in Step 1c): any open Attribution Window, a log-tailed turn window or a hook window (an open tool call inside an open turn), stops claiming mutations once its session has sent no event for `STALE_TURN_TIMEOUT` (10 min), so a crashed, `kill -9`ed or unterminated turn or tool call stops claiming manual edits instead of holding until daemon restart.
     - No `notify` wrapper in v1 (raw prompt text in payload; slot may be owned by another tool).
     - **HARD RULE:** Never open, read, or lock `~/.codex/state_5.sqlite` (or any `~/.codex/*.sqlite`).
5. **Instant Privacy Controls & OS Auto-Start:**
   - Native system tray / menu bar (`tray-icon`) with 1-click `Pause 30m / 2h / Resume`, global hotkey, `traction pause` / `traction resume` CLI, and `.tractionignore` directory exclusions.
   - User-space auto-start installer (zero admin/UAC): Windows `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, macOS `~/Library/LaunchAgents/dev.traction.daemon.plist` (**do NOT request macOS Screen Recording permissions in Step 1**), Linux `systemd --user`.
   - **Built in Step 1e:** `traction-daemon install autostart [--tray-program <path>] [--no-load]` and `uninstall autostart [--no-load]`, idempotent, never elevated, never touching visual-proof settings (no Screen Recording prompt; a test scans the module for capture references and checks the written entries for `visual-proof` arguments). Windows: HKCU `...\Run` values `Traction Daemon` and `Traction Tray`, each one quoted absolute path (that shape is the marker). macOS: `~/Library/LaunchAgents/dev.traction.daemon.plist` (`RunAtLoad`, `KeepAlive` on crash only) and `dev.traction.tray.plist` (`LimitLoadToSessionType` `Aqua`), marker key `dev.traction.managed`, loaded with `launchctl bootstrap gui/<uid>`. Linux: `$XDG_CONFIG_HOME/systemd/user/traction-daemon.service` (`Restart=on-failure`, `WantedBy=default.target`, first-line marker comment, `systemctl --user enable --now`) and `$XDG_CONFIG_HOME/autostart/traction-tray.desktop` (`X-Traction-Managed=true`). The tray entry is installed only for the Tray Helper found next to the daemon binary (or `--tray-program`); a foreign entry with the same name makes install refuse and uninstall leave it, with a warning. Tray menu: a status line, Pause 30m, Pause 2h, Pause until Resume, Resume (enabled only while paused), Quit Tray; every Pause/Resume item is disabled while the daemon is offline.

> **Scope deviations recorded in Step 1e (`.scratch/step-1e/spec.md`, `.scratch/step-1e/notes.md`; terms in `GLOSSARY.md`: Device Pause, Tray Helper, Idle Budget):**
> 1. **The Tray Helper is a separate crate outside the workspace.** `crates/traction-tray` is a fourth crate (the layout above lists three) and is in the root `Cargo.toml` `[workspace] exclude`, so the `rust` CI job and every `cargo ... --workspace` call never need GTK, appindicator or xdo headers. Its fmt, clippy, tests and RSS run in the `budget` CI job, which installs `libgtk-3-dev libayatana-appindicator3-dev` (and `xvfb`) on Linux. No `libxdo` is needed.
> 2. **Helper RSS is reported, not gated.** The 15 MB / 1% gate applies to the headless daemon process; the Tray Helper's numbers are published beside it, under `extra` in the budget report.
> 3. **CLI name.** `traction pause` / `traction resume` ship as `traction-daemon pause [30m|2h]`, `resume` and `pause-status`; `traction ...` in these docs means that binary until Step 6 packaging adds the short name.
> 4. **macOS gates `phys_footprint`, not `resident_size`.** The first local macOS run gated `resident_size` at a 17.08 MiB peak, about 12 MiB of it shared system-library pages (dyld shared cache) the process maps but does not own; its own `phys_footprint` was 5.36 MiB. After the stop rule fired, the human decided (2026-12-04) that macOS gates `phys_footprint` and records `resident_size`. Linux gates `VmRSS` (records `RssAnon`); Windows gates `WorkingSetSize` (records `PrivateUsage`, `WorkingSetSize` includes shared DLL pages). The gate is any sample at or above 15 MiB (`15 * 1024 * 1024` bytes) or CPU time at or above 1% of wall time over the window.
> 5. **Device Pause entry writes a synthetic `STOP_FAILURE` per open turn.** The Agent Compute timer ends only inside the `traction-core` rollup, which knows nothing of `device_pause`, and no schema change is allowed, so at pause entry the daemon stores one `STOP_FAILURE` for each open turn, stamped at the pause start with the session's own `attribution_source` and `network_class`. It is indistinguishable from a Harness `STOP_FAILURE`. A turn open only in a previous daemon run gets none and falls back to `STALE_TURN_TIMEOUT`, which can over-count Agent Compute Time across a short pause that spans a daemon restart (`docs/protocol.md`, "Device Pause and open turns").
> 6. **On Linux the tray menu does not refresh when opened.** The appindicator backend emits no open event (muda 0.22 has none and `tray-icon` keeps the GTK menu private; its `ksni` backend is a possible future route). Status refreshes every 30 s and from each Pause/Resume reply only, so a pause made through the CLI can show stale enabled items for up to 30 s; a click still works because its reply corrects the state. On macOS and Windows a click on the icon refreshes (rate limited to 1 s).
>
> **Tray Helper operational notes.** (a) On Windows the helper is a GUI-subsystem program (no console window at login), so its log lines and its one-line second-instance message are not visible; its exit code is the only signal. (b) Under XWayland the X11 hotkey grab can register without error yet never fire, and no `hotkey_unavailable` line is logged; the tray menu still works. Any registration error elsewhere (Wayland, a conflicting shortcut, an unparsable value) logs `hotkey_unavailable` once and the helper carries on. (c) The default hotkey is `Ctrl+Alt+Shift+P` (`Cmd+Opt+Shift+P` on macOS), toggling Pause 30m and Resume. To change it, put a `[tray]` table with `hotkey = "..."` in `<data dir>/config.toml` (default data dir `~/.traction`), in `global-hotkey` syntax such as `ctrl+alt+shift+KeyP`. Only that shape is read: no dotted keys (`tray.hotkey = ...`), no inline tables, no escape sequences, a `"` or `'` quoted string value. The helper takes `--data-dir`, `--port` and `--socket-path` like the daemon, keeps one instance per user through an OS lock on `<data dir>/tray.lock`, and never starts or stops the daemon.

### Exit Gate (Must Pass Before Step 2)
> Tests and CI evidence for every unticked box in Steps 1, 2 and 4: [`docs/gate-ledger.md`](gate-ledger.md). It ticks nothing; the human ticks at sign-off.
- [x] Integration tests verify normalized event ingestion across realistic Claude Code, OpenCode, and Codex rollout fixtures (generated by running the real Harnesses with synthetic prompts on a throwaway repo — never the developer's own transcripts) with zero duplicate events and zero raw prompt text persisted in SQLite. *(Signed off in Step 1d, CI run 47261221880: `tests/gate_all_harnesses.rs::every_source_live_at_once_stores_each_fact_once_and_no_raw_text`, plus `codex_rollouts.rs`, `opencode_plugin.rs`, `opencode_poller.rs` and the `--check` of all three fixture scripts.)*
- [x] Switching across 3 Git repos (including a Git worktree) and 2 non-Git Project folders routes all events to the correct Project IDs without touching `.git/index.lock`; system/dependency folders never become Projects; `git init` on a tracked folder migrates its history. *(Ticked at human sign-off, 2026-12-06, CI run 47615860046 (`step-1e-controls` @ `7195279`, 11/11 jobs green): `Rust` green on all 3 OSes for `routing.rs`, `exclusions.rs`, `registration.rs`, `migration.rs`, `watcher.rs`. Ledger: `docs/gate-ledger.md`.)*
- [x] Hand-editing files in a known Project with no Harness running produces `FILE_MUTATION` events. *(Ticked at human sign-off, 2026-12-06, CI run 47615860046 (`step-1e-controls` @ `7195279`, 11/11 jobs green): `Rust` green on all 3 OSes for `watcher.rs` and `attribution.rs`. Ledger: `docs/gate-ledger.md`.)*
- [x] Stopping the daemon does **not** block or error out Claude Code (`"onFailure": "continue"`) or OpenCode (15ms timeout). *(Signed off in Step 1d, CI run 47261221880: `install_claude_code.rs::every_generated_entry_fails_open`, `::every_entry_request_to_a_stopped_daemon_fails_within_its_timeout`; `packages/opencode-plugin` "server stopped", "server never answers" and "the 15 ms default aborts a never-answering server".)*
- [x] Running `/stop-track` or tray Pause immediately halts recording; restarting the daemon resumes JSONL tailing from saved byte offsets with zero lost events. *(Harness half done in Step 1d, CI run 47261221880: `/stop-track` for Claude Code and OpenCode V1/V2, restart resume for the Claude JSONL and Codex rollout offsets and the OpenCode DB cursor. Stays open for tray Pause (1e).)* *(Tray Pause half built in Step 1e: the Device Pause drops every source (`tests/device_pause.rs`, `tests/pause_routes.rs`, `tests/pause_cli.rs`, tray `tests/daemon_client.rs`); green on all 3 OSes in CI run 47615860046 (`step-1e-controls` @ `7195279`, 11/11 jobs green): daemon, bus and CLI tests in `Rust`, Tray Helper tests in `Idle Budget`. No CI test clicks the real tray icon or presses the real hotkey. Ticked at human sign-off, 2026-12-06. Ledger: `docs/gate-ledger.md`.)*
- [x] Measured idle RSS of the headless daemon process is <15 MB and CPU is <1% on all 3 OSes in CI (spike first: if an in-process tray pushes RSS over budget, move the tray to a separate helper process whose RSS is reported separately and honestly). *(Built in Step 1e as the `budget` CI job (3-OS matrix, release builds of `traction-daemon` and `traction-tray` only) running `traction-budget`: idle means a daemon with a token, one watched Project, presence on, visual proof off and no Harness traffic; 30 s warm-up, then one sample per second for 60 s. Gated figure per OS: Linux `VmRSS`, macOS `phys_footprint` (deviation 4), Windows `WorkingSetSize`; recorded beside it: `RssAnon`, `resident_size`, `PrivateUsage`. Local macOS (aarch64, 16 KiB pages, release build) passes: daemon `phys_footprint` peak 5,980,664 B with `resident_size` 18,382,848 B and CPU 0.077% (ticket 01); with the Tray Helper polling the measured daemon, daemon `phys_footprint` peak 5,849,640 B, `resident_size` 19.42 MB, CPU 0.066%, and the helper `phys_footprint` peak 10,502,888 B, `resident_size` 47.46 MB, CPU 0.13%, reported not gated (ticket 04). CI, CI run 47615860046 (`step-1e-controls` @ `7195279`, 11/11 jobs green), `Idle Budget` green on all 3 OSes, `pass: true` each: Linux daemon `VmRSS` peak 10,633,216 B (10.14 MiB), CPU 0.017%; macOS daemon `phys_footprint` peak 5,539,264 B (5.28 MiB), CPU 0.112%; Windows daemon `WorkingSetSize` peak 12,304,384 B (11.73 MiB), CPU 0.026%; Tray Helper figures reported, not gated, in the ledger. Ticked at human sign-off, 2026-12-06. Ledger: `docs/gate-ledger.md`.)*
- [x] Local ingestion bus rejects missing/wrong bearer tokens, foreign `Host` headers, and foreign `Origin` headers. *(Ticked at human sign-off, 2026-12-06, CI run 47615860046 (`step-1e-controls` @ `7195279`, 11/11 jobs green): `Rust` green on all 3 OSes for `request_checks.rs`, `unix_socket.rs`, `registration.rs`, `bus_policy.rs` and the Device Pause routes in `pause_routes.rs`. Ledger: `docs/gate-ledger.md`.)*

---

## Step 2: OS Presence, Three Clocks & Local Productive-Struggle Heuristics
**Objective:** Separate **Human Active Time** from **Agent Compute Time** and compute deterministic, local-only productive-struggle scores on 60-second buckets.

### Build
1. **Cross-Platform OS Presence & HID Module (`traction-daemon`):**
   - Active foreground App Category from a closed list (`ide`, `terminal`, `browser`, `ai_desktop`, `other`; resolved in memory from a compiled-in table, never storing a window title, URL or raw application identifier) + OS idle timer (`GetLastInputInfo` on Windows, `CGEventSourceSecondsSinceLastEventType` on macOS, X11 + graceful Wayland degradation on Linux without crashing).
   - Hardware input injection detection (`LLKHF_INJECTED` / `LLMHF_INJECTED` on Windows, synthetic `CGEventSource` checks on macOS) and inter-event cadence entropy (detecting robotic mouse jigglers / macros).
2. **Three-Clock 60-Second Bucket Aggregator (`traction-core` + `traction-daemon`):**
   - Compute `human_active_sec`, `agent_compute_sec`, and `idle_autonomous_sec` per 60-second bucket.
   - Enforce the core rule: agent running while human actively tests `localhost`/reviews diffs/edits files = `human_active_sec` ticks; agent running while human is AFK/tabbed out = `agent_compute_sec` only (and `idle_autonomous_sec` after >90s unverified drift).
   - Ensure `STOP_FAILURE` and `SESSION_END` immediately terminate open agent compute intervals so stuck timers never leak hours.
3. **Deterministic Local Struggle Signals (`traction-core` — Zero LLM, Zero PII):**
   - **Prompt Specificity:** Repo symbol/filename index overlap, stack-trace detection, and prompt-to-diff ratio (computed in memory before raw text is discarded).
   - **Verification & Friction Loops:** Correlate `TOOL_FAIL` (`PostToolUseFailure`), optional lightweight shell hook (command category + exit code only—never flags or env vars), and shadow file diff churn/reverts. *(The shell hook is deferred: Step 2 ships without it, and a revert is approximated by Manual Work right after Harness churn because the watcher never reads contents.)*
   - **Personal Comfort-Zone Delta:** Maintain a local rolling 30-day per-user baseline so beginners going 0→1 earn full credit while repetitive boilerplate grinding decays smoothly.

> **Deferrals recorded 2026-11-26:** Step 1 was signed off on Step 1c (Claude Code) alone. Sub-steps 1d (OpenCode plugin and Codex rollout tailer) and 1e (tray, auto-start, idle RSS/CPU) follow Step 2; their Step 1 Exit Gate items stay open and must pass before Step 3. Step 2 is Harness-agnostic and tested with Claude Code-shaped events.

### Exit Gate (Must Pass Before Step 3)
- [x] Automated simulation test: prompting an agent and staying idle for 10 minutes logs `10m Agent Compute / 0m Human Active`. (`traction-core` `tests/rollup.rs::gate_simulation_ten_idle_minutes_is_all_agent_and_mostly_unverified`; daemon `finalizer::tests::the_gate_simulation_is_finalized_once_the_minutes_settle`.)
- [x] Automated simulation test: active error → edit → test-fail → edit → test-pass cycle scores high `verified_struggle` regardless of beginner vs. advanced code size. (`tests/struggle.rs::a_fail_edit_fail_edit_pass_loop_scores_high_and_size_is_ignored`.)
- [x] Synthetic HID / robotic cadence fixture sets `injected_hid_detected = true` and routes minutes to `idle_autonomous_sec`. (`tests/rollup.rs::injected_ratio_flags_the_minute_and_it_earns_nothing`, `::robotic_cadence_flags_the_minute`.)
- [x] Property test: summed across every Project and clock rule, credited time never exceeds elapsed wall-clock time, including floods of events at one timestamp. (`tests/credit_properties.rs::credited_time_never_exceeds_elapsed_wall_clock`, `::any_arrival_order_gives_byte_identical_output`, `::a_flood_at_one_timestamp_cannot_mint_time`.)
- [x] Deterministic persona red-team simulator: the honest debugger earns real credit; the 59 s key-tapper, trivial-prompt spammer and Steer-style rhythm faker earn negligible credit, on `full`, `reduced` and `idle_only` tiers. (`tests/personas.rs`, marks in `PERSONA_MARKS_1`.)
- [x] All of the above green on Windows, macOS and Linux in CI (the first 3-OS run is the human's sign-off step; see `.scratch/step-2/issues/04-anti-spoof-suite-and-step-2-gate.md`). *(Ticked at human sign-off, 2026-12-06, CI run 47615860046 (`step-1e-controls` @ `7195279`, 11/11 jobs green): `Rust` green on all 3 OSes; the macOS job printed the loud `SKIPPED (macOS injection)` line, recorded in the ticket.)*

---

## Step 3: Tamper-Evident Local Vault, Sparse Snapshots & Review/Redact Flow
**Objective:** Generate privacy-safe, cryptographically tamper-evident proof of work locally, with an on-demand Review & Redact UI for Audit Bundle export.

### Build
1. **Sparse Local Snapshot Vault (`traction-daemon`):**
   - Capture low-res 720p WebP frames (~15–30 KB) every 60–90s (with randomized jitter seeded from server when online) **only while a tracked project is active** and on key events (prompt submit, build/test run, focus shift).
   - Deduplicate consecutive identical screens via 64-bit `dHash` (skip encoding when Hamming distance < 3).
   - Prompt macOS Screen Recording permission **only** when the user explicitly enables visual proof mode—never on initial silent install.
   - Auto-privacy denylist: automatically suspend capture when password managers (`1Password`, `Bitwarden`, `KeePass`), private/incognito browser windows, or `.env` files are focused; run regex secret redaction before writing any local metadata.
   - Store encrypted frames locally in `~/.traction/vault/` with rolling retention (default 45 days unless pinned to an active project).
2. **Salted Hash-Chain & Offline Consistency (`traction-core` + `traction-daemon`):**
   - For each captured frame $i$: generate 16-byte cryptographic salt and compute `frame_hash = SHA256(image_bytes || salt)` (Step 3b; folded into the chain as `frame_digest`, reserved as 32 zero bytes until then).
   - Every 2 minutes (one 120 s Activity Rollup window) seal a Chain Link with the domain-separated formula `entry_hash = SHA256("traction/v1/link\0" || canonical_json(header))`, where the header holds `prev_hash` (the previous `entry_hash`, 64 zeros at genesis) and `payload_digest = SHA256("traction/v1/payload\0" || canonical_json(payload))` over the window's per-Project `rows_digest`s (Work Buckets and commit oids), the Activity Rollup digest and `frame_digest`; sign `entry_hash` with the Device Signing Key (Ed25519, `verify_strict`). Full spec in `docs/protocol.md` section 4. (Replaces the bare `H_n = SHA256(H_{n-1} || ...)` line.)
   - When offline, queue buckets in SQLite tagged `sync_mode = offline_buffered` and flush upon reconnect; track harness network type (`cloud_api` vs `local_model` vs `manual`) so impossible offline cloud sessions are detectable. Offline manual coding and local-model Harnesses (e.g. `ollama`) must track and verify fully. Non-Git Projects use 32 zero bytes for `git_diff_hash` and a file size/mtime churn digest for the shadow diff.
3. **Local Review & Redact UI (Served On-Demand at `http://127.0.0.1:41937/submit`):**
   - Lightweight HTML/JS served straight from the Rust daemon (zero Electron/WebView RAM when closed).
   - Lets the user visually scrub their project's sparse filmstrip, click to redact/blur any private frame (dropping `image_bytes` and `salt`, keeping `{ "redacted": true, "frame_hash": "<hex>" }` so hash-chain integrity stays intact), inspect `% redacted`, and export a compressed `.traction-bundle` archive (~15–25 MB per 30-hour project).

### Exit Gate (Must Pass Before Step 4)
> **Scope deviation recorded 2026-11-26:** Step 3 is split. Sub-step 3a (item 1, minus frames) is built and gated first; items 2 and 3 (and the frame-bearing parts of item 1) are deferred to 3b/3c until after Step 4, and must pass before Step 5. Item 1 and the bundle tamper suite are proven by `crates/traction-daemon/tests/tamper_red_team.rs`.

- [x] Tampering with, deleting, or inserting any past bucket in local SQLite fails `traction-core` hash-chain verification immediately (frames: deferred to 3b). *(Proven for 3a by `tamper_red_team.rs`; ticked at human sign-off of 3a.)* *(Frames, 3b/3c: records by `tamper_red_team.rs` `frame_rows_are_sealed_and_an_honest_device_verifies`, `frame_row_an_edited_frame_record_fails_part_frames`, `frame_row_a_deleted_frame_record_fails_part_frames` and `frame_row_an_inserted_frame_record_fails_part_frames` (`payload_hash_mismatch part=frames`); Vault and archive bytes by `bundle_archive.rs` `tampered_frame_files_fail_with_exact_codes` and `a_record_removed_from_the_local_table_fails_its_window_after_export`. CI: Rust jobs green on all 3 OSes in run 46468755465 (01–03) and run 46664046687 (`f6a0958`). Ticked at human sign-off, 2026-12-01.)*
- [x] Redacting 3 frames removes 100% of their pixel bytes and salts from the exported bundle while passing chain verification and accurately reporting `% redacted`. *(Built by 3b/3c S3 and S4: through the CLI, `bundle_archive.rs` `gate_2_redacting_three_frames_removes_every_byte_of_them` and `a_vault_file_deleted_before_export_is_a_counted_user_redaction`; through the Review & Redact page's HTTP API, `review_ui.rs` `gate_2_via_the_api_redacting_three_frames_removes_every_byte_of_them` (no bytes or salts left, `verify_bundle` passes, `redacted_user_pct == 3/N`). The page's session, refusals and `no-store` are proven by the rest of `review_ui.rs` and its JSON canary by `derived_tables_no_raw_text.rs` `the_review_pages_json_answers_carry_no_text`. CI: 01–03 in run 46468755465; S4 (commit `b6c18e6`): green on all 3 OSes in run 46664046687 (`f6a0958`). Ticked at human sign-off, 2026-12-01.)*
- [x] Password-manager / `.env` focus test confirms zero frames are captured during sensitive focus. *(Built by 3b/3c S2: `crates/traction-daemon/tests/capture_policy.rs` runs a real daemon against real focused windows on Linux (Xvfb) and Windows: a password-manager identity, a browser titled with each private-mode pattern, editors and terminals titled `.env`, and browser/editor/terminal windows whose title cannot be read each take zero Frames, then an ordinary editor window takes one in the same run. macOS CI runs the same policy on recorded focus snapshots; the real-window run is the `#[ignore]`d `macos_real_focus_denylist` (deviation 3). Linux and Windows green in run 46664046687 (`f6a0958`). On real macOS windows (2026-12-01, macOS 26.5.2, 25F84), Safari private and Comet incognito windows are refused as `PrivateStateUnknown` (macOS titles carry no private-mode marker, so every macOS browser window is refused; commit `7cf6c72`) and a focused `.env` editor as `EnvFile`. Ticked at human sign-off, 2026-12-01.)*
- [x] Frame tampering (swapping, altering or removing a real frame) is caught by the same server verification path Step 4 builds (`verify_bundle` against anchored tips). *(Added by Step 4 deviation 2.)* *(Built by 3b/3c S3: `crates/traction-server/tests/postgres_submission.rs` `frame_tampering_is_caught_by_the_servers_verification` and `a_changed_frame_digest_is_red`, on Postgres + versitygw; Postgres job green in runs 46468755465 and 46664046687. Ticked at human sign-off, 2026-12-01.)*

> **Scope deviations recorded 2026-11-27 (Step 3b/3c spec, `.scratch/step-3bc/spec.md`):**
> 1. **`.traction-bundle` layout.** The archive is a zstd-compressed tar holding exactly `bundle.json` (the Step 3a canonical JSON, now `bundle_schema: 2` with `frames` filled) plus `frames/<frame_id>.webp` and `frames/<frame_id>.salt` for unredacted Frames only, instead of Build item 3's `manifest.json` + `buckets.jsonl` split; the verifier and every digest stay as they are (`docs/protocol.md` section 5). `submit` sends only the archive. Proven by `crates/traction-core/tests/bundle.rs`, `crates/traction-daemon/tests/bundle_archive.rs` (Gate 2 and the CLI red-team rows) and `crates/traction-server/tests/postgres_submission.rs` (the server red-team rows, Gate 4).
> 2. **Domain-tagged `frame_hash`.** Build item 2's `frame_hash = SHA256(image_bytes || salt)` is `SHA256("traction/v1/frame\0" || webp_bytes || salt)`, so every hash in the format is domain-separated (`docs/protocol.md` section 4; vectors in `crates/traction-core/tests/frame_vectors.rs`).
> 3. **macOS real-capture proof is local.** GitHub `macos-latest` runners cannot grant Screen Recording. On macOS, CI runs everything after the grab on recorded WebP fixtures (`crates/traction-daemon/tests/visual_proof.rs`) and checks that the real ScreenCaptureKit path returns a clean `permission_denied` (`capture::grab::macos::tests`). The real grab is the `#[ignore]`d `macos_real_screencapturekit_grab`, which the human runs once locally. Linux (Xvfb) and Windows run real capture in CI. *Local run: passed 2026-11-27 on macOS 26.5.2 (25F84) in the S1 agent session; awaiting the human's own run and sign-off.*
>
> **Human sign-off (local macOS `#[ignore]` runs), 2026-12-01, macOS 26.5.2 (25F84):** `macos_real_screencapturekit_grab` (Gate 1 real capture) passed; `macos_real_focus_denylist` (Gate 3 on real macOS windows) passed for a Safari private window and a Comet incognito window (`PrivateStateUnknown`) and a focused `.env` editor (`EnvFile`). Step 3 Exit Gate signed off.
>
> **Offline item (Build 2, third bullet): met by Step 4 S1.** `offline_buffered` tagging and `network_class` tracking shipped there and are proven by `crates/traction-daemon/tests/sync_client.rs` (`requests_for_an_old_backlog_are_offline_buffered_and_fresh_ones_are_realtime`) and `crates/traction-server/tests/postgres_trust.rs` (`late_and_offline_buffered_windows_are_tagged_and_still_count_as_logged_hours`); Step 3b/3c adds no code for it.

---

## Step 4: Centralized Backend, Hash Anchoring & Swappable `DecisionEngine` (Jev)
**Objective:** Build `traction-server` (Axum + SQLx + Partitioned Postgres + Cloudflare R2) to run at ≤$300/mo all-in at 15,488 MAU (hard cap $500/mo all-in, never exceeded even at peak) while anchoring live hashes and triaging sessions via a swappable `DecisionEngine`.

> **Before writing Jev code:** Install TypeSafe's official agent skill (`claude plugin marketplace add typesafe-ai/skills` && `claude plugin install typesafe@typesafe-ai`) so exact live request/response schemas are loaded—never guess API fields.

### Build
1. **API, Hash Anchoring & Storage (`traction-server`):**
   - Real-time 2-minute bucket + hash-tip ingestion recording monotonic `server_received_at` timestamps; merge overlapping multi-device intervals so 1 wall-clock hour never yields >1 human hour.
   - Partitioned PostgreSQL 17 tables for buckets/anchors + real-time SSE/WebSocket fanout for live profile stats.
   - Presigned Cloudflare R2 upload/download endpoints for submitted Audit Bundles ($0 egress).
   - External integration seams: define clean `AuthProvider` (working local dev provider + Hack Club OAuth2/OIDC env-driven provider) and `ProjectDbExporter` traits.
   - **Projects & GitHub linking:** Store each Project's name, absolute folder path, home-relative path, and OS username (owner/reviewer-visible only; public profiles show the Project name). API to link a Project to a GitHub repo (GitHub App / OAuth), fetch its commit history for audit alignment, and merge duplicate Projects (renamed folders, same folder on two devices). Linking is optional for tracking — unlinked and private-repo Projects are fully tracked and visible to their owner.
   - Record soft CI-signed binary provenance metadata (accepting self-compiled AGPLv3 forks gracefully and tagging them for standard human spot-check).
2. **Swappable `DecisionEngine` Seam:**
   - **`HeuristicEngine` (Default, $0, zero external APIs):** Deterministic scoring from `traction-core` so any AGPLv3 self-hoster can run Traction completely standalone.
   - **`JevEngine` (Production Hack Club Plugin):**
     - Endpoint: `POST https://api.typesafe.ai/v1/systemone` with `Authorization: Bearer <TYPESAFE_API_KEY>`, pinned to `jev-1.14.0` (never an unpinned alias).
     - Enforce a hard monthly Jev spend limit from server config; when reached, triage falls back to `HeuristicEngine` (never overspend).
     - Centralize all question definitions, criteria, and confidence routing thresholds in a **single server config file** (outside source logic so Fraud Squad can tune rubrics without code changes).
     - Run batched atomic questions (`noul` with starting `0.7`/`0.3` thresholds, `choice` **always** including an `"other"` option (superseded by a companion "does any option fit?" `noul`, see Exit Gate deviation 3), and `score` inspecting the **full level probability distribution** rather than raw averages) on anonymized 15-minute telemetry JSON first.
     - For submitted Audit Bundles / flagged anomalies only: transcode sampled WebP frames **in memory on the server** to 8-bit baseline JPEG (longest side ≤1568px), attach in the top-level `assets` map with UUID placeholders, and send with header `TypeSafe-Danger-Zone-Images: true` strictly as a secondary reviewer hint.
     - Route via 3-way confidence router (Green fast-track / Yellow fail-closed human review / Red anomaly pin)—**never auto-ban**.

### Exit Gate (Must Pass Before Step 5)
> **Scope deviations recorded 2026-11-26 (Step 4 spec, `.scratch/step-4/spec.md`; ADR `docs/adr/0006-linux-only-db-ci.md`):**
> 1. **Postgres and MinIO tests run on Linux only.** `traction-server` deploys only on Linux, and installing Postgres on Windows and macOS runners is slow and flaky. These still run on all 3 OSes: `cargo fmt`, `cargo clippy --workspace --all-targets`, every `traction-core` test, every `traction-daemon` test (including the sync client against a local test HTTP server) and every `traction-server` test that needs no database. The Postgres 17 and MinIO service-container tests run on `ubuntu-latest`. "Passes in CI" for this Step means this split.
> 2. **Real frame tampering moves to the 3b/3c gate.** Frames do not exist until 3b. Step 4 proves `frame_digest` integrity (changing a link's `frame_digest` fails verification) through `verify_bundle`; 3b/3c gain a gate item that runs real frame tampering through the same server path.
> 3. **No catch-all `"other"` choice option (recorded 2026-11-27).** Build item 2 and Gate item 4 ask for every `choice` to include an `"other"` option. TypeSafe's live `v1/systemone` guidance (the installed `typesafe@typesafe-ai` 0.6.2 skill) says a catch-all option competes with the real options for probability and distorts the distribution. Instead each `choice` is paired with a companion `noul` asking "does any of these options fit?", and "nothing fits" routes to Yellow (fail-closed human review). Gate item 4's `"other"` fallback is proven by that companion `noul` handling (`crates/traction-server/tests/jev.rs`: `no_choice_has_a_catch_all_other_and_each_has_a_companion_fits_noul`, `nothing_fits_routes_to_yellow_and_a_fitting_option_uses_its_colour`).

- [x] Benchmark/load test simulates 15,488 MAU (110k hrs/mo peak burst) against Postgres + Axum with <50 ms p95 ingest latency and low memory footprint (<512 MB server RAM). At 765 req/s, overall p95 was **28.15 ms**, peak server RSS was **126.31 MiB** and there were **0 request errors**. [Full-scale run 48059104218](https://github.com/rubixnet/bounty/actions/runs/48059104218) · [Load ladder](gate-ledger.md#gate-1-15488-mau-benchmark-p95-under-50-ms-server-rss-under-512-mb) · [Merged `main` CI 48235823425](https://github.com/rubixnet/bounty/actions/runs/48235823425)
- [x] Itemized all-in monthly cost model (server, Postgres storage growth, R2, Jev at its spend limit, bandwidth, backups, domain/email) totals **$167.95/month** at 15,488 MAU (≤$300) and **$450.28/month** in the modeled peak scenario (≤$500). The model uses the measured 1,495.42 bytes per Work Bucket and 126.3 MiB peak server RSS at 765 req/s. [Cost model and load report](cost-model.md) · [Full-scale run 48059104218](https://github.com/rubixnet/bounty/actions/runs/48059104218) · [Merged `main` CI 48235823425](https://github.com/rubixnet/bounty/actions/runs/48235823425)
- [x] Recomputing a submitted Audit Bundle against anchored `server_received_at` tips catches backdating, `frame_digest` tampering (real frame tampering: see deviation 2), and clock-skew overlap attacks. *(Ticked at human sign-off, 2026-12-06, CI run 47615860046 (`step-1e-controls` @ `7195279`, 11/11 jobs green): `Postgres 17 (ubuntu-latest)` green with `TRACTION_REQUIRE_DB=1` for `postgres_submission.rs` and `e2e_daemon.rs` (Linux only, deviation 1). Ledger: `docs/gate-ledger.md`.)*
- [x] `HeuristicEngine` passes full test suite with zero network calls; `JevEngine` passes contract tests verifying `v1/systemone` payload shape, WebP→baseline JPEG transcoding, `"other"` fallback (the companion `noul` "nothing fits" → Yellow, see deviation 3), and score-distribution handling. *(Ticked at human sign-off, 2026-12-06, CI run 47615860046 (`step-1e-controls` @ `7195279`, 11/11 jobs green): `Rust` green on all 3 OSes for the `heuristic.rs` unit tests, `tests/jev.rs` and `tests/transcode.rs`. Ledger: `docs/gate-ledger.md`.)*

---

## Step 5: Fraud Squad & Reviewer Audit System (YSWS Readiness)
**Objective:** Give Hack Club reviewers and Fraud Squad an audit workflow that validates or deflates a 30-hour project in under 2 minutes, then red-team every attack vector.

> **Scope deviations recorded 2026-12-02** (spec `.scratch/step-5/spec.md`, grill decisions in `.scratch/step-5/notes.md`). Order is `3b -> 3c -> 5a -> 1d -> 5b -> 5c`.
> 1. **"Zero-AST-delta stretches" (Build 2) becomes the Zero-Change Stretch.** Traction has no AST or diff-size signal and, by the Zero Raw Content invariant, must not grow one. The signal is a run of at least `[heuristic] zero_change_stretch_minutes` consecutive minutes of Logged Human or Agent time with no signed change evidence, computed from signed Work Bucket fields only (`file_mutations`, `commits_human`, `commits_agent`, added by `traction-rules/2`; never Timeline Marks, `docs/adr/0008`).
> 2. **"Shadow Diff / AST Velocity" (flamegraph track 2) becomes Change Velocity:** file-mutation and commit counts per minute, never diff text or AST data. "Diff stats" in the Frame Scrubber are those counts.
> 3. **"Exit-code context" in the Frame Scrubber is the count of `TOOL_FAIL` Timeline Marks** (unsigned, labelled so). Exit codes themselves are never stored.
> 4. **Postgres-backed tests run on Linux only** (Step 4 deviation 1, `docs/adr/0006`). Everything not needing a database runs on all 3 OSes.

### Build
1. **Submission Eligibility:** A Project can be submitted to a YSWS program only when linked to a **public (open-source) GitHub repo**. Private and unlinked Projects keep full tracking and owner-visible stats but cannot be submitted (see `docs/adr/0002`).
2. **Automated Audit Verification Pipeline:**
   - On bundle upload, verify: salted hash-chain continuity against live server anchors, `% redacted`, `Impossible Offline Cloud Session` flags, synthetic HID flags, zero-AST-delta stretches, and `DecisionEngine` anomaly pins.
3. **Fraud Squad Reviewer View (API + Dedicated Reviewer UI):**
   - **4-Track Synchronized Struggle Flamegraph:**
     1. Human Active vs. Agent Compute vs. Idle Autonomous
     2. Shadow Diff / AST Velocity & GitHub Commit Alignment
     3. Friction Arcs (build/test failures turning green)
     4. Anomaly Pins (1-click jump to top suspicious stretches)
   - **Verified Frame Scrubber:** Clicking any timestamp displays the hash-verified sparse snapshot (or `REDACTED_BY_USER` badge) alongside anonymized harness, diff stats, and exit-code context.
   - **Verdict & Export:** Reviewer Approve / Deflate / Flag actions with reason codes and structured audit report export via `ProjectDbExporter` (ready for impartial third-party review and Hack Club Unified Projects DB).
4. **Full Red-Team Pentest Suite (Automated + Live):**
   - Run all 4 attacks against the live stack:
     1. Scripted LLM-to-OpenCode prompt loop
     2. AutoHotkey / `xdotool` synthetic HID jiggler
     3. Forked daemon submitting spoofed `"hid_valid": true` JSON with static/blank screenshots
     4. Local SQLite backdating / frame-swapping attempt
   - Fix any gaps until all 4 attacks trigger clear anomaly pins or chain/visual audit failures in the Fraud Squad view.

### Exit Gate (Must Pass Before Step 6)
> Evidence summary (attack table, gaps fixed, limitations, walkthrough slot): `docs/redteam-step-5.md`. Boxes are ticked only after CI on all 3 OSes and human sign-off.
- [x] All 4 red-team attack tests are automatically detected and surfaced prominently in the Fraud Squad view. *(Ticked at human sign-off, 2026-12-06, CI run 47615860046 (`step-1e-controls` @ `7195279`, 11/11 jobs green): Linux ran attack 1 against a real OpenCode (`TRACTION_REQUIRE_OPENCODE=1`) and attack 2 with a real X11 `xdotool` jiggler under Xvfb (`TRACTION_REQUIRE_X11=1`), the Postgres-backed server halves in `Postgres 17`; macOS and Windows ran every attack test with the declared reason-coded skips. Evidence and the human dispositions of the open items: `docs/redteam-step-5.md`.)*
- [x] On 2026-12-13, the maintainer approved proceeding with Step 6 and moved the timed walkthrough to [Step 6 Ticket 30](../.scratch/step-6/issues/30-readable-anomaly-pins.md). The assisted attempt is recorded in the [walkthrough log](walkthrough-step-5.md#result-table). A fresh reviewer must still identify the scripted Project and explain the evidence in under 120 seconds before final bounty sign-off.

---

## Step 6 (STRICTLY LAST): Next.js Frontend UI/UX & Post-v1 Expansion
**Objective:** Ship the motivating teen-facing web app wired strictly through the Hack Club design system, then expand harness coverage toward **1,000 weighted projects**.

### Build
1. **Swappable Hack Club Design Seam (`docs/design-tokens.md` + `packages/ui/src/design-seam/`):**
   - Wire `@hackclub/tokens`, `@hackclub/theme` (`<hc-button arrow>` and native web components), and `@hackclub/icons` strictly through `packages/ui/src/design-seam/`.
   - Add a CI lint rule that **fails builds** if any file outside `design-seam/` uses hardcoded hex colors or imports non-Hack Club icon libraries.
2. **Core Web App (`apps/web/` — Next.js 16+ / React 19):**
   - **Landing Page & 15-Second One-Liner Install:** OS-detected install command (`irm ... | iex`, `curl ... | sh`, Homebrew) showing zero-config setup for Claude Code, OpenCode, and Codex.
   - **Auth & Connections:** Sign in / Sign up, **Login with Hack Club**, and GitHub repo linking per Project (including linking folders first tracked without Git, and merging duplicate Projects).
   - **Public-by-Default Profiles & Real-Time Dashboard:** Live SSE stats, **Build Stories** (auto-generated tough-bug milestones), **Craft Breakdown** (Human Active vs. AI Leverage vs. Debugging/Verification), deep-flow streaks, comfort-zone growth, shareable profile cards, and embeddable GitHub README badges.
   - **Comparison Page:** Objective, transparent comparison of Traction vs. Hackatime, Lapse, and other Hack Club trackers across privacy, passive tracking, AI struggle accuracy, RAM footprint on 10-year-old laptops, and reviewer audit speed.
3. **Post-v1 Expansion (Requirement #7):**
   - Add **T3 Code** causal process-tree (`PPID`) + Git worktree deduplication (never scanning/locking `statev2.sqlite`).
   - Publish the **Open Traction Ingestion Spec** (`http://127.0.0.1:41937/v1/event` + `traction ingest`) so community plugins can add Cursor, Windsurf, Zed, Aider, editors, and future AI agents.

### Exit Gate (Bounty Win Condition)

Candidate and pending evidence for all three gates is in the [Step 6 bounty evidence ledger](bounty-ledger.md).

- [ ] CI passes with zero design-seam violations, full AGPLv3 compliance, and verified cross-platform builds (Windows/macOS/Linux).
- [ ] Production hosting verified at ≤$300/month all-in at Hackatime scale and never above $500/month at peak.
- [ ] Every technical requirement in `docs/criteria.md` is demonstrably met, including the passing human walkthrough and recorded sign-off from [Ticket 30](../.scratch/step-6/issues/30-readable-anomaly-pins.md).
