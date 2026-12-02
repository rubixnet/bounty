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

Built `UnifiedProjectsDbExporter` (`export/airtable.rs`) behind `ProjectDbExporter`, off by default (`[export.unified_projects_db] enabled`). It sends one `PATCH /v0/{base}/{table}` with `performUpsert` (merge on `Code URL`, or on an optional `submission_key` field holding the bundle id, for one record per submission); token only from `token_env` / `token_file` (an inline `token` fails config load); the base must be https (http on loopback only). Fields are config-mapped (`hours_spent`, `code_url`, `approved_at`, `ysws_name`), defaulting to `Hours Spent`, `Code URL`, `Approved At`, `YSWS-Name`; `Automation - Submit to Unified YSWS` is never written. Errors: 408/429/5xx and no connection are retryable, other 4xx terminal (only Airtable's error `type` is kept, never the token or message). Records that are not approve/deflate, or lack approved hours or a public repo URL, are a terminal error with no request. Tests: `tests/airtable_export.rs` (local Airtable-shaped server in `tests/common/airtable.rs`, all OSes) and three canary/idempotence/outage tests in `tests/postgres_verdicts.rs`.

**Field names are unverified against the live Hack Club base** (spec Open question 4; names come from the public `airbridge` config, hyphens may be en dashes, the live base may use field IDs). Confirm with Hack Club before enabling.

Decisions and deviations:
- A later `flag` after an exported approve/deflate does NOT delete or edit the Airtable record (shared human-edited base; the spec does not ask for deletion). It differs from ticket 12's JSON retract on purpose; the server logs that the earlier record stays for a human to review. A re-approve updates the same record through the upsert.
- No retry queue: a retryable failure is logged and the Verdict stays stored; posting a Verdict again re-exports.
- Default merge on `Code URL` means two submissions of one repo share a record unless `submission_key` is set.
- An enabled exporter without a token, base id or program refuses server start.

Review fix: a later `flag` leaves an already-exported Airtable record untouched; a human must review it (the server logs it). Config now refuses any mapped field whose normalised name (trim, case, whitespace, hyphen/en/em dash) is `Automation - Submit to Unified YSWS`; field IDs cannot be checked. `submission_key` docs say shared-repo or multi-program deployments should set it.
