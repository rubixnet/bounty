# 05: [5a] Heuristic 2 detectors and thresholds

**What to build:** `HeuristicEngine` (now `heuristic/2`) judges Zero-Change Stretches, Impossible Offline Cloud Sessions and `% redacted` from signed fields as pure functions, with thresholds in server `[heuristic]` config.

**Slice:** 5a

**Blocked by:** 04

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5a-3 (definitions, `TriageInput`, reason codes, thresholds), Policy constants, Open question 1, Terminology.

Acceptance criteria:
- [ ] Pure function: stretch detection per the spec definition (maximal run of minutes with time > 0 and `file_mutations + commits_human + commits_agent == 0`; a no-time minute breaks the run; boundary tests at N and N-1; a run straddling slots). Rules/1 rows with absent evidence never form a stretch.
- [ ] Pure function: Impossible Offline Cloud Session runs from `offline_buffered` AND `agent_cloud_sec > 0`, grouped into runs; Yellow at or above `impossible_offline_share`; never Red alone; `ollama`/manual offline yields nothing.
- [ ] `% redacted` at or above `redacted_yellow_pct` is Yellow, never Red; Expired Frames counted apart.
- [ ] `decision::reasons` gains `zero_change_stretch`, `impossible_offline_cloud_session`, `redacted_share`, `repo_visibility_changed`; `long_run_without_marks` is retired and `HeuristicEngine` reports `heuristic/2`. `TriageInput`/`AnchorFlags`/`Slot` gain the new anonymized fields; the existing `TriageInput` canary is extended.
- [ ] `[heuristic]` config gains `zero_change_stretch_minutes` (30), `redacted_yellow_pct` (25), `impossible_offline_share` (0.10) with validation. Defaults are proposals (Open question 1): record in the ticket Comments whether they were confirmed or tuned from fixtures.
- [ ] `JevEngine` unchanged; still skipped on Red; the more severe colour wins. No network in these tests.

**Files likely touched:** `crates/traction-server/src/decision/` (heuristic, reasons, `TriageInput`), `crates/traction-server/src/config.rs`, `crates/traction-server/tests/` (heuristic unit tests, canary).

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments
