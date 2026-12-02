# 12: [5b] Project db exporter trait and json audit

**What to build:** A `ProjectDbExporter` trait exists with a default `JsonAuditExporter` producing a value-free structured audit report on demand and to an optional directory.

**Slice:** 5b

**Blocked by:** 11

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5b-4 (trait, export record, `JsonAuditExporter`, idempotence), user stories 15, 20.

Acceptance criteria:
- [ ] `ProjectDbExporter` trait (export record in, success or retryable/terminal error out) in `traction-server`; export record is a plain serializable struct holding Logged and approved hours, latest Verdict and reason codes, Triage colour and reasons, public repo URL, verification result and failure code, engine id and rubric version.
- [ ] No paths, usernames, device ids, notes, Frame pixels or Timeline Marks: a canary test asserts it.
- [ ] `GET` by a reviewer or Fraud Squad role returns the JSON; optional `[export]` directory writes it; works with no network, no Jev, no R2.
- [ ] Export runs for the latest `approve`/`deflate` only; a `flag` appears in the JSON audit report only; repeated export of the same latest Verdict is idempotent.

**Files likely touched:** `crates/traction-server/src/export/`, config, routes, `crates/traction-server/tests/`.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments
