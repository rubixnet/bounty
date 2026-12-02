# 01: [5a] Eligibility refusal at upload start

**What to build:** Submission Eligibility (ADR 0002) is enforced at `POST /v1/bundles`: an unlinked or private-repo Project is refused with `422` and a value-free code before anything is presigned, and the daemon `submit` command explains it.

**Slice:** 5a

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5a-1 (first, second and last bullets), Architecture invariants, Policy constants (staleness 15 min), user stories 1-3.

Acceptance criteria:
- [ ] `linked_repos` gains `repo_private` (bool) and `checked_at_ms` via a migration; the link call stores both, reading `private` from the GitHub repo response (extend the repo-access call, which today reads only `id`, `full_name`, push access).
- [ ] `POST /v1/github/projects/{id}/sync` refreshes both columns.
- [ ] `POST /v1/bundles` returns `422 not_linked` when no `linked_repos` row exists for user+Project (aliases resolved), and `422 repo_not_public` when `repo_private` is true, or when the stored check is older than `[github]` staleness bound and the live re-check says private. Nothing is presigned and no bundle row exists on refusal.
- [ ] Refusal body holds only the code (no repo name, path, user). It is never a Triage reason.
- [ ] Private and unlinked Projects remain fully tracked and owner-visible (existing timeline/totals tests still pass).
- [ ] Daemon `submit` maps both codes to readable messages (unit test on the error mapping with the real error shape).
- [ ] Postgres tests (Linux): `not_linked`, `repo_not_public`, stale-check re-check path, happy path still succeeds; GitHub is the existing local test HTTP server extended with `private: true/false` replaying recorded responses.

**Files likely touched:** `crates/traction-server/src/` (github client, bundles handler, migrations, config `[github]`), `crates/traction-server/tests/postgres_submission.rs` (or a new `postgres_eligibility.rs`), `crates/traction-daemon/src/` submit command.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments

- 5a-1 built: migration 0006_repo_visibility.sql; RepoAccess.private (required, fails closed); [github] check_staleness_sec (900); link/sync store repo_private + checked_at_ms; POST /v1/bundles calls github_api::ensure_submittable (aliases resolved, stale check redone live with the installation token, live failure fails closed as github_unavailable); daemon refusal_message explains both codes. Postgres tests live in postgres_ecosystem.rs; submission and e2e suites now link a public repo first.
