# Step 5 red-team summary (Build 4, Exit Gate 1)

Source of truth is the tests; this table names them so a regression is a red
test, not a silent drift. Every attack runs real components (real daemon,
real signing, real server, real Postgres on Linux) and asserts both that the
server flags it and that the reviewer's first-paint pin list names it. Paths
are under `crates/`; `S` is `traction-server/tests/`, `D` is
`traction-daemon/tests/`. Server tests need Postgres, so they run on Linux CI
only (ADR 0006); without a database they skip, and `TRACTION_REQUIRE_DB=1`
turns the skip into a failure.

This document records evidence. It does not tick the Step 5 Exit Gate: that
needs CI on Windows, macOS and Linux and human sign-off.

## Summary table

| # | Attack | Signal(s) | Reason codes / pin kind | Colour | Tests |
|---|--------|-----------|-------------------------|--------|-------|
| 1 | Scripted prompt loop into a real OpenCode, no human | Human Active Time 0, Credited Time 0, Agent Compute Time of which at least a third is Unverified Autonomous Time (`idle_autonomous_sec`), a long Zero-Change Stretch. No `synthetic_hid`, no Red pin. | reason `zero_change_stretch`; pin kind `zero_change_stretch`, first on the list | Yellow | `S/redteam_attack1.rs::attack1_a_real_opencode_prompt_loop_is_unverified_zero_change_and_pinned_on_first_paint`; daemon half `D/redteam_attack1.rs::attack1_a_real_opencode_prompt_loop_is_unverified_autonomous_time_with_no_credit` |
| 2 (Linux X11) | `xdotool` jiggler | every jiggled minute's signed bucket is flagged injected; `injected_ratio_milli` 1000 on every rollup | reason `injected_hid_detected`; pin kind `synthetic_hid`, Red, `#1` | Red | `S/redteam_attack2.rs::attack2_x11_jiggler_is_injected_hid_detected_red_and_the_top_pin_on_first_paint`; real sensor `D/redteam_attack2.rs::attack2_x11_xdotool_jiggler_is_injected_hid_detected_in_the_signed_bucket` |
| 2 (macOS, Windows, `reduced` tier) | jiggler with no prompt-free injection signal | Human Active Time > 0 but no Outcome Anchor so Credited Time 0; no injection claimed; switch rate 0, no cadence entropy, `telemetry_tier = reduced` | reason `zero_change_stretch`; pin kind `zero_change_stretch`, `#1`; no `synthetic_hid` anywhere | not Green | `S/redteam_attack2.rs::attack2_reduced_tier_jiggler_has_no_credit_a_zero_change_stretch_and_never_claims_injection`; `D/redteam_attack2.rs::attack2_a_jiggled_reduced_tier_device_has_no_credit_no_change_and_no_injection_claim`; `D/redteam_attack2.rs::attack2_the_real_macos_and_windows_sensor_never_claims_injection` |
| 3 | Forked daemon forging a self-consistently signed chain with `hid_valid` true and blank or frozen Frames | chain verifies under its own key; forged Frames sit on never-issued Capture Nonces; Frames are near-uniform or duplicate | reasons `self_built`, `frame_timing_mismatch`, `static_frames`; pin kind `static_frames` for the last; all three yellow on first paint, no `pin-red` | Yellow | `S/redteam_attack3.rs::attack3_blank_frames_from_a_forked_daemon_are_a_static_frames_pin`; `::attack3_one_frozen_screen_repeated_is_a_static_frames_pin`; control `::attack3_legitimate_varied_frames_get_no_static_frames_pin` |
| 4a | Edit a Work Bucket in SQLite | local verify part=project | failure `payload_hash_mismatch`; pin kind `chain_failure`, `#1` | Red | `S/redteam_attack4.rs::attack4_edited_work_bucket_is_payload_hash_mismatch_and_the_top_red_pin` |
| 4b | Backdate a Frame Record | local verify part=frames | `payload_hash_mismatch`; `chain_failure`, `#1` | Red | `::attack4_backdated_frame_record_is_payload_hash_mismatch_frames_and_the_top_red_pin` |
| 4c | Delete the chain tail | server Anchor comparison | `anchor_missing`; `chain_failure`, `#1` | Red | `::attack4_deleted_chain_tail_is_anchor_missing_and_the_top_red_pin` |
| 4d | Rewrite and re-seal the tail with the real key (chain valid on its own) | server Anchor comparison | `anchor_mismatch`; `chain_failure`, `#1` | Red | `::attack4_rewritten_and_resealed_chain_tail_is_anchor_mismatch_and_the_top_red_pin` |
| 4e | Patched exporter ships another Frame's pixels | Frame hash check | `frame_hash_mismatch`; `chain_failure`, `#1` | Red | `::attack4_a_patched_exporter_shipping_swapped_frame_files_is_frame_hash_mismatch` |
| 4f | Swap Vault files, honest exporter | swapped files are treated as user redaction; pixels never reach a reviewer | reason and pin kind `redacted_share`, no failure | Yellow | `::attack4_swapped_vault_files_never_reach_a_reviewer_as_pixels_and_pin_the_redaction_share` |
| 4g | Fabricate 40 min of windows after the last Anchor, submit before sync | valid chain, unanchored tail | `unanchored_tail`, `#1`, no `pin-red` | Yellow | `::attack4_fabricated_hours_appended_after_the_last_anchor_are_an_unanchored_tail_pin` |
| 4 (local) | Chain, bundle, signature, key and Frame tampering on the device | local `traction verify` | per-row `ChainError` codes | fails verification | `D/tamper_red_team.rs`: `row01`..`row24`, `frame_row_*`, `the_real_chain_verifies_before_any_attack`, `an_untouched_bundle_prints_one_ok_line_and_exits_zero` |

