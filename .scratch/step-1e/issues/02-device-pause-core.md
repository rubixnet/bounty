# 02: Device Pause core in the daemon

**What to build:** a device-wide Device Pause that drops every source (Harness events, `FILE_MUTATION`, Presence Minutes, Frame grabs), closes open Attribution Windows and aborts open Agent Compute timers on entry, and survives restarts.

**Blocked by:** 01

**Status:** ready-for-agent

**Spec:** `.scratch/step-1e/spec.md`, "Device Pause"; notes decisions 2, 3, 11, 12.

Acceptance criteria:
- [ ] `device_pause (from_ms, until_ms, resumed_ms)` table with at most one open row, migration next to `session_pause`, written only through the single writer, seeded at startup; a span whose `until_ms` passed while the daemon was down is treated as closed.
- [ ] Router owns the state and exposes an internal API (`pause(from_ms, until_ms: Option)`, `resume(at_ms)`, `status()`) for ticket 03; repeated Pause replaces the planned end; Resume when not paused is a no-op.
- [ ] Shared read handle used by the Router (all `TractionEvent`s incl. `FILE_MUTATION`), the presence loop (before `WriteOp::Presence`; a minute straddling a boundary is dropped) and the capture scheduler (no grab at all while paused). Rule compares timestamps, like Session Pause.
- [ ] On entry: every open Attribution Window closes and every open Agent Compute timer aborts at the pause timestamp, through the existing stale/`STOP_FAILURE` close paths (no third mechanism). After Resume an edit is manual until a Harness sends a new event.
- [ ] Tailers and the OpenCode poller keep advancing; lines/rows from the pause are never stored, including after Resume and after a restart.
- [ ] Session Pause unchanged; either pause drops an event.
- [ ] No change to `TractionEvent`, the chain format, sync payloads or the server. The new table is added to `derived_tables_no_raw_text.rs`.
- [ ] Integration tests (real daemon, SQLite, watcher), red first, per spec "Testing → Ticket 02". Capture test uses recorded fixtures where the OS forbids real grabs.

**Files likely touched:** `src/storage.rs`, `src/router.rs`, `src/pause.rs` (or a new `src/device_pause.rs`), `src/attribution.rs`, `src/presence/mod.rs`, `src/capture/scheduler.rs`, `src/daemon.rs`, new `tests/device_pause.rs`.

**Verification:** every cargo call with `CARGO_TARGET_DIR=~/.cache/traction-cargo-target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. TDD, red first. No mocks of core mechanics. No raw content in any table or payload. Commit on `step-1e-controls`; never stage `.env`; never `git push`.

## Comments
