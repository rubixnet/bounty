# 05: User-space auto-start for daemon and Tray Helper

**What to build:** `traction-daemon install autostart` and `uninstall autostart` for all 3 OSes, never needing admin and never prompting for Screen Recording.

**Blocked by:** 04

**Status:** ready-for-agent

**Spec:** `.scratch/step-1e/spec.md`, "Auto-start"; notes decisions 6, 17.

Acceptance criteria:
- [ ] Windows: HKCU Run values `Traction Daemon` and `Traction Tray` (quoted absolute paths); `--windows-run-key` override for tests.
- [ ] macOS: `dev.traction.daemon.plist` (`RunAtLoad`, `KeepAlive` on crash only) and `dev.traction.tray.plist` (`LimitLoadToSessionType` = `Aqua`) under the LaunchAgents dir; `launchctl bootstrap gui/<uid>` unless `--no-load`; `plutil -lint` passes in tests.
- [ ] Linux: `systemd --user` unit `traction-daemon.service` (`Restart=on-failure`), `systemctl --user enable --now` unless `--no-load`; XDG autostart `traction-tray.desktop`; `systemd-analyze verify` when available, explicit skip otherwise.
- [ ] `--tray-program`; default is `traction-tray` next to the daemon binary; if absent, daemon entry only plus a warning.
- [ ] Idempotent; every entry carries a Traction marker; uninstall removes only marked entries and reports (does not delete) a foreign entry with the same name; never requests elevation.
- [ ] No Screen Recording path: installed commands carry no `visual-proof` args, visual proof is still disabled after install, the autostart module does not depend on `capture`; tested.
- [ ] All tests write to temp roots (overridable home/config paths) and `--no-load`; never touch the real user's login items.

**Files likely touched:** new `src/install/autostart.rs` (+ per-OS submodules), `src/install/mod.rs`, `src/main.rs`, new `tests/install_autostart.rs`.

**Verification:** every cargo call with `CARGO_TARGET_DIR=~/.cache/traction-cargo-target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. TDD, red first. No mocks of core mechanics. No raw content in any table or payload. Commit on `step-1e-controls`; never stage `.env`; never `git push`. Tray crate too: `cargo fmt --manifest-path crates/traction-tray/Cargo.toml -- --check && cargo clippy --manifest-path crates/traction-tray/Cargo.toml --all-targets -- -D warnings && cargo test --manifest-path crates/traction-tray/Cargo.toml` (same env vars).

## Comments
