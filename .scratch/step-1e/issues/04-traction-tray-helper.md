# 04: `traction-tray` helper crate

**What to build:** the Tray Helper: a separate `crates/traction-tray` binary outside the workspace with menu, three icon states, offline handling, a global hotkey with graceful failure, and an OS-level single-instance lock; built, linted, tested and RSS-reported in the `budget` job.

**Blocked by:** 03

**Status:** resolved

**Spec:** `.scratch/step-1e/spec.md`, "Tray Helper" and "Budget measurement"; notes decisions 4, 5, 9, 13, 15, 17, 18.

Acceptance criteria:
- [x] `crates/traction-tray` (AGPLv3) listed in root `[workspace] exclude`; own `Cargo.toml`/`Cargo.lock` with explicit versions; no dependency on `traction-daemon`; `cargo … --workspace` still needs no GTK headers (verify locally that `cargo metadata` at the root does not include it).
- [x] Pure menu model with unit tests for Tracking, Paused(until), Paused(until Resume) and Offline: labels, enabled flags (Resume only while paused; every Pause/Resume item disabled while Offline), icon state. Quit Tray exits the helper only.
- [x] Bus client: reads `<data dir>/daemon.token`; refresh on startup, on menu open, every 30 s, and immediately from each Pause/Resume reply; unreachable → Offline, retried only at the next tick or menu open, logged once per transition, never panics. Tests against a real daemon from `TRACTION_DAEMON_BIN` (required in the `budget` job via an env flag; elsewhere an explicit reason-coded skip), including a stopped-daemon test.
- [x] Hotkey via `global-hotkey`: default `Ctrl+Alt+Shift+P` / macOS `Cmd+Opt+Shift+P`, overridable via `[tray] hotkey`; toggle Tracking→Pause 30m, Paused→Resume, Offline→no-op; any registration error logs `hotkey_unavailable` once and continues (tested by forcing a registration failure).
- [x] OS-level lock on `<data dir>/tray.lock` (crash-safe, like `src/lock.rs`); second instance exits 0 with one line; tested.
- [x] Linux: build without `libxdo` if `tray-icon`/`muda` allow; document the exact apt packages.
- [x] `budget` job extended: Linux apt packages, tray fmt/clippy/test (with `TRACTION_DAEMON_BIN` pointing at the release daemon), release build, `traction-budget --tray <path>` so the helper's RSS/CPU appear in the report (reported, not gated). `rust` job unchanged.
- [x] Local macOS run: helper numbers pasted into Comments.

**Files likely touched:** root `Cargo.toml` (`exclude`), `crates/traction-tray/**`, `crates/traction-daemon/src/bin/traction-budget.rs` (wire `--tray` if stubbed), `.github/workflows/ci.yml`.

