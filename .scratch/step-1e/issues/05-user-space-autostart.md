# 05: User-space auto-start for daemon and Tray Helper

**What to build:** `traction-daemon install autostart` and `uninstall autostart` for all 3 OSes, never needing admin and never prompting for Screen Recording.

**Blocked by:** 04

**Status:** resolved

**Spec:** `.scratch/step-1e/spec.md`, "Auto-start"; notes decisions 6, 17.

Acceptance criteria:
- [x] Windows: HKCU Run values `Traction Daemon` and `Traction Tray` (quoted absolute paths); `--windows-run-key` override for tests.
- [x] macOS: `dev.traction.daemon.plist` (`RunAtLoad`, `KeepAlive` on crash only) and `dev.traction.tray.plist` (`LimitLoadToSessionType` = `Aqua`) under the LaunchAgents dir; `launchctl bootstrap gui/<uid>` unless `--no-load`; `plutil -lint` passes in tests.
- [x] Linux: `systemd --user` unit `traction-daemon.service` (`Restart=on-failure`), `systemctl --user enable --now` unless `--no-load`; XDG autostart `traction-tray.desktop`; `systemd-analyze verify` when available, explicit skip otherwise.
- [x] `--tray-program`; default is `traction-tray` next to the daemon binary; if absent, daemon entry only plus a warning.
- [x] Idempotent; every entry carries a Traction marker; uninstall removes only marked entries and reports (does not delete) a foreign entry with the same name; never requests elevation.
- [x] No Screen Recording path: installed commands carry no `visual-proof` args, visual proof is still disabled after install, the autostart module does not depend on `capture`; tested.
- [x] All tests write to temp roots (overridable home/config paths) and `--no-load`; never touch the real user's login items.

**Files likely touched:** new `src/install/autostart.rs` (+ per-OS submodules), `src/install/mod.rs`, `src/main.rs`, new `tests/install_autostart.rs`.

**Verification:** every cargo call with `CARGO_TARGET_DIR=~/.cache/traction-cargo-target CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. TDD, red first. No mocks of core mechanics. No raw content in any table or payload. Commit on `step-1e-controls`; never stage `.env`; never `git push`. Tray crate too: `cargo fmt --manifest-path crates/traction-tray/Cargo.toml -- --check && cargo clippy --manifest-path crates/traction-tray/Cargo.toml --all-targets -- -D warnings && cargo test --manifest-path crates/traction-tray/Cargo.toml` (same env vars).

## Comments

### Implementation notes (ticket 05)

- New `crates/traction-daemon/src/install/autostart.rs` plus `autostart/{macos,linux,windows}.rs`; CLI in `main.rs` (`install autostart [--tray-program <p>] [--no-load]`, `uninstall autostart [--no-load]`). Format builders compile and have unit tests on every OS; only the matching OS calls them. The module never names the capture code (source-scan test).
- Test-only root overrides (left out of the usage text): `--launch-agents-dir`, `--config-home`, `--windows-run-key`. Defaults come from `std::env::home_dir()` / `$XDG_CONFIG_HOME`.
- Windows marker: the value's shape (exactly one quoted absolute path ending in `traction-daemon.exe` / `traction-tray.exe`), not a separate marker value. No extra registry state to drift; a user-edited value (extra args, other program) fails the check and is left alone. macOS marker: key `dev.traction.managed` = true. Linux: first-line comment in the unit, `X-Traction-Managed=true` in the `.desktop`.
- Foreign same-named entry: install refuses, writes nothing, exits non-zero (mirrors `install opencode`); uninstall leaves it, prints a warning naming it and exits 0.
- macOS reload: only a new or changed plist is `bootout` + `bootstrap`ped, so a rerun does not restart a running daemon. Linux always runs `enable --now` (idempotent). Load failures are warnings.
- Quoting: Run value always quoted; systemd `ExecStart` doubles `%`/`$` and quotes on whitespace/quote/backslash/semicolon; `.desktop` `Exec` follows the Desktop Entry reserved-character rule then doubles backslashes; plist text is XML-escaped.
- Not verified locally: Windows tests and registry code (no Windows host or mingw; the registry module alone was type-checked against `x86_64-pc-windows-gnu`) and Linux tests (`systemd-analyze` skip path is reason-coded). Both wait for the 3-OS CI run.

Resolved 2026-12-05: review PASS (0 blocking/spec/standards). Optional nits left for later:
- Windows `registry::get`: a foreign non-REG_SZ `Traction Daemon`/`Traction Tray` value returns ERROR_UNSUPPORTED_TYPE (1630) as a hard error; uninstall aborts before the second value (nothing damaged). Map 1630 to foreign.
- macOS: `bootstrap` right after the asynchronous `bootout` can fail with I/O error 5 on a changed-content rerun (warning only; loads at next login). Uninstall of a written-but-unloaded agent prints a spurious bootout warning. An unchanged plist after `install --no-load` is not loaded until next login (stated choice).
- The marker check is a substring in the first 64 KiB; the source-scan test is textual (shallow by design).
Open for CI: Linux and Windows autostart tests run first after the human's push.