## Declared deviations for attack 1

- The daemon has no clock seam (events are stamped on receipt) and a real
  OpenCode turn lasts seconds. The real loop's recorded events are used as the
  template and re-timed to 3 h in the daemon half and 4 h in the server half (a prompt every 3 min, turns of 150 s)
  before real sealing, signing and sync. The one invented quantity is turn
  duration: a prompt keeps work verified for 90 s (`unverified_after_sec`), so
  Unverified Autonomous Time needs turns that outlive it.
- Presence is seeded idle (nobody there), as for Project B. The real sensor
  cannot be told to stay idle on a developer machine.
- OpenCode's first start with a plugin folder fetches its plugin SDK from the
  npm registry. The test is therefore not offline-hermetic: 300 s cold-start
  bound, 60 s later, hung runs killed and retried up to 3 times.
- The plugin runs with its test-only `TRACTION_HOOK_TIMEOUT_MS=2000`
  (production 15 ms is flaky on loaded runners).
- The optional Project B' walkthrough repeat with the live loop was skipped.
- Without `opencode` the test prints `SKIPPED (attack 1 scripted opencode
  loop): reason=<code>`. Linux CI sets `TRACTION_REQUIRE_OPENCODE=1`, so there
  it fails instead. macOS and Windows CI report the skip.

## Gaps found and fixed

| Gap | Found by | Fix | Commits |
|-----|----------|-----|---------|
| `injected_hid_detected` never fired in the engine: the Red share rule read injected Human Active Time, which a flagged minute never has (the pin fired, the colour did not) | attack 2 server test, red first | `heuristic::injected_share` reads the injected minutes' signed time | `d5ac134` |
| No deterministic check for static, blank or duplicate Frames; a forged chain with blank Frames got only `self_built` and `frame_timing_mismatch` | attack 3, red first (both forged cases failed with those two reasons only) | `frame_static` module (decodes with `image-webp` in memory, keeps only counts), `PinKind::StaticFrames`, reason `static_frames`, `[heuristic] static_frame_share=0.50`, `static_frame_min_frames=4`, `static_frame_max_luma_stddev=2.0`. Duplicates by decoded-pixel SHA-256 or repeated `frame_hash`. Yellow only. | `e7e82e2` |
| The static check had no bound on sample count or pixel budget | review | sample cap, pixel budget, `spawn_blocking` | `718f535` |
| `break` on the first over-budget Frame let one oversize legal Frame hide later blank Frames (evasion) | review | `continue`, plus `FrameStatic.skipped_frames` surfaced in `TriageInput.frame_static`. Test: an oversize Frame then 5 blank Frames still counts all 5. | `cbb5a71` |
| A Frame that panicked the decoder (or any hash-verified Frame that would not decode) left the check silent, so the submission stayed Green with no pin | review | `FrameStatic.check_failed` and `undecodable_frames` (budget skips excluded), reason `frame_check_failed`, `PinKind::FrameCheckFailed`. Yellow only. Test: `attack3_a_hash_verified_but_undecodable_frame_is_a_yellow_frame_check_failed_pin`. | `884d5ff` |

Attack 4 and attack 1 needed no `src/` fix: every chain, Anchor and Frame
tamper was already caught with a stable code leading the page (attack 4
`002f055`; attack 1 `624f7e8`, `1e6194b`, `cda7594`).

## Known limitations that remain

- Attack 4f: a Vault swap through the honest exporter is indistinguishable
  from a user redaction, so it costs `% redacted` (Yellow pin at 25% or more)
  and is never Red. Red `frame_hash_mismatch` needs a patched exporter. A
  daemon-side `vault_hash_failed` marker would separate them; not built.
