# Step 1e: Controls, Auto-start, Budget

Status: ready-for-agent

Source: `docs/steps.md` (Step 1 Build 5 and the Step 1 Exit Gate), `docs/roadmap.md` (1e row), `docs/goal.md`, `docs/protocol.md` section 1, `GLOSSARY.md` (Session Pause), `.scratch/step-1e/notes.md` (18 grill decisions of 2026-12-04, settled), and the AGENTS.md invariants "OS Permissions & Low-Spec Hygiene", "Git & Local SQLite Safety" (single writer), "Local Ingestion Bus Hardening", "Zero Mocking of Core Mechanics" and "Zero Raw Content Persistence".

**One spec, six tickets, run in order** (`issues/01` … `issues/06`). Each fits one fresh session.

## Gate items this spec owns

- [ ] Step 1 Exit Gate 5, second half: **tray Pause immediately halts recording** (the `/stop-track` and restart-offset halves were signed off in 1d, CI run 47261221880). *(Tickets 02–04)*
- [ ] Step 1 Exit Gate 6: **measured idle RSS of the headless daemon < 15 MB and CPU < 1% on all 3 OSes in CI**, tray helper RSS reported separately and honestly. *(Tickets 01, 04)*
- [ ] Step 1 Build 5: tray with Pause 30m / 2h / Resume, global hotkey, `pause`/`resume` CLI; user-space auto-start with no admin/UAC and no Screen Recording prompt. *(Tickets 02–05)*

