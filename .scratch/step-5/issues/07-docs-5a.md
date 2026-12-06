# 07: [5a] Docs 5a

**What to build:** Docs reflect 5a: scope deviations, new glossary terms, protocol shapes and the signed-fields-only stretch decision.

**Slice:** 5a

**Blocked by:** 06

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, Documentation changes table (rows tagged 5a), Step 5 scope deviations, Open question 3 resolution.

Acceptance criteria:
- [ ] `docs/steps.md` records the four Step 5 scope deviations at the top of Step 5.
- [ ] `GLOSSARY.md` adds Anomaly Pin, Zero-Change Stretch, Impossible Offline Cloud Session.
- [ ] `docs/protocol.md` documents the new `WorkBucket` fields, `traction-rules/2` and its coexistence rule with rules/1, the audit report and pin shapes, and the `not_linked` / `repo_not_public` / `github_unavailable` codes.
- [ ] `docs/adr/0008-...` (or an ADR 0005 extension) records Zero-Change Stretch from signed fields only and retiring `long_run_without_marks`.
- [ ] `docs/roadmap.md` 5a-5c rows match the spec and the order `5a -> 1d -> 5b -> 5c`.
- [ ] Stop for human sign-off on the 5a slice (do not start 5b); record evidence in the spec Comments.

**Files likely touched:** `docs/steps.md`, `GLOSSARY.md`, `docs/protocol.md`, `docs/adr/`, `docs/roadmap.md`.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments

- Done (docs only, no code). `docs/steps.md`: four scope deviations at the top of Step 5 (no Exit Gate box ticked). `GLOSSARY.md`: Anomaly Pin, Zero-Change Stretch, Impossible Offline Cloud Session. `docs/protocol.md`: `traction-rules/2` and its coexistence rule, `file_mutations` / `agent_cloud_sec`, eligibility codes (`not_linked`, `repo_not_public`, `github_unavailable`), `submission_audits` report, pin shape and table, `[heuristic]` / `[github]` keys. `docs/adr/0008-zero-change-stretch-from-signed-fields.md`. `docs/roadmap.md` 5a-5c rows and the order `5a -> 1d -> 5b -> 5c`.
- Stop: human sign-off on slice 5a is required before 5b. Evidence for the sign-off is the slice-5a tickets 01-06 comments and CI on all 3 OSes (Postgres tests Linux only, ADR 0006). The spec has no Comments section; this note stands in for it.

- 2026-12-02: Human sign-off on slice 5a approved (502 vs 503 at start/complete, repo_visibility_changed stamped on start/complete/sync, long_run_without_marks retired per ADR 0008, initial heuristic thresholds). Proceeding to 5b.
