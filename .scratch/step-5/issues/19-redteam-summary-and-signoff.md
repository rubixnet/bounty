# 19: [5c] Redteam summary and signoff

**What to build:** The attack summary table and every gap found and fixed are recorded for sign-off, with the walkthrough result slot linked.

**Slice:** 5c

**Blocked by:** 14, 15, 16, 17

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5c (summary bullet, walkthrough bullet), Gate items, Documentation changes (last row).

Acceptance criteria:
- [ ] `docs/` records attack, signal, pin kind, test name for attacks 2, 3, 4 (attack 1 row marked pending 1d until ticket 18 lands), plus each gap and its fix.
- [ ] Links the walkthrough result from ticket 14 as human-recorded; states plainly anything not yet run.
- [ ] Full workspace verification green; stop at the Step 5 Exit Gate for human sign-off.

**Files likely touched:** `docs/` (red-team summary), spec Comments.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments

Implementer note (Step 5c, ticket 19). Added `docs/redteam-step-5.md`: the attack table for attacks 1-4 (attack 1 recorded fully, since ticket 18 landed; all test names, reason codes and pin kinds read from the tests), attack 1's declared deviations (re-timed events, seeded idle Presence, npm fetch so not offline-hermetic, Project B' repeat skipped, reason-coded skip on macOS/Windows), the four gaps found and fixed with commits (`d5ac134`, `e7e82e2`, `718f535`, `cbb5a71`), remaining limitations from the T15-T17 nits, and the walkthrough slot. `docs/steps.md` Step 5 Exit Gate now only points at the summary; no Exit Gate box ticked.

Not supported by evidence, so left as is: the human timed walkthrough has NOT been run (result table in `docs/walkthrough-step-5.md` is empty, stated plainly in the summary). The Gate 1 and Gate 2 and Build checkboxes in `spec.md` stay unticked: they need Linux/macOS/Windows CI (the X11 test has only ever been compiled locally on macOS) and human sign-off. Local verification results are in the final report of this run.

Local verification (macOS, real Postgres 17 and real opencode, TRACTION_REQUIRE_DB=1 TRACTION_REQUIRE_OPENCODE=1): fmt and clippy clean; `cargo test --workspace` 1143 passed, 0 failed, 4 ignored across 96 "test result" lines (unit, integration, doc tests).
