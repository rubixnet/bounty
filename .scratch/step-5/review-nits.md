# Step 5 review nits (for the end-of-step cleanup pass)

Non-blocking items raised by independent reviewers. Moved here from the session scratchpad after a reboot wiped it.

- T01 (fixed in 5c34981): rename "retryable" stale-check test.
- T02 (fixed in 88539f4): no test that a pending bundle is NOT stamped `repo_visibility_changed`, nor that the start/complete private path stamps submitted bundles (`postgres_submission.rs` ~1250).
- T02 (fixed in 88539f4, the setting was unneeded and is dropped): `rig_with` sets `github.per_page = 2` for every test in `postgres_submission.rs`.
- T04 (fixed in bff52c7): add a test that a mutation-only rules/2 bucket has zero human/agent/credit seconds (`rules2_rollup.rs:87`).
- T04 (fixed in bff52c7): add a test for a same-Project cloud+local overlap counting as cloud (`rollup.rs:389`).
- T05 (fixed in 88539f4): `decision.rs` `the_serialized_input_names_no_user_path_username_or_project` repeats the `input(None)` check.
- T08 (fixed in 88539f4): no test for the OIDC callback hop back to `/auth/review` (`pairing.rs` marker branch).
- T08 (fixed in 4421f58, migration 0013): migration 0010 leaves the CHECK constraint named `triage_decisions_verdict_check`.
- T09: `submitted_sec` = per-minute min(human + agent, 60) is an upper bound (buckets carry no overlap info); see `spec.md:152`.
- T10 (fixed in 88539f4): no separate 403 assertion on `/v1/review/.../view` and `/review/submissions/{id}`.
- T10: the reviewer UI has never been exercised in a real browser (do after T14 fixtures).
- T10: `project_timeline` (owner/reviewer only) now exposes new signed numeric fields.
- T11: `0012_verdicts.sql` TRUNCATE guarded in 69ab42b (`0014_verdicts_no_truncate.sql`). DELETE left: account deletion (`delete_me` in `views.rs`) cascades into verdicts, so a DELETE guard would break it (needs human decision, e.g. a session-flag escape hatch).
- T11 (fixed in 4421f58): the self-review check is inline at `review_api.rs:293`, not a pure unit-tested function.
- T11 (fixed in 4421f58): `app.js` `NOTE_MAX` is hardcoded vs `[review] note_max_chars`.
- T12: TDD was not red-first for the initial exporter tests (implementer admitted).
- T13: no client-side throttle for Airtable's 5 req/s per base limit; no retry queue (retryable failures are only logged).
- T13: default merge key `Code URL` makes shared-repo/multi-program submissions overwrite each other unless `submission_key` is set (documented).
- T14: fixtures set server `max_anchor_lag_ms` = 48 h (disables `late_anchor` for them); a server clock seam would keep the real lag policy under test.
- T14: fixtures insert raw events into daemon SQLite (e2e_daemon precedent); the local HTTP bus and adapter parsing aren't exercised by them.
- T14: Project A carries a yellow `self_built` pin (dev build).
- T15: a Vault Frame swap via the honest exporter becomes a user redaction (Yellow `redacted_share`), never Red; optional daemon-side `vault_hash_failed` marker would let the server tell it apart.
- T15: `unanchored_tail` is Yellow with no size cap (ADR 0004 checks links > 0); a cap would be a new policy decision.
- T15: backdated-frame case asserts `part=frames` only via local `verify_database`; server code is `payload_hash_mismatch`.
- T16 (left): the Linux X11 xdotool attack test has only been compiled by eye on macOS; first real run is in CI (needs xvfb + `TRACTION_REQUIRE_X11=1`).
- T16 (fixed in 8f55357): X11 test has no explicit timeout around `xdotool` (loop is wall-clock bounded ~3 min; a hang falls to the CI job timeout).
- T16: the real X11 daemon test doesn't assert pins/colour (server test covers it with seeded Presence Minute rows).
- T16: no prompt-free real jiggler on macOS/Windows; those tests emit `reason=no_prompt_free_injector` skips.
- T17: static-frame thresholds (share 0.50, min 4 frames, luma stddev <= 2.0) untuned against real idle desktops; flat desktops can trip it (Yellow only).
- T17 (fixed in 884d5ff): `skipped_frames` now has teeth: `FrameStatic.undecodable_frames` (hash-verified Frames that would not decode; budget skips excluded) raises the Yellow `frame_check_failed` reason and pin.
- T17 (fixed in 884d5ff; 8f55357 only degraded it to Green, evading attack 3): a panic or cancel in the `spawn_blocking` frame check sets `FrameStatic.check_failed` and raises the Yellow `frame_check_failed` pin.
- T17: budget-evasion regression test was written with the fix, not seen red first.
- Env: macOS screen-capture daemon tests (`capture::grab::macos::...`) flaked once on this machine; they pass on rerun.
