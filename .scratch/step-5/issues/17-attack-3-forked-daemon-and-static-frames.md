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

Built (5c): `crates/traction-server/tests/redteam_attack3.rs` (real daemon forging scheduled Frames on never-issued nonces: blank, and one frozen screenshot repeated; plus a legitimate varied-Frame control). Red first: both forged cases failed with reasons `["self_built","frame_timing_mismatch"]` only (no static check). New `frame_static` module (decodes with `image-webp`, in memory, keeps only counts in `TriageInput.frame_static`), `PinKind::StaticFrames`, reason `static_frames`, `[heuristic] static_frame_share=0.50`, `static_frame_min_frames=4`, `static_frame_max_luma_stddev=2.0` (validated). Duplicates are by decoded-pixel SHA-256 (frame_hash is salted per Frame so it never repeats for fresh captures) or a repeated `frame_hash`. Yellow only, never Red. `self_built` and `frame_timing_mismatch` are asserted as first-paint pins. `docs/protocol.md` updated. Deviation: the pin is not asserted #1 (it ties with the others on magnitude); it is asserted present as a yellow pin on first paint.

Fix (review, evasion): `frame_static::check` used `break` on the first Frame over the pixel budget, so one oversize legal Frame hid later blank Frames. It now `continue`s, and `FrameStatic.skipped_frames` (serde default; over budget, oversize, animated, undecodable) is surfaced in `TriageInput.frame_static`. Choice: document the count only, no new reason code or Yellow pin (smallest change; the count is visible to reviewers in the triage input). Test: an oversize Frame first followed by 5 blank Frames still counts all 5 as static.
