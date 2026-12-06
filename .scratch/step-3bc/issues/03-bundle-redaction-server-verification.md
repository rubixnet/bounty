# 03: S3 `.traction-bundle` archive, Redaction, frame verification (core, CLI, server), schedule check, Jev frames

**What to build:** This ticket covers the frame-bearing Audit Bundle end to end:
- the `tar.zst` `.traction-bundle` export with `bundle_schema: 2`;
- permanent user Redaction;
- frame checks in the `traction-core` verifier, shared by the `verify` CLI and the server;
- archive hardening;
- `submit` sending only the archive;
- the server's Capture Nonce schedule check;
- verified, unredacted frames feeding `JevEngine`.

It owns Gates 2 and 4 and the Step 4 Jev frame carry-over. See spec "S3", deviation 1, "Testing seams" (row S3), "Policy constants" and Resolved Decisions Q9, Q11, Q12, choices A–F and addition 1.

**Blocked by:** 01, 02

**Status:** done (agent); awaiting CI on all 3 OSes and human sign-off

Acceptance:

**Archive (Q12, deviation 1, choices C and D)**
- [x] `export-bundle --project <id> --out <file.traction-bundle> [--redact <frame_id>]...` writes `tar.zst` containing:
  - `bundle.json`: canonical JSON, `bundle_schema: 2`, with `frames` holding `{ record: FrameRecord, redacted, reason: null | "user" | "expired" }` for every Frame of the exported windows;
  - `frames/<frame_id>.webp` and `frames/<frame_id>.salt` for each unredacted Frame only, decrypted from the Vault during export.
- [x] The manifest adds `frames_digest = SHA256("traction/v1/manifest\0" || canonical_json(frames))`, plus `frame_count`, `redacted_count` and `expired_count`, and stays signed.
- [x] The JSON-only `.traction-bundle.json` export stays. `verify` reads `bundle_schema` 1 and 2, in either container.

**Redaction (choices A and B)**
- [x] `--redact`, and the S4 API, record the choice in a new `frame_redaction` table. Through the writer, they **permanently delete the Vault `.bin`** and set `pixels_state = redacted`. The Frame Record stays. The CLI flag's help text says the deletion is permanent.
- [x] **Before export, the daemon decides:** a Frame whose Vault file is gone or unreadable is exported as `redacted: true` with no files. The reason is `expired` if `pixels_state = expired`, and `user` otherwise (a user Redaction, a hand-deleted file, an undecryptable file).
- [x] **After export, the archive is fixed:** stripping or changing an unredacted entry's files fails, and so does flipping an entry's `redacted`/`reason` (`frames_digest` covers it).

**Core verification (`traction-core`, rule 5)**
- [x] After the chain checks, each with a stable code:
  - the records listed per window recompute that link's `frame_digest` (`payload_hash_mismatch part=frames`);
  - `frames_digest` and the counts match (`manifest_frames_mismatch`);
  - every unredacted entry has both files and its `frame_hash` recomputes (`frame_missing`, `frame_hash_mismatch`);
  - no file is present without an entry (`frame_unexpected`).
- [x] The report gives `frame_count`, `redacted_user_pct` and `expired_pct`, computed from the entries and never taken from the manifest's numbers.
- [x] A `reason: "expired"` entry on a Frame captured less than 45 days before `exported_at_ms` is counted as a user redaction, with advisory `expired_claim_too_young`.
- [x] **Hardening, shared by the CLI and the server:**
  - decompression capped at `blob.max_bytes` × a documented factor;
  - an entry-count cap;
  - only the exact names `bundle.json` and `frames/<frame_id>.{webp,salt}`, with the id grammar checked;
  - no links, absolute paths, `..` or duplicates.
  - Anything else is `malformed_bundle`.

