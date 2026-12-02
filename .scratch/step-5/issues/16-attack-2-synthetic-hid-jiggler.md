# 16: [5c] Attack 2 synthetic hid jiggler

**What to build:** Attack 2 (HID jiggler) is detected: Linux X11 via `injected_hid_detected`, macOS and Windows via the substitute signals.

**Slice:** 5c

**Blocked by:** 10

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5c table row 2, Open question 2, 5c testing seams.

Acceptance criteria:
- [ ] Linux X11: real Presence Sensor under `xdotool`; assert `injected_hid_detected` (Red/Yellow share rule) and a synthetic-HID pin in the reviewer first-load list. Runners without a display skip with an explicit, reported, reason-coded skip, never a silent pass.
- [ ] macOS and Windows: assert no Outcome Anchor so no Credited Time, Zero-Change Stretch pin, and cadence/switch-rate rollup signal; do not claim `injected_hid_detected` there (`docs/protocol.md` 2b).
- [ ] OS-gated tests run on each OS in CI; the server part runs on Linux. Gaps fixed red-first.

**Files likely touched:** `crates/traction-daemon/tests/`, `crates/traction-server/tests/redteam_attack2.rs`, CI workflow if the X11 job needs wiring.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments
