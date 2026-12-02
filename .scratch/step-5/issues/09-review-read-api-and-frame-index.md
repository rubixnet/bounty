# 09: [5b] Review read api and frame index

**What to build:** Reviewers can list submissions and read one submission's audit report, pins, timeline, Frame index and a hash-verified Frame over `/v1/review/`.

**Slice:** 5b

**Blocked by:** 08

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5b-1 (read API and Frames bullets), Out of scope (no pixel copy).

Acceptance criteria:
- [ ] At `complete` the server stores a Frame index (id, hash, `captured_at_ms`, trigger, redacted/expired state) from the verified bundle (migration).
- [ ] `GET /v1/review/submissions` lists colour, reasons, hours, pin count, Verdict state (placeholder `unreviewed` until ticket 11) with colour and unreviewed filters.
- [ ] Per-submission endpoints return the audit report with ranked pins and flags, the timeline in the existing minute shape (marks labelled `unsigned`), and the Frame index.
- [ ] A Frame endpoint re-opens the stored blob in memory, rechecks the Frame hash and serves the image; a tampered or missing blob returns an explicit `frame_unverified` state, never the image (Postgres/blob test).
- [ ] All endpoints are reviewer-session gated (ticket 08); owner paths/usernames visibility unchanged; no new raw content (canary).

**Files likely touched:** `crates/traction-server/src/` (review routes, frames, migrations), `crates/traction-server/tests/postgres_review.rs`.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments
