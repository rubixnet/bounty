# 02: Device Pause core in the daemon

**What to build:** a device-wide Device Pause that drops every source (Harness events, `FILE_MUTATION`, Presence Minutes, Frame grabs), closes open Attribution Windows and aborts open Agent Compute timers on entry, and survives restarts.

**Blocked by:** 01

**Status:** resolved

**Spec:** `.scratch/step-1e/spec.md`, "Device Pause"; notes decisions 2, 3, 11, 12.

Acceptance criteria:
- [x] `device_pause (from_ms, until_ms, resumed_ms)` table with at most one open row, migration next to `session_pause`, written only through the single writer, seeded at startup; a span whose `until_ms` passed while the daemon was down is treated as closed.
- [x] Router owns the state and exposes an internal API (`pause(from_ms, until_ms: Option)`, `resume(at_ms)`, `status()`) for ticket 03; repeated Pause replaces the planned end; Resume when not paused is a no-op.
- [x] Shared read handle used by the Router (all `TractionEvent`s incl. `FILE_MUTATION`), the presence loop (before `WriteOp::Presence`; a minute straddling a boundary is dropped) and the capture scheduler (no grab at all while paused). Rule compares timestamps, like Session Pause.
- [x] On entry: every open Attribution Window closes and every open Agent Compute timer aborts at the pause timestamp, through the existing stale/`STOP_FAILURE` close paths (no third mechanism). After Resume an edit is manual until a Harness sends a new event.
- [x] Tailers and the OpenCode poller keep advancing; lines/rows from the pause are never stored, including after Resume and after a restart.
- [x] Session Pause unchanged; either pause drops an event.
- [x] No change to `TractionEvent`, the chain format, sync payloads or the server. The new table is added to `derived_tables_no_raw_text.rs`.
- [x] Integration tests (real daemon, SQLite, watcher), red first, per spec "Testing → Ticket 02". Capture test uses recorded fixtures where the OS forbids real grabs.

**Files likely touched:** `src/storage.rs`, `src/router.rs`, `src/pause.rs` (or a new `src/device_pause.rs`), `src/attribution.rs`, `src/presence/mod.rs`, `src/capture/scheduler.rs`, `src/daemon.rs`, new `tests/device_pause.rs`.

**Verification:** every cargo call with `CARGO_TARGET_DIR=~/.cache/traction-cargo-target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. TDD, red first. No mocks of core mechanics. No raw content in any table or payload. Commit on `step-1e-controls`; never stage `.env`; never `git push`.

## Comments

### Implementation summary (agent, branch `1e-02-device-pause`)

- `src/device_pause.rs`: `DevicePause` (Router-owned state, pure, unit-tested) and `DevicePauseHandle` (shared `RwLock` of all spans; `is_paused_at(ts)` and `overlaps(start, end)`). Table `device_pause` is migration 18 (`STRICT`, integers only, partial unique index `device_pause_open`), written via `WriteOp::DevicePause` (upsert by `from_ms`), seeded through `StoredRegistry.device_pauses`.
- Router: all events, tailed lines and watcher mutations are dropped by timestamp before they feed windows, sessions, hook coverage or `SESSION_START` bookkeeping. `RouterSender::try_device_pause(DevicePauseCommand)` returns a oneshot with the status; `DaemonHandle::device_pause/device_resume/device_pause_status` call it (ticket 03 can route the bus to the same command). The last write of a change is `send_committed`, so a pause is durable before it is acknowledged.
- Entry: `Attribution::pause_all` closes windows through the same `end_turn` a `STOP_FAILURE` runs, and clears trailing marks. The Agent Compute timer is aborted by storing a real `STOP_FAILURE` (the rollup already ends a turn on it), stamped at the pause start, with the session's own attribution source. No third mechanism.
- Presence: minutes overlapping a span are dropped before `WriteOp::Presence`. Capture: `grab_allowed(...)` gates the whole tick, so no permission check, snapshot or child happens while paused.
- Choices (privacy-conservative, spec silent): (1) a session already under Session Pause gets no synthetic `STOP_FAILURE` at pause entry; (2) a Pause whose planned end is not after now changes nothing; (3) a turn open only in a previous daemon run (windows are in-memory) has no `STOP_FAILURE` written at entry and falls back to the rollup's stale-turn rule; (4) on macOS the capture integration test cannot take a real grab, so only the `grab_allowed` unit test proves the rule there (Linux/Windows run a real control grab after Resume; not runnable on this Mac).

### Review note (2026-12-04)
- The synthetic `STOP_FAILURE` per open turn at Device Pause entry is an accepted deviation: stale-turn expiry lives only in the traction-core rollup, which knows nothing of `device_pause`, and no schema change is allowed. It is indistinguishable from a Harness `STOP_FAILURE`; a turn open only in a previous daemon run gets none and falls back to `STALE_TURN_TIMEOUT` (see notes decision 11).

Resolved 2026-12-04: review PASS; fixup 50dea98/2e9a379 recorded the accepted synthetic STOP_FAILURE deviation (protocol/steps docs in ticket 06) and clamped Device Pause ends after a backwards clock. Open for CI: the frame test only proves the rule on Linux/Windows (macOS relies on the `grab_allowed` unit test).
