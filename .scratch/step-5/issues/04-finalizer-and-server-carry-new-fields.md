# 04: [5a] Finalizer and server carry new fields

**What to build:** The daemon finalizer populates `file_mutations` and `agent_cloud_sec` from stored events, and the server stores, equality-checks and returns them exactly.

**Slice:** 5a

**Blocked by:** 03

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5a-2 (daemon and server bullets), 5a testing seams (Daemon, Core).

Acceptance criteria:
- [ ] Daemon finalizer/rollup seals new buckets as `traction-rules/2`; `file_mutations` counts every `FILE_MUTATION` in the minute regardless of attribution.
- [ ] `agent_cloud_sec` counts only Agent Compute from Harnesses with `network_class == cloud_api`; an `ollama` (local) fixture and Manual Work contribute zero; never above `agent_compute_sec`.
- [ ] Server: `work_buckets` gains typed columns (migration, nullable/zero default for rules/1 rows meaning 'no evidence'); the live-sync equality check and `fetch_buckets` carry both fields; a property test proves an exact round trip daemon bucket -> Postgres -> `fetch_buckets`.
- [ ] Existing sync and submission tests pass; a rules/1 sealed row still syncs and submits.
- [ ] Canary: the new fields add no text to the daemon tables or heartbeat.

**Files likely touched:** `crates/traction-daemon/src/` (finalizer, rollup), `crates/traction-daemon/tests/`, `crates/traction-server/src/` (sync, buckets, migrations), `crates/traction-server/tests/`.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments
