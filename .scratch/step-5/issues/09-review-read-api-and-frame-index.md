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

Resolved (ticket 09). Migration 0011 `submission_frames` (Frame index, from the verified bundle at `complete`; none for a failed one). New `review_api.rs`: `GET /v1/review/submissions[?colour=&unreviewed=]`, `/submissions/{id}` (report, pins, flags), `/timeline` (reuses `views::timeline_json`, marks `unsigned`, defaults to the submission span), `/frames`, `/frames/{frame_id}` (blob re-opened in memory, Frame hash rechecked; mismatch or missing blob is 409 `frame_unverified`; redacted/expired are `REDACTED_BY_USER`/`EXPIRED` badges). All gated by `session_viewer`; device tokens get 401. `verdict_state` is the constant `unreviewed` until ticket 11. `submitted_sec` (revised after review) = per Project minute, min(Human Active + Agent Compute, 60 s) summed over the stored `minute_evidence` (fallback per slot: min(sum, minutes x 60)); no wall-clock hour yields more than an hour. No earlier server definition existed. Review fixes: frame route sends CSP `default-src 'none'; sandbox` + nosniff + no-store (tested); list takes `limit` (default 50, max 200, min 1) and `offset`, returns `next_offset`; 403 tested on every route; failed bundle listed with failure and no Frames. Tests in `postgres_submission.rs` (they need its bundle rig).
