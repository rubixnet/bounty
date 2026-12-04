# 04: `traction-tray` helper crate

**What to build:** the Tray Helper: a separate `crates/traction-tray` binary outside the workspace with menu, three icon states, offline handling, a global hotkey with graceful failure, and an OS-level single-instance lock; built, linted, tested and RSS-reported in the `budget` job.

**Blocked by:** 03

**Status:** ready-for-agent

**Spec:** `.scratch/step-1e/spec.md`, "Tray Helper" and "Budget measurement"; notes decisions 4, 5, 9, 13, 15, 17, 18.

Acceptance criteria:
- [ ] `crates/traction-tray` (AGPLv3) listed in root `[workspace] exclude`; own `Cargo.toml`/`Cargo.lock` with explicit versions; no dependency on `traction-daemon`; `cargo … --workspace` still needs no GTK headers (verify locally that `cargo metadata` at the root does not include it).
- [ ] Pure menu model with unit tests for Tracking, Paused(until), Paused(until Resume) and Offline: labels, enabled flags (Resume only while paused; every Pause/Resume item disabled while Offline), icon state. Quit Tray exits the helper only.
- [ ] Bus client: reads `<data dir>/daemon.token`; refresh on startup, on menu open, every 30 s, and immediately from each Pause/Resume reply; unreachable → Offline, retried only at the next tick or menu open, logged once per transition, never panics. Tests against a real daemon from `TRACTION_DAEMON_BIN` (required in the `budget` job via an env flag; elsewhere an explicit reason-coded skip), including a stopped-daemon test.
- [ ] Hotkey via `global-hotkey`: default `Ctrl+Alt+Shift+P` / macOS `Cmd+Opt+Shift+P`, overridable via `[tray] hotkey`; toggle Tracking→Pause 30m, Paused→Resume, Offline→no-op; any registration error logs `hotkey_unavailable` once and continues (tested by forcing a registration failure).
- [ ] OS-level lock on `<data dir>/tray.lock` (crash-safe, like `src/lock.rs`); second instance exits 0 with one line; tested.
- [ ] Linux: build without `libxdo` if `tray-icon`/`muda` allow; document the exact apt packages.
- [ ] `budget` job extended: Linux apt packages, tray fmt/clippy/test (with `TRACTION_DAEMON_BIN` pointing at the release daemon), release build, `traction-budget --tray <path>` so the helper's RSS/CPU appear in the report (reported, not gated). `rust` job unchanged.
- [ ] Local macOS run: helper numbers pasted into Comments.

**Files likely touched:** root `Cargo.toml` (`exclude`), `crates/traction-tray/**`, `crates/traction-daemon/src/bin/traction-budget.rs` (wire `--tray` if stubbed), `.github/workflows/ci.yml`.

**Verification:** every cargo call with `CARGO_TARGET_DIR=~/.cache/traction-cargo-target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. TDD, red first. No mocks of core mechanics. No raw content in any table or payload. Commit on `step-1e-controls`; never stage `.env`; never `git push`. Tray crate too: `cargo fmt --manifest-path crates/traction-tray/Cargo.toml -- --check && cargo clippy --manifest-path crates/traction-tray/Cargo.toml --all-targets -- -D warnings && cargo test --manifest-path crates/traction-tray/Cargo.toml` (same env vars).

## Comments
