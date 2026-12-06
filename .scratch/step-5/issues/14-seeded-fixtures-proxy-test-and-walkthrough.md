# 14: [5b] Seeded fixtures proxy test and walkthrough

**What to build:** Two seeded multi-hour Projects (real struggle, scripted loop) built through the real daemon and server back an automated first-load proxy test and a human-run timed walkthrough script.

**Slice:** 5b

**Blocked by:** 10, 11

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5b-5, user stories 23, Gate 2 (walkthrough), 5b testing seams. The live OpenCode loop is deferred to ticket 18 (needs 1d); the seeded loop shape does not need 1d.

Acceptance criteria:
- [ ] Fixture builder drives real daemon events, real signing and Anchors into a real server (no hand-written rows skipping verification): Project A with mixed prompts, failing-then-passing loops, Manual Work edits, commits and varied cadence; Project B with machine-regular cadence, Agent Compute with little human input, long Zero-Change Stretches, no human commits and a cloud-harness offline segment.
- [ ] Proxy test (Linux): Project B's top-ranked pin is in the first-paint payload/markup with no interaction; Project A shows no red pin. Asserted without an npm toolchain.
- [ ] `docs/` walkthrough script: reviewer steps, stopwatch protocol (start at review URL open, stop when the reviewer names the scripted-loop Project and why), unfamiliar-reviewer criteria, empty result table. The human runs it; do not fabricate a result.
- [ ] Stop for human sign-off on 5b (do not start 5c).

**Files likely touched:** `crates/traction-server/tests/` (fixtures, proxy test), possibly a shared test-support module, `docs/walkthrough-step-5.md`.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments

Built `tests/common/review_fixtures.rs` (A real struggle, B scripted loop; raw events, presence and commits seeded into each real daemon DB, then real finalizer under traction-rules/2, real sync/Anchors, `submit_project`) and `tests/review_proxy.rs`. B top pin is impossible_offline_cloud_session (also zero_change_stretch); A has no red pin. Added `docs/walkthrough-step-5.md` with an empty result table. Deviation: events go straight into the daemon SQLite tables (as e2e_daemon.rs does), not via the HTTP bus. Live OpenCode loop deferred to ticket 18.

- 2026-12-02: Human sign-off on slice 5b approved. Confirmed decisions: `submitted_sec` is an upper bound (per-minute min(human_active + agent_compute, 60)); a later `flag` deletes the JSON audit file but leaves an exported Airtable record untouched and logs it for human review; `Code URL` is the default Airtable merge key (`submission_key` for shared-repo/multi-program deployments); reviewer sign-in entry is `GET /auth/review`; the 48 h fixture `max_anchor_lag_ms` override stays, with an injectable server clock tracked in `.scratch/step-5/review-nits.md`. 5c (tickets 15-19) waits for 1d-ii OpenCode to merge.
