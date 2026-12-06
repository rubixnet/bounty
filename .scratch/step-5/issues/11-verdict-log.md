# 11: [5b] Verdict log

**What to build:** Reviewers record append-only Verdicts (approve, deflate, flag) with reason codes and an optional note, and the latest Verdict wins.

**Slice:** 5b

**Blocked by:** 09

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5b-3, user stories 11-14, Policy constants (note cap 2000).

Acceptance criteria:
- [ ] Append-only `verdicts` table; no update or delete route exists (test). Kinds `approve`, `deflate` (`approved_sec < submitted_sec`, else rejected), `flag`; closed-enum reason codes covering at least `verified_clean`, `zero_change_stretch`, `impossible_offline_cloud_session`, `synthetic_input`, `chain_failure`, `repo_visibility_changed`, `visual_proof_failure`, `other_reviewed`.
- [ ] Optional note capped at `[review]` 2000 chars, stored for the Fraud Squad and never returned by export paths.
- [ ] Latest Verdict wins in the list and detail views; history remains visible. Verdict state machine is a pure function (all OSes).
- [ ] A reviewer cannot Verdict their own submission (user id, aliases resolved).
- [ ] Writes need session + CSRF + `Origin` check (ticket 08); the UI gains the Verdict form and history.
- [ ] A test asserts `work_buckets`, Anchors and the Triage decision are byte-identical before and after a Verdict.

**Files likely touched:** `crates/traction-server/src/review/`, migrations, `crates/traction-server/assets/review/*`, tests.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments

Resolved (ticket 11). Migration 0012 `verdicts` (BIGSERIAL id, kind CHECK, closed-enum `reasons` CHECK, `approved_sec` only for `deflate`, `note`, an UPDATE-refusing trigger). Pure `verdict.rs` (reason codes, `validate`, `state_of`: highest id wins) runs on all OSes. `[review] note_max_chars` (default 2000, characters). Routes: `GET`/`POST /v1/review/submissions/{id}/verdicts` (POST via `write_viewer`: session + CSRF + `Origin`); no PUT/PATCH/DELETE route exists (tested over a raw socket). `deflate` needs `approved_sec < submitted_sec` (422 `approved_sec_not_below_submitted`); at least one reason is required; unknown kinds, reasons or fields are 422 `bad_verdict`. Self-review is 403 `self_review` (owner user id equals the reviewer's; aliases only merge Projects within one user, so they never change the owner id). List and detail now carry the latest `verdict_state` (`unreviewed`/`approved`/`deflated`/`flagged`) and the detail carries the history newest first; `?unreviewed=true` filters in SQL so paging stays correct. The note is returned only on reviewer routes (no export path exists yet; ticket 12 must not read it). The review page gained a Verdict panel (form + history, `textContent`-only DOM, CSP unchanged). Tests: `tests/postgres_verdicts.rs` (7, incl. work_buckets/anchors/triage byte-identical snapshot) and `verdict.rs` unit tests (7).