**Verification:** every cargo call with `CARGO_TARGET_DIR=~/.cache/traction-cargo-target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. TDD, red first. No mocks of core mechanics. No raw content in any table or payload. Commit on `step-1e-controls`; never stage `.env`; never `git push`. Tray crate too: `cargo fmt --manifest-path crates/traction-tray/Cargo.toml -- --check && cargo clippy --manifest-path crates/traction-tray/Cargo.toml --all-targets -- -D warnings && cargo test --manifest-path crates/traction-tray/Cargo.toml` (same env vars).

## Comments

### Ticket 04 implementation notes (2026-12-05, local macOS aarch64, release, `CARGO_PROFILE_RELEASE_DEBUG=0`)

**Crate:** `crates/traction-tray` (lib `traction_tray` + bin `traction-tray`), excluded from the workspace; `cargo metadata --no-deps` at the root lists only core/daemon/server. Deps: `tray-icon 0.28.0` (default feature `libappindicator` on Linux), `global-hotkey 0.11.0` (no default features), `tao 0.38.0` (no default features: no X11/D-Bus/raw-window-handle; the per-OS event loop), `serde_json 1.0.154`, `libc 0.2.191` (unix, `localtime_r`), `windows-sys 0.61.2` (windows, `Win32_System_Time`), dev `tempfile 3.27.0`. No `libxdo`: muda 0.22 has no xdo feature. Linux apt packages: `libgtk-3-dev libayatana-appindicator3-dev` (plus `xvfb` for tests; `pkg-config` is on the runner image).

**Idle numbers** (`traction-budget --tray`, 30 s warm-up, 60 s window, defaults, helper pointed at the measured daemon so it does its real poll):
- Daemon (gated `phys_footprint`): peak 5.85 MB (5,849,640 B), mean 5.81 MB; recorded `resident_size` peak 19.42 MB; CPU 39.8 ms / 60 s = 0.066%; pass.
- Tray Helper (reported, not gated): `phys_footprint` peak 10.50 MB (10,502,888 B), mean 10.40 MB; `resident_size` peak 47.46 MB (shared AppKit/GTK-free framework pages, as for the daemon); CPU 78.3 ms / 60 s = 0.13%.
- Permission prompts: launching the tray used `NSStatusItem` (tray-icon) and Carbon `RegisterEventHotKey` (global-hotkey) only, neither of which is TCC-gated; no Screen Recording, Accessibility or Input Monitoring API is touched. Run from a non-interactive shell, so not visually confirmed on screen; nothing in the code path can raise one.

**Choices not settled by the spec (conservative):**
1. `[tray] hotkey` lives in `<data dir>/config.toml` (no daemon config file existed); parsed by a tiny hand parser (no toml dep), string value in `global-hotkey` syntax, e.g. `ctrl+alt+shift+KeyP`. macOS default uses the `META` modifier (Cmd). An unparsable value is `hotkey_unavailable`.
2. Helper flags `--data-dir`, `--port`, `--socket-path` (same defaults as the daemon); `traction-budget --tray` now passes them so the helper is measured against the measured daemon, not offline.
3. Menu-open refresh (deviation from notes decision 15 on Linux only): on macOS and Windows a hover/click on the icon refreshes (rate-limited to 1 s). On Linux the appindicator backend emits no open event (muda 0.22 has no menu-show event; tray-icon keeps the `gtk::Menu` private; `ksni` would be a future route), so status refreshes every 30 s and from each Pause/Resume reply. A pause made via the CLI can therefore show stale enabled flags for up to 30 s; a Pause/Resume click still works because its reply corrects state.
4. Client timeout is 3 s (connect/read/write) rather than the CLI's 5 s, so Offline shows quickly; any failure (no token, 401, refusal, bad reply) is "Daemon offline" with a reason code in the one transition log line.
5. Bus calls run on one worker thread (never the UI thread); consecutive Refresh commands coalesce; the 30 s ticker only enqueues a Refresh, so a down daemon is tried once per tick or menu open.
6. If the tray icon itself cannot be created (e.g. no appindicator host), the helper logs `tray_unavailable` and keeps running with the hotkey. Linux with neither `DISPLAY` nor `WAYLAND_DISPLAY` exits 1 with a message instead of panicking in GTK init.
7. `tray.lock` uses std `File::try_lock` on every OS (flock / LockFileEx), not a named mutex; the data folder is created `0700` if the daemon has not. Lock tests run serially in-process because a fork can leak a held flock fd into a child for the instant before exec.
8. The Windows build is a GUI-subsystem program (no console window at login), so its one-line second-instance message is not asserted there; exit 0 is.
9. Tray release profile: `opt-level = "s"`, LTO, `panic = "abort"`, strip.
10. Not run here, so first seen in CI: the Linux/Windows builds of the tray (apt package list, `windows-sys` time call) and the `budget` job edits.

Resolved 2026-12-05: review PASS ([spec] Linux menu-open refresh recorded as a deviation; [standards] `command_for` moved into the library with tests, worker spawn failure degrades to Offline) fixed in 6400ced/079865f/f96bbf1; orchestrator re-review of the fixup diff. Open for CI: Linux/Windows tray builds and the extended `budget` job run first after the human's push; macOS permission-prompt absence was inferred from the APIs used, not watched on screen.
