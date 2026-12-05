# Step 1, 2 and 4 Exit Gate Ledger (written by Step 1e ticket 06)

For the human's sign-off. This file ticks nothing: it maps every still-unticked box in `docs/steps.md` Steps 1, 2 and 4 to the tests that prove it and to the CI evidence known today. Step 5 boxes and the Step 5 open decisions are not covered here.

**How to read the CI column.** A run id is quoted only where a repo doc or read-only `gh run view` (checked 2026-12-05) shows it. A green run proves the tests as they stood at that run's commit, not the current branch. Test files under `crates/traction-daemon/tests` and `crates/traction-core/tests` named below are byte-identical between commit `6246027` and `step-1e-controls`, but the daemon source under them changed in Steps 3 to 5 and 1e, so only a fresh run on the pushed branch proves today's code. Paths are `crates/<crate>/tests/<file>.rs::<function>` unless a crate is named.

**CI runs referred to**

| Run | Branch @ commit | Result |
|---|---|---|
| `47261221880` | `step-1d-ii-opencode` @ `6246027` | success: `Rust` on ubuntu, macOS and Windows, `OpenCode plugin` x3, `Postgres 17`, `Load smoke` |
| `46664046687` | `step-3bc-snapshot-vault` @ `f6a0958` | success: `Rust` x3, `Postgres 17`, `Load smoke` |
| `46003549496` | `step-4-sync-and-backend` @ `01b596f` | success: `Rust` x3, `Postgres 17`, `Load smoke` |
| `47296479952` | `step-5-review-and-redteam` @ `91b3e14` (latest run on that branch) | failure: `Rust (ubuntu-latest)`; every other job green (cause not examined in this ticket) |
| `47296468334` | `step-1d-ii-opencode` @ `49f60d4` (latest run on that branch) | failure: `Load smoke`; every other job green (cause not examined here) |
| awaiting CI run after push | `step-1e-controls` | the `budget` job and every 1e test have never run in CI |

## Step 1 Exit Gate

### Box 2: routing across 3 Git repos (one a worktree) and 2 non-Git folders, no `.git/index.lock`, no system folders as Projects, `git init` migration

| Proving tests | CI evidence |
|---|---|
| `traction-daemon/tests/routing.rs::routing_gate_three_repos_a_worktree_and_two_folders_route_to_five_projects` (watches for `.git/index.lock` through `watch_for_index_locks`), `::an_adapter_supplied_project_id_is_replaced_by_the_router`, `::a_session_start_folder_survives_a_restart` | `47261221880` (`6246027`), `Rust` green on all 3 OSes |
| `tests/exclusions.rs::home_and_os_folders_get_no_project_and_node_modules_routes_to_its_project`, `::a_dotfile_repo_at_home_does_not_capture_an_unmarked_subfolder`, `::a_folder_in_the_global_ignore_file_gets_202_and_nothing_is_stored`; `tests/registration.rs::folders_that_may_never_be_projects_get_422` | same |
| `tests/migration.rs::git_init_on_a_dir_project_aliases_it_without_rewriting_history`, `::registering_a_migrated_dir_root_answers_the_git_id`, `::adding_origin_after_first_routing_keeps_the_pinned_git_id`; `tests/watcher.rs::after_migration_hand_edits_land_under_the_git_project`, `::an_edit_made_right_before_the_migration_is_still_recorded` | same |

### Box 3: hand-editing files in a known Project with no Harness running produces `FILE_MUTATION` events

| Proving tests | CI evidence |
|---|---|
| `traction-daemon/tests/watcher.rs::hand_edits_in_a_registered_project_are_manual_mutations`, `::ignored_dependency_and_git_paths_produce_no_rows`, `::a_burst_of_saves_is_one_row_and_created_then_removed_is_none`, `::watchers_reattach_on_restart_and_downtime_edits_are_never_reported`, `::a_sentinel_file_name_and_contents_never_reach_disk`; `tests/attribution.rs::a_hook_window_attributes_and_edits_after_tool_post_or_turn_end_are_manual` | `47261221880` (`6246027`), `Rust` green on all 3 OSes |