**Server**
- [x] `traction-daemon submit` sends only the archive. The blob key is `bundles/<id>.traction-bundle`.
- [x] `complete` unpacks the archive in memory under the caps and runs the core verifier against the pinned keys and stored Anchors (unchanged logic). It stores `frame_count`, `redacted_user_pct` and `expired_pct` with the verification summary.
- [x] **Schedule check (Q9a):** for each scheduled Frame with a `nonce_id`, the server recomputes the schedule with the shared core function and the stored nonce. It flags `frame_timing_mismatch` when `scheduled_at_ms` isn't on the schedule, when `captured_at_ms` is more than `capture_timing_tolerance_ms` after it, or when the `nonce_id` was never issued to the device. `HeuristicEngine` makes it Yellow at or above a `[heuristic]` share, and never Red on its own. Frames scheduled by local jitter are counted and shown, not flagged.
- [x] **Jev frames (addition 1):**
  - `TriageInput.frames` gets the verified unredacted WebP bytes, sampled evenly across the submission's timeline up to `[jev] max_frames`, replacing `frames: Vec::new()` in `crates/traction-server/src/submission.rs`.
  - The `failed(...)` path keeps no frames.
  - The 280 px skip, `frame_too_small_skipped`, the all-skipped → Yellow rule and `TypeSafe-Danger-Zone-Images: true` are unchanged.
  - Frames are sent only for verified, non-Red submissions.

**Tests (spec "Testing seams" S3)**
- [x] **All 3 OSes:**
  - core vectors for `frame_hash`, `frame_digest` and `frames_digest`;
  - CLI round trip of a real daemon's archive.
- [x] **Red-team rows, each through the CLI and through the server on Postgres + versitygw:**
  - swapping two Frames' files → `frame_hash_mismatch`;
  - a byte flipped in a WebP or a salt → `frame_hash_mismatch`;
  - an unredacted Frame's files deleted after export → `frame_missing`;
  - the same, plus its entry flipped to `redacted: true` → `manifest_frames_mismatch`, and `manifest_signature_invalid` if the manifest is re-signed with another key;
  - an entry dropped → `manifest_frames_mismatch`;
  - a record removed from a window → `payload_hash_mismatch part=frames`;
  - an extra file → `frame_unexpected`;
  - a decompression bomb, a `../` entry, a symlink entry → `malformed_bundle`.
- [x] **Gate 2:** redact 3 of N real Frames, then:
  - none of their WebP or salt bytes occurs anywhere in the archive's decompressed stream;
  - `verify` passes;
  - `redacted_user_pct == 3/N`.
- [x] A Vault file deleted before export exports as `reason: "user"`, verifies, and is counted.
- [x] The schedule check passes an honest daemon's frames. It flags shifted times, a late capture and an unknown `nonce_id`.
- [x] (in `tests/postgres_submission.rs`, see notes) In `tests/jev.rs`, a submission-path test shows real verified frames reaching the request with the Danger-Zone header, and none on Red or failed bundles.
- [x] `e2e_daemon.rs` submits a real daemon's archive with frames.

**Docs**
- [x] `docs/steps.md` Step 3: deviation 1 (`tar.zst` with the `bundle.json` layout).
- [x] `docs/protocol.md` §4: Redaction and Expired Frames, replacing the 3a placeholder paragraph, including the before/after-export rule.
- [x] `docs/protocol.md` §5: `bundle_schema: 2`, the archive layout, frame verification codes and archive caps.
- [x] Record the decompression factor and entry cap in a comment below.

## Comments

### 2026-11-30 — implementation notes (agent)

**Archive caps (spec "Left to tickets").** `ARCHIVE_DECOMPRESSION_FACTOR = 4`: a bundle of at most `[blob] max_bytes` (64 MiB; the CLI uses the same 64 MiB default) may decompress to at most 4× that, 256 MiB. WebP does not compress and `bundle.json` compresses ~5–10×, so real archives sit far below it. `ARCHIVE_MAX_ENTRIES = 1 + 2 × 16 384` (`bundle.json` plus two files for up to 16 384 unredacted Frames, already more than 64 MiB of ~15 KB WebP). The zstd decoder window is capped at 8 MiB, and trailing bytes after the zstd frame or the tar end are refused. All in `crates/traction-core/src/chain/archive.rs` and `docs/protocol.md` §5.

