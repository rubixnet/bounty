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

Built `crates/traction-server/tests/redteam_attack4.rs` (7 tests) on ticket 14's real-daemon path: real daemon seals and syncs Project A (4 h, 6 real Frames) to a real server and Postgres, the daemon stops, the attacker edits SQLite (all append-only triggers dropped) or the Vault, the real `traction submit` exports and submits. Each case asserts the stored Red failure code AND that the first-paint pin list's `#1` is the matching pin (`pin-red`, `chain_failure`, reason code). I split `review_fixtures.rs` `submit` into `sync_project` / `submit_synced` and added `stack`, `reviewer_cookie`, `seed_frames` (pub helpers for 5c).

| Test | Tamper | Code | Top pin |
|---|---|---|---|
| `attack4_edited_work_bucket_...` | bucket `agent_compute_sec` edited in SQLite | `payload_hash_mismatch` (local verify: part=project) | red `chain_failure` |
| `attack4_backdated_frame_record_...` | Frame Record moved back 1 h | `payload_hash_mismatch` (local verify: part=frames) | red `chain_failure` |
| `attack4_deleted_chain_tail_...` | last 2 links, rows, rollups deleted | `anchor_missing` | red `chain_failure` |
| `attack4_rewritten_and_resealed_chain_tail_...` | tail rewound, evidence erased, resealed by the real finalizer under the real key (valid chain) | `anchor_mismatch` | red `chain_failure` |
| `attack4_a_patched_exporter_shipping_swapped_frame_files_...` | archive forged with another Frame's pixels | `frame_hash_mismatch` | red `chain_failure` |
| `attack4_swapped_vault_files_...` | Vault files swapped pairwise, honest exporter | no failure; Yellow `redacted_share` | yellow `redacted_share` |
| `attack4_fabricated_hours_...` | 40 min of fabricated windows sealed after the last anchor | no failure; Yellow `unanchored_tail` | yellow `unanchored_tail` |

Findings (no code gap needing a fix; nothing under `src/` changed): every chain/Anchor/Frame tamper is caught with a stable code and leads the page. Two residuals for the summary doc: (1) a Vault swap through the honest exporter is downgraded to a user redaction (the swapped pixels never reach a reviewer), so it costs `% redacted` (Yellow pin at >= 25%) and is never Red; Red `frame_hash_mismatch` only arises from a patched exporter. (2) Fabricated windows sealed after the last Anchor and submitted before sync are a valid chain and only Yellow `unanchored_tail` (by design, ADR 0004 tail tolerance); the pin leads but is not Red. Lag policy: the tamper cases use the real `max_anchor_lag_ms` (compressed 4 h history synced as an offline backlog so `late_anchor` does not fire); the two Yellow cases need a clean baseline and use a 48 h lag, since neither is a lag detection.
