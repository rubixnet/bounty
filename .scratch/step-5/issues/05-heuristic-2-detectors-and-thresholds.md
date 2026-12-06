# 05: [5a] Heuristic 2 detectors and thresholds

**What to build:** `HeuristicEngine` (now `heuristic/2`) judges Zero-Change Stretches, Impossible Offline Cloud Sessions and `% redacted` from signed fields as pure functions, with thresholds in server `[heuristic]` config.

**Slice:** 5a

**Blocked by:** 04

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5a-3 (definitions, `TriageInput`, reason codes, thresholds), Policy constants, Open question 1, Terminology.

Acceptance criteria:
- [x] Pure function: stretch detection per the spec definition (maximal run of minutes with time > 0 and `file_mutations + commits_human + commits_agent == 0`; a no-time minute breaks the run; boundary tests at N and N-1; a run straddling slots). Rules/1 rows with absent evidence never form a stretch.
- [x] Pure function: Impossible Offline Cloud Session runs from `offline_buffered` AND `agent_cloud_sec > 0`, grouped into runs; Yellow at or above `impossible_offline_share`; never Red alone; `ollama`/manual offline yields nothing.
- [x] `% redacted` at or above `redacted_yellow_pct` is Yellow, never Red; Expired Frames counted apart.
- [x] `decision::reasons` gains `zero_change_stretch`, `impossible_offline_cloud_session`, `redacted_share`, `repo_visibility_changed`; `long_run_without_marks` is retired and `HeuristicEngine` reports `heuristic/2`. `TriageInput`/`AnchorFlags`/`Slot` gain the new anonymized fields; the existing `TriageInput` canary is extended.
- [x] `[heuristic]` config gains `zero_change_stretch_minutes` (30), `redacted_yellow_pct` (25), `impossible_offline_share` (0.10) with validation. Defaults are proposals (Open question 1): record in the ticket Comments whether they were confirmed or tuned from fixtures.
- [x] `JevEngine` unchanged; still skipped on Red; the more severe colour wins. No network in these tests.

**Files likely touched:** `crates/traction-server/src/decision/` (heuristic, reasons, `TriageInput`), `crates/traction-server/src/config.rs`, `crates/traction-server/tests/` (heuristic unit tests, canary).

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments

- Done. `heuristic/2`: `zero_change_stretches`, `impossible_offline_runs`, `offline_cloud_seconds` are pure functions over a new `Slot.minute_evidence` (signed fields plus the server `offline_buffered` tag, filled in `submission.rs`); `redacted_share` reads `verification.redacted_user_pct`. `long_run_without_marks`, `has_marks`, `long_run_minutes` and `BUSY_SLOT_MIN_HUMAN_SEC` are removed (the old config key is now refused by `deny_unknown_fields`).
- Deviation: `AnchorFlags` gained no field (the offline cloud share is derived from `minute_evidence`, so a flag would duplicate it); `TriageInput` itself is unchanged, so `JevEngine` and its tests are untouched. `repo_visibility_changed` is a reason-code constant only (reviewer flag, not an engine rule).
- Thresholds: defaults 30 min / 25 % / 0.10 kept as proposed (Open question 1); not tuned, as no real-project fixtures exist yet. Validated in `Heuristic::validate` at `Config::parse`.
- Ticket 04 note honoured: only signed `agent_cloud_sec` counts, so local-only seconds in an overlap minute never flag; offline `ollama`/manual yields nothing (tested).
