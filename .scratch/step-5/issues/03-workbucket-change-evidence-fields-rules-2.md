# 03: [5a] Workbucket change evidence fields rules 2

**What to build:** The signed `WorkBucket` carries `file_mutations` and `agent_cloud_sec` under a new Ruleset ID `traction-rules/2`, with every sealed `traction-rules/1` row still verifying.

**Slice:** 5a

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5a-2 (core bullets), Open question 3 (resolved below), Single Source of Shared Types.

Acceptance criteria:
- [ ] `WorkBucket` gains `file_mutations` and `agent_cloud_sec` (counts only, no free-text slot); `validate_*` enforces `agent_cloud_sec <= agent_compute_sec` and per-minute bounds on both counters.
- [ ] **Coexistence rule (Open question 3, resolved):** each sealed row keeps verifying under the Ruleset ID it was sealed with. The new fields appear only in the row digest and serialization of `traction-rules/2` rows; for `traction-rules/1` rows they are skipped on serialization and read as absent, which is treated as 'no evidence' (never a verification failure, never a pin source). The verifier selects the digest form from the row's own `ruleset_id`.
- [ ] Existing `traction-rules/1` fixtures (`tests/chain_fixture`, `personas.rs`) verify unchanged and byte-identical digests.
- [ ] A rules/2 chain, and a mixed chain (rules/1 rows then rules/2 rows), verify; tampering a new field on a rules/2 row fails verification (`payload_hash_mismatch`/row digest); a rules/2 field smuggled onto a rules/1 row is rejected by `deny_unknown_fields`/validation.
- [ ] Round-trip and canonical-JSON property tests cover both fields; `docs/protocol.md` is updated in ticket 07, not here.

**Files likely touched:** `crates/traction-core/src/` (work bucket types, `sync/validate.rs`, chain digest, ruleset constants), `crates/traction-core/tests/` (`chain_fixture`, new rules2 tests).

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments

Done: `TRACTION_RULES_2` + `ruleset_by_id`; `WorkBucket.file_mutations`/`agent_cloud_sec` as `Option<u32>`, skipped when None so rules/1 digests stay byte-identical; `validate_*` enforces presence per ruleset, `agent_cloud_sec <= agent_compute_sec`, per-minute bounds; rules/2 and mixed-chain tests in `crates/traction-core/tests/rules2.rs`.