### Box 5: `/stop-track` or tray Pause immediately halts recording; restart resumes from saved offsets

| Half | Proving tests | CI evidence |
|---|---|---|
| `/stop-track` and restart (signed off in 1d, noted in `docs/steps.md`) | `traction-daemon/tests/claude_code_pause.rs::the_literal_stop_track_command_is_blocked_with_the_paused_answer_and_not_stored`, `::a_paused_session_stores_nothing_until_resumed_and_other_sessions_are_unaffected`, `::a_pause_survives_a_daemon_restart`; `tests/opencode_plugin.rs::pause_and_resume_answer_and_drop_only_that_sessions_events_in_between`; `tests/claude_code_transcripts.rs::a_restart_resumes_from_saved_offsets_with_nothing_lost_or_duplicated`; `tests/codex_rollouts.rs::a_restart_resumes_from_saved_offsets_with_nothing_lost_or_duplicated`; `tests/opencode_poller.rs::restarting_the_daemon_resumes_from_the_saved_cursor_with_nothing_lost_or_doubled` | `47261221880` (`6246027`), `Rust` green on all 3 OSes |
| Tray Pause (Step 1e) | Daemon: `traction-daemon/tests/device_pause.rs::a_harness_event_inside_a_device_pause_is_not_stored_and_the_same_after_resume_is`, `::a_hand_edit_inside_a_device_pause_is_not_stored_and_the_same_after_resume_is`, `::an_open_tool_window_at_pause_entry_claims_no_edit_made_after_resume`, `::entering_a_pause_aborts_the_open_timer_of_every_session_at_the_pause_time`, `::no_presence_minute_overlaps_a_device_pause_and_minutes_resume_after_it`, `::no_frame_is_grabbed_while_a_device_pause_runs_and_one_is_after_resume` (a real grab only on Linux and Windows; macOS relies on the `grab_allowed` unit test), `::a_two_hour_pause_survives_a_daemon_restart_and_resume_closes_it`, `::a_pause_whose_planned_end_passed_while_the_daemon_was_down_is_closed_on_restart`, `::a_tailer_line_written_during_the_pause_is_never_stored_not_even_after_resume`, `::either_pause_drops_an_event_and_resuming_one_does_not_resume_the_other`. Bus and CLI: `tests/pause_routes.rs::a_bus_pause_is_the_device_pause_the_router_enforces`, `::pause_30m_replies_with_both_times_and_status_and_resume_agree`, `tests/pause_cli.rs::a_cli_pause_makes_a_hand_edit_go_unrecorded_and_resume_records_it`, `::pause_status_resume_round_trip_on_every_transport`. Tray Helper (`crates/traction-tray/tests/daemon_client.rs`): `pause_status_resume_round_trip`, `pause_and_resume_replies_update_the_state_without_a_poll`, `a_stopped_daemon_is_offline_quickly_and_is_not_retried`. No test drives the real tray icon or hotkey on screen: CI builds and launches the helper only. | awaiting CI run after push (the tray tests run in the `budget` job with `TRACTION_REQUIRE_DAEMON_BIN=1`) |

### Box 6: idle RSS under 15 MB and CPU under 1% on all 3 OSes in CI

| Proving tests | CI evidence |
|---|---|
| The `budget` job in `.github/workflows/ci.yml` (matrix ubuntu, macOS, Windows) runs `traction-budget --tray`, which exits non-zero on a gated sample at or above 15 MiB or CPU at or above 1%. Pure rules and readers: `traction-daemon/src/bin/traction-budget.rs` tests `memory_gate_fails_at_exactly_15_mib`, `cpu_gate_fails_at_one_percent`, `summary_reports_peak_and_mean`, `reads_own_process`, `reading_a_dead_pid_fails`, `macos_gates_phys_footprint_and_records_resident_size`, `parses_proc_fixtures` (`macos_gates_phys_footprint_and_records_resident_size` runs on macOS only and `parses_proc_fixtures` on Linux only; the rest run on every OS) | awaiting CI run after push. Local macOS only (aarch64, release): pass, daemon `phys_footprint` peak 5,980,664 B, CPU 0.077% (ticket 01); with the Tray Helper, daemon peak 5,849,640 B, CPU 0.066%, helper peak 10,502,888 B (reported, not gated) (ticket 04). No Linux or Windows figure exists yet. The gated metric per OS is in `docs/steps.md` Step 1, deviation 4. |

### Box 7: bus rejects missing or wrong tokens, foreign `Host`, foreign `Origin`

| Proving tests | CI evidence |
|---|---|
| `traction-daemon/tests/request_checks.rs::foreign_host_is_refused_with_403_even_with_a_valid_token`, `::missing_host_is_refused_with_403`, `::host_is_checked_before_the_token`, `::foreign_origin_is_refused_with_403_even_with_a_valid_token`, `::origin_is_checked_before_the_token_and_after_the_host`, `::oversized_body_without_a_token_returns_401`; `tests/unix_socket.rs::a_wrong_or_missing_token_over_the_socket_returns_401_and_nothing_is_stored`, `::the_socket_skips_only_the_host_check`; `tests/registration.rs::auth_host_and_origin_failures_match_the_event_endpoint`; `tests/bus_policy.rs::an_externally_sent_file_mutation_is_refused_and_not_stored` | `47261221880` (`6246027`), `Rust` green on all 3 OSes |
| The three Device Pause routes: `traction-daemon/tests/pause_routes.rs::every_refusal_applies_to_every_pause_route_and_changes_nothing`, `::a_foreign_host_is_refused_on_http_for_every_pause_route`, `::the_socket_skips_only_the_host_check_for_the_pause_routes`, `::an_unknown_duration_or_malformed_body_is_400_and_pauses_nothing` | awaiting CI run after push |

## Step 2 Exit Gate

### Box 6: all of the above green on Windows, macOS and Linux in CI

| Proving tests | CI evidence |
|---|---|
| The five ticked boxes above it: `traction-core/tests/rollup.rs::gate_simulation_ten_idle_minutes_is_all_agent_and_mostly_unverified`, `::injected_ratio_flags_the_minute_and_it_earns_nothing`, `::robotic_cadence_flags_the_minute`; `tests/struggle.rs::a_fail_edit_fail_edit_pass_loop_scores_high_and_size_is_ignored`; `tests/credit_properties.rs::credited_time_never_exceeds_elapsed_wall_clock`, `::any_arrival_order_gives_byte_identical_output`, `::a_flood_at_one_timestamp_cannot_mint_time`; `tests/personas.rs` (whole file); daemon `tests/presence.rs::macos_injection_test_is_skipped_loudly` (the loud macOS skip line, printed by the `Report skipped macOS injection test` step in `ci.yml`) | `Rust` green on all 3 OSes in `47261221880` (`6246027`), `46664046687` (`f6a0958`) and `46003549496` (`01b596f`), all after the Step 2 code and tests landed. Still open for the human: `.scratch/step-2/issues/04-anti-spoof-suite-and-step-2-gate.md` has two human TODOs (the run link and the printed `SKIPPED (macOS injection)` line); neither is filled. |

## Step 4 Exit Gate

The 3-OS and Linux-only split is deviation 1 in `docs/steps.md` Step 4. The spec's own gate status is in `.scratch/step-4/spec.md`.

### Gate 1: 15,488 MAU benchmark, p95 under 50 ms, server RSS under 512 MB

| Proving tests | CI evidence |
|---|---|
| The `load` binary (`crates/traction-server/src/bin/load.rs`; it has no `#[test]` functions) run by the `load-smoke` job in `ci.yml` (reduced scale: 1,000 devices, `--max-p95-ms 50 --max-rss-mb 512`) and at full scale by `.github/workflows/load.yml` | Smoke: green in `46003549496` (`01b596f`) and `47261221880` (`6246027`); red in `47296468334` (`step-1d-ii-opencode` @ `49f60d4`, step `Run the smoke load test`, cause not examined). Full scale: no green run. `Load (Gate 1, full scale)` ran on `main` @ `4e07879` as `46746050928`, `47019451868` and `47266048377` (the last a scheduled run), all failed at step `Run the full-scale load test`. The box stays open until a full-scale run is green. |