**Decisions taken here (flag if wrong):**
- **Check order.** `frames_digest` and the counts are checked with `chain_count`/`key_ids`, *before* the chain checks, not after. That is the only order that gives the ticket's two distinct codes: "an entry dropped" → `manifest_frames_mismatch`, and "a record removed from a window" → `payload_hash_mismatch part=frames`. The second one is a tampered local table that the device then signs (a manifest that matches, a sealed `frame_digest` that doesn't). Documented in protocol §5.
- **Which Frames ship.** Every Frame of every sealed window the bundle's chains cover, because a link's `frame_digest` needs all of its window's records. Frame Records carry no Project, so this is device-wide, like `chains`. Jev, however, gets only frames from windows where the submitted Project has Work Buckets.
- **`--redact` needs the daemon stopped.** It takes the single-instance lock and writes through `storage::redact_frames_stopped`, so it is the only writer. The bus has no redaction route yet; S4's API should add one, with a `WriteOp`, and the CLI can then use it while the daemon runs.
- **Bare JSON container.** `export-bundle --out x.json` still writes schema 2 JSON. `verify` checks every record and digest in it, but prints `files=not_checked` with a NOTE. The server refuses the bare JSON (`malformed_bundle`, choice D).
- **Schedule check `t₀`.** The server never sees when the daemon received a nonce. It accepts any `t₀` from the boundary after `issued_at_ms - max_clock_skew_ms` to the boundary after `issued_at_ms + max_clock_skew_ms`. It also refuses slots more than 7 days plus that skew after issuance, and captures that come before their slot. `capture_timing_tolerance_ms` defaults to 100 s: the daemon skips slots more than 90 s overdue, plus the 10 s child timeout. `frame_timing_mismatch_share` defaults to 10 %. Below that share the code is informational.
- **Stored name.** The anonymized triage input stores `redacted_user_pct` as `redacted_owner_pct`. The input canary forbids the substring "user", and I didn't want to weaken that canary.
- **Jev submission-path test location.** It is in `tests/postgres_submission.rs` (`verified_frames_reach_jev_with_the_danger_zone_header_and_none_on_red`), not `tests/jev.rs`. It needs the Postgres rig that file owns, while `jev.rs` is DB-free on all 3 OSes.
- **Server red-team rows** run on Postgres with the local blob store, which goes through the same `complete` path. The versitygw job runs `the_r2_store_round_trips_a_bundle_through_minio_...` with the new `.traction-bundle` key.

**Tests:** `crates/traction-core/tests/bundle.rs` (seam red-team rows, `frames_digest` vector checked against Python), `crates/traction-core/src/chain/archive.rs` unit tests, `crates/traction-daemon/tests/bundle_archive.rs` (real Vault frames through the real binary: round trip, Gate 2, pre-export deletion, CLI red-team rows), `crates/traction-server/tests/postgres_submission.rs` (server red-team rows, figures, schedule check, Jev), `crates/traction-server/src/frame_schedule.rs` and `heuristic.rs` unit tests, `crates/traction-server/tests/e2e_daemon.rs` (real daemon archive with frames). Local run on macOS with Postgres 17: whole workspace green. CI on Linux, Windows and macOS is still pending.

### 2026-11-30: code review outcome (agent)

**Fixed after review:**
- `VAULT_RETENTION_MS` and `CAPTURE_NONCE_MAX_AGE_MS` now live in `traction-core` (rule 5), and the daemon and the server derive their values from them.
- A failed Vault delete during Redaction is now an error that says to rerun. The Redaction is recorded, and a retry is idempotent.
- `malformed_bundle` is now named through `BundleError`.
- Lock I/O errors have their own variant.
- The `(webp, salt)` order is now the same everywhere.
- Removed a leftover `Option` wrap.

**Open, for the human:**
- **Single writer, resolved 2026-11-30.** Ticket 04's live `/submit` page calls "the 03 Redaction path" inside the running daemon. So Redaction now has `WriteOp::RedactFrames` on the single writer thread, entered through `audit::queue_redaction(&WriterSender, …)`, which is the call S4 should use. Its test is `writer::tests::a_running_daemons_redaction_goes_through_the_single_writer`. The writer thread cannot report a failed Vault delete to its caller. So the startup sweep (`remove_vault_orphans`) now also deletes the file of any Frame that is no longer `present`, and export never ships pixels for such a Frame. `export-bundle --redact` stays CLI-only for a stopped daemon: it holds the single-instance lock, so no other writer exists, and it shares the same transaction body (`redact_in`).
- **Check order.** `manifest_frames_mismatch` is checked before the chain checks; see the notes above. This needs sign-off.
- **Peak memory.** `read_archive` copies each entry out of the decompressed tar, so a `complete` can use up to about 2 × 256 MiB at the caps.
- **Already-expired frames.** `--redact` on a Frame that already expired keeps `pixels_state = expired`, so it exports as `expired`.
- **Not run on versitygw.** The server red-team rows run on Postgres with the local blob store. Only the R2 round-trip test uses versitygw.