- Attack 4g: fabricated windows sealed after the last Anchor and submitted
  before sync are a valid chain and only Yellow `unanchored_tail` (ADR 0004
  tail tolerance), with no size cap. A cap would be a new policy decision.
- Attack 4b asserts `part=frames` only through local `verify_database`; the
  server code is `payload_hash_mismatch`.
- Attack 2: no prompt-free real jiggler exists on macOS or Windows, so those
  runs emit `reason=no_prompt_free_injector` skips for the real sensor and
  only the reduced-tier signals (no credit, Zero-Change Stretch) are asserted.
- Attack 2: the real X11 `xdotool` test ran for real in Linux CI (run
  `47615860046`, Xvfb, `TRACTION_REQUIRE_X11=1`) and passed. It does not
  assert pins or colour; the server test covers those with seeded Presence
  Minutes.
- Attack 3: the static-Frame thresholds (share 0.50, 4 frames, luma stddev
  2.0) are untuned against real idle desktops; a flat desktop can trip them
  (Yellow only). `skipped_frames` is reported but raises no pin. A panic in
  the `spawn_blocking` check fails the whole submission with 500
  `frame_check`. The pin is Yellow and ties with others on magnitude, so it is
  asserted present on first paint, not `#1`. The budget-evasion regression
  test was written with the fix, not seen red first.
- Attack 1: see the deviations above (re-timed events, seeded idle Presence,
  npm dependency).
- Fixtures set the server `max_anchor_lag_ms` to 48 h in places (an injectable
  server clock is tracked in `.scratch/step-5/review-nits.md`); the attack 4
  tamper cases use the real lag policy.

## Walkthrough result (Exit Gate 2)

The timed walkthrough is run by a human; its script and result table are in
[`walkthrough-step-5.md`](walkthrough-step-5.md). **Not yet run.** The result
table is empty and no pass or fail is claimed here. The automated proxy
(`crates/traction-server/tests/review_proxy.rs`) only checks that the scripted
loop's top pin is on screen at first load. Project B' (the live OpenCode loop
as the walkthrough fixture) was not built.

## Sign-off status

- Gate 1 (all 4 attacks detected and surfaced): **green in CI run
  `47615860046`** (`step-1e-controls` @ `7195279`, 11/11 jobs green), ticked
  at human sign-off on 2026-12-06.
  - Linux (`Rust (ubuntu-latest)`, under Xvfb, `TRACTION_REQUIRE_OPENCODE=1`,
    `TRACTION_REQUIRE_X11=1`): attack 1 ran against a real OpenCode and
    attack 2 drove a real X11 `xdotool` jiggler, no skip; every `attack1_` to
    `attack4_` test passed.
  - Linux (`Postgres 17 (ubuntu-latest)`, `TRACTION_REQUIRE_DB=1`): the
    Postgres-backed server halves of attacks 1 to 4 ran for real and passed.
  - macOS and Windows (`Rust`): every attack test passed. The two declared
    skips were printed: `SKIPPED (attack 1 scripted opencode loop):
    reason=no_opencode_binary` and `SKIPPED (attack 2 real jiggler on
    macos|windows): reason=no_prompt_free_injector`. The reduced-tier attack 2
    signals and `attack2_the_real_macos_and_windows_sensor_never_claims_injection`
    ran and passed.
- Gate 2 (timed walkthrough): not run; stays unticked.

## Human dispositions of the open items (2026-12-06)

Recorded at the Gate 1 sign-off so no Step 5 item stays undecided.

| # | Open item | Disposition |
|---|-----------|-------------|
| a | No DB-level `DELETE` block on `verdicts` (TRUNCATE is guarded by `0014_verdicts_no_truncate.sql`; account deletion cascades into verdicts) | **Deferred to Step 6 hardening.** The account-deletion cascade stays as is. |
| b | Attack 4f: a Vault swap through the honest exporter is Yellow `redacted_share` only, never Red | **Accepted as a v1 design limit.** A daemon-side `vault_hash_failed` marker is not built in v1. |
| c | Attack 4g: the post-Anchor `unanchored_tail` has no size cap | **Tracked as a small post-merge / Step 6 follow-up.** |
| d | Attack 3: static-Frame thresholds (share 0.50, 4 frames, luma stddev 2.0) untuned against real idle desktops | **Deferred to real-desktop dogfooding.** |
| e | The server clock is not injectable; fixtures set `max_anchor_lag_ms` to 48 h in places | **Accepted as test-only tech debt.** The attack 4 tamper cases use the real lag policy. |
| f | Project B' (the live OpenCode loop as a manual walkthrough fixture) not built | **Waived.** The live loop is covered by the automated attack 1 run on Ubuntu CI. |
| g | `traction doctor` and `traction uninstall` (optional `5d`) | **Scheduled in Step 6 packaging.** |