### Gate 2: itemized monthly cost model at most $300, at most $500 at peak

| Proving tests | CI evidence |
|---|---|
| `docs/cost-model.md` (no test: $167.71 at 15,488 MAU and $449.97 at peak per `.scratch/step-4/spec.md`, with dated sources). It uses the smoke run's bytes per bucket and Jev's third-party price, to be refreshed from the full-scale report. | None applies. Per the spec it stays unticked until Gate 1's full-scale report exists. |

### Gate 3: recomputing a submitted Audit Bundle against anchored tips catches backdating, `frame_digest` tampering and clock skew

| Proving tests (Postgres-backed, Linux only) | CI evidence |
|---|---|
| `traction-server/tests/postgres_submission.rs::a_backdated_tip_is_late_anchor_red_when_common_and_yellow_when_rare`, `::a_cut_tail_is_red_because_an_anchor_is_missing_from_the_bundle`, `::rows_that_differ_from_the_live_sync_are_red`, `::a_rewritten_chain_with_the_same_key_fails_against_the_stored_anchors`, `::a_changed_frame_digest_is_red`, `::two_device_clock_skew_is_yellow_with_clock_skew_and_multi_device_overlap`; `tests/e2e_daemon.rs::traction_submit_sends_a_real_daemons_bundle_and_the_server_triages_it` | `Postgres 17 (ubuntu-latest)` green in `46003549496` (`01b596f`) and `47261221880` (`6246027`). Red on the latest Step 5 branch run only for `Rust (ubuntu-latest)` (`47296479952`), not for Postgres. `.scratch/step-4/spec.md` records this gate as ticked; the `docs/steps.md` box is left for the human. |

### Gate 4: `HeuristicEngine` with zero network calls; `JevEngine` contract tests

| Proving tests | CI evidence |
|---|---|
| `traction-server/src/heuristic.rs` tests `the_engine_runs_with_no_network_and_no_runtime`, `telemetry_tier_never_changes_the_colour`, `each_yellow_signal_alone_makes_yellow`; `tests/jev.rs::the_request_has_the_schema_shape_the_pinned_model_and_the_bearer_key`, `::no_choice_has_a_catch_all_other_and_each_has_a_companion_fits_noul`, `::nothing_fits_routes_to_yellow_and_a_fitting_option_uses_its_colour`, `::jev_escalates_heuristic_but_never_downgrades_it`, `::two_score_distributions_with_the_same_mean_route_differently`, `::noul_thresholds_start_at_0_7_and_0_3`, `::frames_under_280_px_are_skipped_and_an_all_skipped_bundle_is_at_least_yellow`, `::frames_go_only_with_submitted_or_flagged_bundles_with_the_danger_zone_header`, `::spend_never_crosses_the_monthly_limit_across_submissions_and_restarts`; `tests/transcode.rs::a_large_frame_is_downscaled_to_a_1568_px_longest_side_baseline_jpeg` | `Rust` green on all 3 OSes in `46003549496` (`01b596f`) and `47261221880` (`6246027`). `.scratch/step-4/spec.md` records this gate as ticked; the `docs/steps.md` box is left for the human. |

## Items for the human at sign-off

1. Push `step-1e-controls`: the `budget` job (3 OSes), the tray fmt, clippy and tests, and the Linux and Windows autostart tests have never run. Boxes 5 (tray half) and 6 of Step 1 wait on that run.
2. Step 1 boxes 2, 3 and 7 and the 1d half of box 5 are covered by tests green on all 3 OSes at `6246027` and unchanged since; tick them on a green run of the pushed branch if "current code" is the bar.
3. `Rust (ubuntu-latest)` failed on the latest Step 5 branch run (`47296479952`) and `Load smoke` on `47296468334`; read both before taking any run as the branch's evidence.
4. Step 4 Gates 1 and 2 need a green full-scale `Load (Gate 1, full scale)` run, which has failed on every attempt so far.
