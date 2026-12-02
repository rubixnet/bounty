# 13: [5b] Unified projects db exporter stub

**What to build:** A config-gated `UnifiedProjectsDbExporter` maps approved submissions to Airtable fields, with real request building and error handling tested against a local Airtable-shaped server.

**Slice:** 5b

**Blocked by:** 12

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5b-4 (`UnifiedProjectsDbExporter`, field names and caveats), Open question 4, Sources.

Acceptance criteria:
- [ ] Off by default; enabled by config; token only from env or a referenced file (never inline).
- [ ] `[export.unified_projects_db]` maps logical name to Airtable field name or ID, defaulting to `Hours Spent`, `Code URL`, `Approved At`, `YSWS-Name`; never ticks `Automation - Submit to Unified YSWS`.
- [ ] Tests against a local HTTP server shaped like the Airtable API: field mapping, auth header, idempotent upsert on repeat, retryable (429/5xx) vs terminal (4xx) errors; runs on all OSes.
- [ ] The record sent holds no paths, usernames, notes or marks (canary reuse); only approve/deflate Verdicts export.
- [ ] Ticket Comments restate that field names are unverified against the live base.

**Files likely touched:** `crates/traction-server/src/export/`, config, `crates/traction-server/tests/`.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments
