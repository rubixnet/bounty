# 17: [5c] Attack 3 forked daemon and static frames

**What to build:** Attack 3 (forked daemon forging `hid_valid` with static or blank Frames) is detected, including a new deterministic static/duplicate Frame check.

**Slice:** 5c

**Blocked by:** 10

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5c table row 3 (including the probable gap), Architecture invariants.

Acceptance criteria:
- [ ] Red test first: a self-consistently signed forged chain with blank/static/duplicate WebP Frames submitted to the real server must produce a pin. It fails before the check exists.
- [ ] Add a pure check over verified Frame pixels at `complete`: duplicate `frame_hash` runs and near-uniform images, producing an Anomaly Pin (new pin kind in `traction-core`, thresholds in `[heuristic]` config) and the matching reason code. Never reads or stores raw pixels beyond the in-memory check.
- [ ] Also assert `self_built` Yellow, and `frame_timing_mismatch` when the server-seeded Capture Nonce schedule is not reproduced.
- [ ] Legitimate varied Frames (Project A fixture) produce no such pin.

**Files likely touched:** `crates/traction-server/src/` (frame check, audit, config), `crates/traction-core/src/` (pin kind), `crates/traction-server/tests/redteam_attack3.rs`.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments
