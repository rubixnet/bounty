# 06: [5a] Audit report and anomaly pins at complete

**What to build:** A real daemon bundle through `complete` stores one typed audit report with ranked Anomaly Pins beside the Triage decision, covering every check in the spec table.

**Slice:** 5a

**Blocked by:** 02, 05

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5a-3 (table, Anomaly Pin shape, ranking), 5a testing seams (Server, Postgres), Architecture invariants (Signed beats unsigned), user stories 5, 6, 17-19, 24.

Acceptance criteria:
- [ ] Migration adds `submission_audits` (one row per bundle) with pins and flags (`repo_visibility_changed` from ticket 02 is embedded). Pin: `kind` (closed enum), `start_ms`, `end_ms`, `severity` (`info|yellow|red`), `reason_code`, `minutes`, optional integer `magnitude`; no free text. Pin and reason-code enums that the daemon also needs live in `traction-core`.
- [ ] Pins for every table row: Red pin per chain/Anchor failure with its code; one pin when `% redacted` is over share; one per Impossible Offline Cloud Session run; one per synthetic-HID run; one per Zero-Change Stretch; a pin per colour-changing reason code with no stretch of its own (`clock_skew`, `key_discontinuity`, `late_anchor`, `frame_timing_mismatch`).
- [ ] Ranking is severity, then magnitude, then earliest start; Green with no pins stores an empty list. Ranking is a pure function with tests.
- [ ] Pins use only signed fields, verified results, Frame Records, server timing flags and GitHub facts; a test forges Timeline Marks and shows pins and colour do not change.
- [ ] Postgres tests: offline cloud minutes -> pin + Yellow, never Red; offline `ollama` -> neither; redacted over threshold -> Yellow not Red; a stretch produces a correctly ranked pin; deterministic failure is still Red before any engine runs.
- [ ] Canary test: the audit report and pins contain no prompt, path, file name, window title, `cwd`, `model_id` or commit message.
- [ ] Owner still sees only `submitted`, never colour or pins.

**Files likely touched:** `crates/traction-server/src/` (complete handler, audit module, migrations), `crates/traction-core/src/` (shared enums), `crates/traction-server/tests/postgres_submission.rs` plus a new `postgres_audit.rs`.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments
