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

Built: attack 2 server test (`redteam_attack2.rs`, X11 and reduced-tier shapes) and daemon test (real xdotool sensor test with `TRACTION_REQUIRE_X11`, reduced-tier signed-bucket test, macOS/Windows real sensor never claims injection). Gap found red-first and fixed: the `red_injected_share` rule read injected Human Active Time, which a flagged minute never has, so `injected_hid_detected` never fired in the engine (the pin did); the share now uses the injected minutes' signed time (`heuristic::injected_share`). CI: Linux job sets `TRACTION_REQUIRE_X11=1`; macOS/Windows surface the reason-coded real-jiggler skip. Deviation: the server test seeds the Presence Minutes each backend writes under a jiggler; the real sensor under xdotool is proven in the daemon test (needs ~3 min wall clock; cannot run on macOS).
