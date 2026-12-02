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

Built `crates/traction-server/src/export/` (`ProjectDbExporter` trait with `Retryable`/`Terminal` errors, plain `ExportRecord`, pure `build_record`, `JsonAuditExporter`), `GET /v1/review/submissions/{id}/export` (reviewer/admin session), `[export] dir` config. After an `approve`/`deflate` Verdict is stored the JSON file `<bundle_id>.json` is written (temp + rename, so repeats are byte-identical); a `flag` writes no file and appears in the GET only. Export failure is logged and never undoes the Verdict. Canary test covers note, path, username, device id/label and user ids. Deviations: the `ExportRecord` omits `project_id`; `logged_hours` = `submitted_sec` (2 decimals); a file already written is left in place if a later Verdict is a `flag`; no retry queue (the trait only reports retryable vs terminal).

Review fixes: a later `flag` now removes a stale `<id>.json` (approve -> flag -> approve covered by a test); the temp file name is unique per write, fsynced before rename, and the directory is fsynced on Unix. The earlier deviation about leaving the file in place is superseded. "Fraud Squad role" maps to the existing reviewer allowlist plus admin via `session_viewer`; no separate role exists.
