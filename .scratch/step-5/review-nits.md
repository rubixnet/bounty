# Step 5 review nits (for the end-of-step cleanup pass)

Non-blocking items raised by independent reviewers. Moved here from the session scratchpad after a reboot wiped it.

- T01 (fixed in 5c34981): rename "retryable" stale-check test.
- T02: no test that a pending bundle is NOT stamped `repo_visibility_changed`, nor that the start/complete private path stamps submitted bundles (`postgres_submission.rs` ~1250).
- T02: `rig_with` sets `github.per_page = 2` for every test in `postgres_submission.rs`.
- T04: add a test that a mutation-only rules/2 bucket has zero human/agent/credit seconds (`rules2_rollup.rs:87`).
- T04: add a test for a same-Project cloud+local overlap counting as cloud (`rollup.rs:389`).
- T05: `decision.rs` `the_serialized_input_names_no_user_path_username_or_project` repeats the `input(None)` check.
- T08: no test for the OIDC callback hop back to `/auth/review` (`pairing.rs` marker branch).
- T08: migration 0010 leaves the CHECK constraint named `triage_decisions_verdict_check`.
- T09: `submitted_sec` = per-minute min(human + agent, 60) is an upper bound (buckets carry no overlap info); see `spec.md:152`.
- T10: no separate 403 assertion on `/v1/review/.../view` and `/review/submissions/{id}`.
- T10: the reviewer UI has never been exercised in a real browser (do after T14 fixtures).
- T10: `project_timeline` (owner/reviewer only) now exposes new signed numeric fields.
- T11: `0012_verdicts.sql` has no DELETE/TRUNCATE guard (cascade from bundles/users).
- T11: the self-review check is inline at `review_api.rs:293`, not a pure unit-tested function.
- T11: `app.js` `NOTE_MAX = 2000` is hardcoded vs `[review] note_max_chars`.
- T12: TDD was not red-first for the initial exporter tests (implementer admitted).
- T13: no client-side throttle for Airtable's 5 req/s per base limit; no retry queue (retryable failures are only logged).
- T13: default merge key `Code URL` makes shared-repo/multi-program submissions overwrite each other unless `submission_key` is set (documented).
- T14: fixtures set server `max_anchor_lag_ms` = 48 h (disables `late_anchor` for them); a server clock seam would keep the real lag policy under test.
- T14: fixtures insert raw events into daemon SQLite (e2e_daemon precedent); the local HTTP bus and adapter parsing aren't exercised by them.
- T14: Project A carries a yellow `self_built` pin (dev build).
