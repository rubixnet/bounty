# 15: [5c] Attack 4 sqlite backdating and frame swap

**What to build:** Attack 4 (local SQLite backdating, Frame swapping, chain-tail rewriting) runs against the live stack and its tamper is the top Red pin in the reviewer view.

**Slice:** 5c

**Blocked by:** 10, 14

**Status:** ready-for-agent

**Spec:** `.scratch/step-5/spec.md`, 5c table row 4, 5c rules paragraph, 5c testing seams.

Acceptance criteria:
- [ ] Real daemon bundle, tampered in its SQLite and Vault (edited buckets, swapped Frame files, deleted or rewritten chain tail), submitted to the real server.
- [ ] Assert Red with a stable code (`anchor_missing`, `anchor_mismatch`, `rows_mismatch`, `payload_hash_mismatch part=frames`, or frame hash failure) AND the first-load pin list leads with the corresponding Red pin. A colour-only detection counts as failure.
- [ ] Gaps found are fixed red-first in this ticket and noted in Comments for the summary doc.
- [ ] Test names are stable and fail CI if a check is removed.

**Files likely touched:** `crates/traction-server/tests/redteam_attack4.rs`, `crates/traction-daemon/tests/` helpers, fixes as demanded.

**Verification:** `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (Postgres tests need `TRACTION_TEST_DATABASE_URL` + `TRACTION_REQUIRE_DB=1`, Linux CI only per ADR 0006). TDD, red first. No mocks of core mechanics; only external services (GitHub, Jev, Airtable) may be local test HTTP servers. No raw content in any payload, table, report or UI.

## Comments