No box is ticked by a ticket. Ticket 06 writes the evidence; the human ticks at sign-off after the 3-OS CI run (which needs the human's push).

## Scope deviations (recorded in `docs/steps.md` by ticket 06, Step 1 section)

1. **Tray in a separate helper crate outside the workspace.** `crates/traction-tray` is a fourth crate (AGENTS.md layout lists three) and is in the root `Cargo.toml`'s `[workspace] exclude`, so the `rust` CI job and `cargo … --workspace` never need GTK/appindicator/xdo headers. Its fmt, clippy, tests and RSS run in the `budget` job.
2. **Helper RSS is reported, not gated.** The 15 MB / 1% gate applies to the headless daemon process; the helper's numbers are published next to it (Step 1 Exit Gate 6 already allows "reported separately and honestly").
3. **CLI name.** `traction pause` / `traction resume` ship as `traction-daemon pause|resume|pause-status`; `traction …` in the docs means this binary until Step 6 packaging adds the short name.

## Terminology

| Wording | Canonical term | Notes |
|---|---|---|
| Tray pause, global pause, pause everything | **Device Pause** (new) | Device-wide span during which nothing is recorded: Harness events, `FILE_MUTATION`, Presence Minutes and Frames. Set by tray, hotkey or CLI. Local only. Distinct from **Session Pause** (one Harness session, `/stop-track`). |
| Tray, menu bar app | **Tray Helper** (new) | The `traction-tray` process: menu, icon, hotkey. A bus client; never records anything itself and never starts the daemon. |
| Idle budget | **Idle Budget** (new) | The Step 1 Exit Gate 6 measurement as defined in "Budget measurement" below. |

Ticket 06 adds the three terms to `GLOSSARY.md` and updates Session Pause's "Avoid" line to point at Device Pause.

## Problem Statement

A teenager who wants Traction to stop watching right now has only `/stop-track`, which covers one Harness session and nothing else: hand edits, presence and frames carry on. There is no tray, no hotkey and no CLI pause, the daemon does not start on login, and nobody has measured whether the daemon meets its 15 MB / 1% idle budget on any OS.

## Solution

Measure the headless daemon first (ticket 01). Add a Device Pause to the daemon that drops every source and closes open windows on entry (02), expose it on the bus and CLI (03), build a separate Tray Helper with menu, icon and hotkey (04), and install user-space auto-start for both processes (05). Ticket 06 records docs, deviations and the gate ledger.

## User Stories

1. As a teenager, I click Pause 30m in the tray and nothing about my machine is recorded until it ends: no Harness events, no file edits, no presence, no screenshots.
2. As a teenager, a 2h pause still ends on time if my laptop reboots in the middle.
3. As a teenager, I press one hotkey to pause, and again to resume, without opening any menu.
4. As a teenager with a hotkey another app already owns (or on Wayland), Traction still runs and the tray menu still works.
5. As a teenager, the tray tells me plainly whether I'm tracking, paused until when, or whether the daemon is offline, and it doesn't offer Pause when there's nothing to pause.
6. As a terminal user, `traction-daemon pause 2h`, `resume` and `pause-status` do the same as the tray.
7. As a teenager, Traction starts on login without an admin prompt and without asking for Screen Recording.
8. As a teenager on a 10-year-old laptop, the daemon idles under 15 MB and under 1% CPU, and the tray's cost is published honestly.
9. As a reviewer, an agent turn that was open when the user paused never claims edits made after the pause.

## Implementation Decisions

### Device Pause (ticket 02)

- **Storage:** new table `device_pause (from_ms INTEGER NOT NULL, until_ms INTEGER, resumed_ms INTEGER)`, at most one open row (partial unique index, like `session_pause_open`). `until_ms` is the planned end (`NULL` = until Resume); `resumed_ms` records an early Resume. The effective end is `min(until_ms, resumed_ms)` with `NULL` meaning open. Written only through the single writer (`WriteOp`), seeded at startup, schema migration in `storage.rs` alongside the existing ones.
- **Ownership:** the Router owns the authoritative state (like `Pauses`) and publishes a cheap shared read handle (`DevicePauseHandle`, e.g. `Arc` of an atomic/locked snapshot of the current span) that the presence loop (`src/presence/mod.rs`, before `WriteOp::Presence`), the capture scheduler (`src/capture/scheduler.rs`, before a grab, not only before `WriteOp::Frame`: no screenshot is taken at all) and the watcher path check. One rule: `is_device_paused_at(ts)` compares the event or minute timestamp with the spans (an event stamped before the pause but routed after it is kept, same as Session Pause).
- **What is dropped:** every `TractionEvent` (all Harnesses, `FILE_MUTATION`), every Presence Minute whose minute falls inside a span, every Frame grab. A Presence Minute that straddles a pause boundary is dropped (rounding toward recording less).
- **On entry:** close every open Attribution Window through the same path a `STOP_FAILURE` runs, and abort every open Agent Compute timer by writing one synthetic `STOP_FAILURE` per open turn, stamped at the pause start, with the session's own `attribution_source` and `network_class`. Stale-turn expiry lives only inside the traction-core rollup, which knows nothing of `device_pause`, and no schema change is allowed, so the daemon writes it; it is indistinguishable from a Harness `STOP_FAILURE`. A turn open only in a previous daemon run gets none and falls back to `STALE_TURN_TIMEOUT` (can over-count agent time across a short pause spanning a restart). After Resume, a mutation is manual until a Harness sends a new event.
- **Tailers:** Claude JSONL, Codex rollout and the OpenCode DB poller keep advancing offsets and cursors through the pause; their events are dropped by the Router rule. Nothing is replayed on Resume.
- **Expiry and restart:** an expired `until_ms` is simply a closed span (no timer needed for correctness). On startup the stored rows are loaded; a span whose `until_ms` passed while the daemon was down is closed. Repeating Pause while paused replaces the planned end (one open span, new `until_ms`); Resume while not paused is a no-op.
- **Chain and server:** no change. Windows keep sealing; paused minutes simply hold no time. No new `TractionEvent` field, no server change, no Timeline Mark.
- **Session Pause is unchanged** and orthogonal: an event is dropped if either applies.

### Bus routes and CLI (ticket 03)

- `POST /v1/pause` body `{ "for": "30m" | "2h" | null }` (closed set; anything else `400`). Reply `200 { "paused": true, "until_ms": <i64|null>, "from_ms": <i64> }`.
- `POST /v1/resume` → `200 { "paused": false }` (idempotent).
- `GET /v1/pause` → `{ "paused": bool, "from_ms"?, "until_ms"? }`. State and times only.
- All three: same bearer token, Origin and Host checks as every bus route (`bus.rs`), body cap, available on the Unix socket and loopback HTTP. Documented in `docs/protocol.md` section 1 by ticket 06.
- CLI: `traction-daemon pause [30m|2h]`, `traction-daemon resume`, `traction-daemon pause-status`, with the usual `--data-dir`, `--port`, `--socket-path` overrides. Reads `<data dir>/daemon.token`, prefers the Unix socket on Unix. Prints one human line plus exit code 0; daemon unreachable → clear message and a distinct non-zero exit, never a hang (bounded timeout).

### Tray Helper (ticket 04)

- New crate `crates/traction-tray`, binary `traction-tray`, AGPLv3, in root `[workspace] exclude`. Own `Cargo.toml` (and `Cargo.lock`) with explicit versions; shares `rust-toolchain.toml`. Does not depend on `traction-daemon`; a minimal bus client (loopback HTTP, or Unix socket) reads the token file itself. Linux: try to build `tray-icon`/`muda` without `libxdo` (disable default features if possible); document the exact apt packages needed.
- Pure, unit-tested **menu model**: `(status) -> (items, enabled flags, icon state, status label)` where status is `Tracking | Paused { until: Option<time> } | Offline`. Items: disabled status line ("Tracking" / "Paused until HH:MM" / "Paused until Resume" / "Daemon offline"), Pause 30m, Pause 2h, Pause until Resume, Resume (enabled only while paused), Quit Tray. While Offline every Pause/Resume item is disabled. Three embedded icon states; macOS uses a template image.
- **Refresh:** on menu open, on startup, every 30 s, and immediately from the response body of every Pause/Resume POST. Unreachable daemon → Offline, retry only at the next 30 s tick or menu open; no tight loop, no panic, logs once per transition.
- **Hotkey:** `global-hotkey` crate; default `Ctrl+Alt+Shift+P` (macOS `Cmd+Opt+Shift+P`), overridable by a `[tray] hotkey` config value. Toggle: Tracking → Pause 30m, Paused → Resume, Offline → no-op. Any registration error (Wayland, conflict, unsupported) logs `hotkey_unavailable` once and the helper carries on.
- **Single instance:** OS-level lock on `<data dir>/tray.lock` (`flock` on Unix; Windows exclusive file lock or named mutex, as `src/lock.rs` does for the daemon). A second helper exits 0 with a one-line message. The lock file is never deleted.
- Quit Tray exits the helper only. The helper never spawns, restarts or stops the daemon.

### Auto-start (ticket 05)

- `traction-daemon install autostart [--tray-program <path>] [--no-load]` and `traction-daemon uninstall autostart [--no-load]`. Default tray program: `traction-tray` next to the running daemon binary; if absent, install the daemon entry only and warn.
- **Windows:** `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` values `Traction Daemon` and `Traction Tray` (quoted absolute paths). A `--windows-run-key` override (like `install claude-code`'s `--windows-env-key`) lets tests write under a throwaway HKCU key.
- **macOS:** `~/Library/LaunchAgents/dev.traction.daemon.plist` (`RunAtLoad`, `KeepAlive` on crash only) and `dev.traction.tray.plist` (`LimitLoadToSessionType` = `Aqua`). Loaded with `launchctl bootstrap gui/<uid>` unless `--no-load`.
- **Linux:** `$XDG_CONFIG_HOME/systemd/user/traction-daemon.service` (`Restart=on-failure`, `WantedBy=default.target`), enabled with `systemctl --user enable --now` unless `--no-load`; tray via `$XDG_CONFIG_HOME/autostart/traction-tray.desktop`.
- Idempotent: rerunning rewrites the same content. Every file/value carries a Traction marker; uninstall removes only entries that carry it and leaves anything else (a user-edited or foreign entry with the same name is reported, not deleted). Never requests elevation.
- **No Screen Recording prompt:** the generated launch commands start the daemon with no capture flags, and install never touches visual-proof settings or capture code. A test proves the installed entries contain no `visual-proof` arguments and that visual proof stays disabled after install; the autostart module does not depend on `capture`.
- Home and config roots come from overridable paths so tests never touch the real user's login items.

### Budget measurement (ticket 01; tray numbers added by 04)

- New binary `traction-budget` in `crates/traction-daemon/src/bin/` (reuses the daemon crate's existing platform deps; adds `libc` for Linux if needed). It spawns a release `traction-daemon` with a temp data dir, temp socket and a free port, registers one throwaway Project through `/v1/project` (one watched folder), keeps presence on and visual proof off, waits 30 s, samples every 1 s for 60 s, and prints one JSON report.
- **Per-OS readers** (another process, same user, no entitlements):
  - Linux: `/proc/<pid>/status` `VmRSS` (gated) and `RssAnon` (recorded); CPU from `/proc/<pid>/stat` `utime+stime` ÷ `sysconf(_SC_CLK_TCK)`.
  - macOS: `proc_pid_rusage(pid, RUSAGE_INFO_V4)`: `ri_phys_footprint` (gated), `ri_resident_size` (recorded; amended after ticket 01, see notes decision 16); CPU from `ri_user_time + ri_system_time` (Mach absolute time units: convert with `mach_timebase_info`, which differs on Apple Silicon). Do **not** use `task_for_pid` (needs an entitlement).
  - Windows: `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `GetProcessMemoryInfo` (`PROCESS_MEMORY_COUNTERS_EX`): `WorkingSetSize` (gated; includes shared DLL pages), `PrivateUsage` (recorded); CPU from `GetProcessTimes`.
- **Gate:** fail (non-zero exit) if any gated sample ≥ 15 MiB (`15 * 1024 * 1024` bytes), or total CPU time over the 60 s window ≥ 1% of wall time. Report peak, mean and every recorded figure plus OS, page size and the metric names. `--extra-pid`/`--tray <path>` adds a second process reported but not gated (ticket 04 uses it for the helper).
- **Stop rule:** if the local macOS run gates out on `phys_footprint`, ticket 01 stops and reports `phys_footprint` and `resident_size` to the human; no trimming or metric change without a decision.
- **CI:** new `budget` job in `ci.yml`, matrix `ubuntu-latest`/`macos-latest`/`windows-latest`, independent of `rust` (own runner, own disk, no `actions/cache` shared with `rust`). Steps: checkout, toolchain, `cargo build --release -p traction-daemon --bins` with `CARGO_PROFILE_RELEASE_DEBUG=0` and `CARGO_INCREMENTAL=0`, run `traction-budget` (Linux under `xvfb-run -a` so presence is real), upload the JSON report as an artifact. Ticket 04 extends the same job with the Linux tray packages, the `traction-tray` fmt/clippy/test/build and `--tray`. The `rust` job is not touched.

## Testing

- **Ticket 01:** unit tests for each OS reader against the test process itself (its own pid: plausible non-zero RSS, monotonic CPU); the gate rule (threshold arithmetic, CPU ratio) as pure functions; the full sampler exercised by the `budget` CI job, and once locally on macOS with the result recorded in the ticket.
- **Ticket 02:** daemon integration tests (real daemon, real SQLite, real watcher), red first: a Harness event, a hand edit and a Presence Minute inside a Device Pause are not stored, and the same after Resume are; an open tool window at pause entry does not claim an edit made after Resume; a `2h` pause survives a daemon restart and an expired one is closed on restart; a tailer line written during the pause is never stored, not even after Resume; Device Pause and Session Pause together; capture takes zero grabs while paused (capture runs on recorded fixtures where the OS forbids real grabs, as `visual_proof.rs` does). No raw text in the new table (`derived_tables_no_raw_text.rs` gains it).
- **Ticket 03:** bus route tests on both transports for every refusal (no token, wrong token, foreign Origin, foreign Host on HTTP, bad body, `400` for an unknown duration); CLI tests against a real daemon: pause/resume/status round trip and the "daemon unreachable" exit code within its timeout.
- **Ticket 04:** menu-model unit tests for every status (including Offline disables every Pause/Resume item); bus-client tests against a real `traction-daemon` binary named by `TRACTION_DAEMON_BIN` (required in the `budget` job, explicit reason-coded skip otherwise); stopped-daemon test (Offline within its timeout, no retry storm); tray.lock second-instance test; hotkey registration-failure path logs and continues. Real tray rendering is not asserted in CI beyond building and launching under `xvfb-run` on Linux.
- **Ticket 05:** per-OS tests writing into temp roots (and a throwaway HKCU key on Windows) with `--no-load`: exact files/values, idempotence, uninstall removes only Traction-marked entries and leaves a foreign one, no `visual-proof` args, visual proof still off. macOS: `plutil -lint` on generated plists. Linux: `systemd-analyze verify` when available (skip with reason otherwise).

## Verification (every ticket)

Every cargo call: `CARGO_TARGET_DIR=~/.cache/traction-cargo-target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`.

- Workspace: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
- Tray (tickets 04–06): `cargo fmt --manifest-path crates/traction-tray/Cargo.toml -- --check && cargo clippy --manifest-path crates/traction-tray/Cargo.toml --all-targets -- -D warnings && cargo test --manifest-path crates/traction-tray/Cargo.toml`
- OpenCode plugin untouched (`pnpm test && pnpm typecheck` only if touched).

TDD, red first. No mocks of core mechanics. Commit per ticket, never `git push`, never stage `.env`.

## Out of scope

`traction doctor`, full `traction uninstall`, a `device_pause` Timeline Mark or any server change, an "Open Review UI" tray item, the daemon starting the tray (or the reverse), Step 6 packaging of a `traction` short name, and any Step 5 open decision.
