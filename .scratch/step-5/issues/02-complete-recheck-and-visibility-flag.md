# 02: [5a] Complete recheck and visibility flag

**What to build:** `complete` re-checks repo visibility before verification, fails closed when GitHub is unreachable, and a later `sync` that finds the repo private raises a reviewer-visible `repo_visibility_changed` flag without changing anything else.

**Slice:** 5a

**Blocked by:** 01

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5a-1 (third and fourth bullets), user story 4, Architecture invariants (Eligibility is not Triage).

Acceptance criteria:
- [ ] `POST /v1/bundles/{id}/complete` re-checks with the installation token before verification; if private it returns `repo_not_public` and the bundle stays `pending` (retry within expiry after making it public is tested).
- [ ] If the live check fails (rate limit, outage, 5xx) `complete` returns a retryable `github_unavailable` with `Retry-After`; it never passes silently and never marks the bundle failed.
- [ ] After a successful submission, a `sync` that finds the repo private stores `repo_visibility_changed` on the submission (a stored flag, ready to be embedded in the audit report by ticket 06); the Triage colour and reasons are unchanged and nothing is revoked.
- [ ] Postgres tests: flip-to-private refusal, outage fail-closed, flag set after sync with colour unchanged.

**Files likely touched:** `crates/traction-server/src/` (complete handler, github client, migrations), `crates/traction-server/tests/postgres_submission.rs` or `postgres_eligibility.rs`.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments

- Done: `complete` always re-checks live (`ensure_submittable_live`); `repo_not_public` (422) leaves the bundle `pending`; any failed live check is `503 github_unavailable` with `Retry-After` (rate-limit reset, else 30 s). Migration 0007 adds `bundles.repo_visibility_changed_at_ms`; any private answer (sync, or a start/complete check) stamps the user's submitted bundles of the Project and its aliases, nothing else changes. Test rigs that complete a bundle now run a fake GitHub. Tests in `postgres_submission.rs`.
