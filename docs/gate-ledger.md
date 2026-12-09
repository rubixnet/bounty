# Step 1, 2 and 4 Exit Gate Ledger (written by Step 1e ticket 06)

This ledger maps the sign-off boxes in `docs/steps.md` Steps 1, 2 and 4 to their tests and CI evidence. Step 5 evidence is in [the red-team report](redteam-step-5.md).

**How to read the CI column.** A green run proves the tests at that run's commit. Run `47615860046` records the earlier Steps 1, 2 and 4 sign-off. Runs `48059104218` and `48235823425` record the full-scale load evidence and merged `main` CI, respectively. Paths are `crates/<crate>/tests/<file>.rs::<function>` unless a crate is named.

**CI runs referred to**

| Run | Branch @ commit | Result |
|---|---|---|
| `47261221880` | `step-1d-ii-opencode` @ `6246027` | success: `Rust` on ubuntu, macOS and Windows, `OpenCode plugin` x3, `Postgres 17`, `Load smoke` |
| `46664046687` | `step-3bc-snapshot-vault` @ `f6a0958` | success: `Rust` x3, `Postgres 17`, `Load smoke` |
| `46003549496` | `step-4-sync-and-backend` @ `01b596f` | success: `Rust` x3, `Postgres 17`, `Load smoke` |
| `47296479952` | `step-5-review-and-redteam` @ `91b3e14` (latest run on that branch) | failure: `Rust (ubuntu-latest)`; every other job green (cause not examined in this ticket) |
| `47296468334` | `step-1d-ii-opencode` @ `49f60d4` (latest run on that branch) | failure: `Load smoke`; every other job green (cause not examined here) |
| `47615860046` | `step-1e-controls` @ `7195279` | **success, 11/11**: `Rust` on ubuntu (under Xvfb), macOS and Windows (1,226, 1,223 and 1,187 tests passed, 0 failed), `Postgres 17` (328 passed with `TRACTION_REQUIRE_DB=1`; red-team attacks 1 and 2 ran for real, no skip), `Load smoke`, `OpenCode plugin` x3, `Idle Budget` x3 (Tray Helper tests 37, 37 and 36 passed with `TRACTION_DAEMON_BIN` set) |
| `47646664942` | `main` @ `4e07879`, nightly `Load (Gate 1, full scale)` | failure: ingest p95 1,804 ms against 50 ms (see Step 4 Gate 1) |
| [48059104218](https://github.com/rubixnet/bounty/actions/runs/48059104218) | `fix/step-4-load-and-commit-flake` @ `2daf396`, `Load (Gate 1, full scale)` | success: all four ladder stages passed with 16 Postgres connections |
| [48235823425](https://github.com/rubixnet/bounty/actions/runs/48235823425) | `main` @ `8b88307`, `CI` | success, 11/11: `Rust`, `OpenCode plugin` and `Idle Budget` on Linux, macOS and Windows, plus `Postgres 17` and `Load smoke` on Linux |

## Step 1 Exit Gate

### Box 2: routing across 3 Git repos (one a worktree) and 2 non-Git folders, no `.git/index.lock`, no system folders as Projects, `git init` migration

| Proving tests | CI evidence |
|---|---|
| `traction-daemon/tests/routing.rs::routing_gate_three_repos_a_worktree_and_two_folders_route_to_five_projects` (watches for `.git/index.lock` through `watch_for_index_locks`), `::an_adapter_supplied_project_id_is_replaced_by_the_router`, `::a_session_start_folder_survives_a_restart` | `47615860046` (`7195279`), `Rust` green on all 3 OSes; earlier `47261221880` (`6246027`) |
| `tests/exclusions.rs::home_and_os_folders_get_no_project_and_node_modules_routes_to_its_project`, `::a_dotfile_repo_at_home_does_not_capture_an_unmarked_subfolder`, `::a_folder_in_the_global_ignore_file_gets_202_and_nothing_is_stored`; `tests/registration.rs::folders_that_may_never_be_projects_get_422` | same |
| `tests/migration.rs::git_init_on_a_dir_project_aliases_it_without_rewriting_history`, `::registering_a_migrated_dir_root_answers_the_git_id`, `::adding_origin_after_first_routing_keeps_the_pinned_git_id`; `tests/watcher.rs::after_migration_hand_edits_land_under_the_git_project`, `::an_edit_made_right_before_the_migration_is_still_recorded` | same |

### Box 3: hand-editing files in a known Project with no Harness running produces `FILE_MUTATION` events

| Proving tests | CI evidence |
|---|---|
| `traction-daemon/tests/watcher.rs::hand_edits_in_a_registered_project_are_manual_mutations`, `::ignored_dependency_and_git_paths_produce_no_rows`, `::a_burst_of_saves_is_one_row_and_created_then_removed_is_none`, `::watchers_reattach_on_restart_and_downtime_edits_are_never_reported`, `::a_sentinel_file_name_and_contents_never_reach_disk`; `tests/attribution.rs::a_hook_window_attributes_and_edits_after_tool_post_or_turn_end_are_manual` | `47615860046` (`7195279`), `Rust` green on all 3 OSes; earlier `47261221880` (`6246027`) |

### Box 5: `/stop-track` or tray Pause immediately halts recording; restart resumes from saved offsets

| Half | Proving tests | CI evidence |
|---|---|---|
| `/stop-track` and restart (signed off in 1d, noted in `docs/steps.md`) | `traction-daemon/tests/claude_code_pause.rs::the_literal_stop_track_command_is_blocked_with_the_paused_answer_and_not_stored`, `::a_paused_session_stores_nothing_until_resumed_and_other_sessions_are_unaffected`, `::a_pause_survives_a_daemon_restart`; `tests/opencode_plugin.rs::pause_and_resume_answer_and_drop_only_that_sessions_events_in_between`; `tests/claude_code_transcripts.rs::a_restart_resumes_from_saved_offsets_with_nothing_lost_or_duplicated`; `tests/codex_rollouts.rs::a_restart_resumes_from_saved_offsets_with_nothing_lost_or_duplicated`; `tests/opencode_poller.rs::restarting_the_daemon_resumes_from_the_saved_cursor_with_nothing_lost_or_doubled` | `47615860046` (`7195279`), `Rust` green on all 3 OSes; earlier `47261221880` (`6246027`) |
| Tray Pause (Step 1e) | Daemon: `traction-daemon/tests/device_pause.rs::a_harness_event_inside_a_device_pause_is_not_stored_and_the_same_after_resume_is`, `::a_hand_edit_inside_a_device_pause_is_not_stored_and_the_same_after_resume_is`, `::an_open_tool_window_at_pause_entry_claims_no_edit_made_after_resume`, `::entering_a_pause_aborts_the_open_timer_of_every_session_at_the_pause_time`, `::no_presence_minute_overlaps_a_device_pause_and_minutes_resume_after_it`, `::no_frame_is_grabbed_while_a_device_pause_runs_and_one_is_after_resume` (a real grab only on Linux and Windows; macOS relies on the `grab_allowed` unit test), `::a_two_hour_pause_survives_a_daemon_restart_and_resume_closes_it`, `::a_pause_whose_planned_end_passed_while_the_daemon_was_down_is_closed_on_restart`, `::a_tailer_line_written_during_the_pause_is_never_stored_not_even_after_resume`, `::either_pause_drops_an_event_and_resuming_one_does_not_resume_the_other`. Bus and CLI: `tests/pause_routes.rs::a_bus_pause_is_the_device_pause_the_router_enforces`, `::pause_30m_replies_with_both_times_and_status_and_resume_agree`, `tests/pause_cli.rs::a_cli_pause_makes_a_hand_edit_go_unrecorded_and_resume_records_it`, `::pause_status_resume_round_trip_on_every_transport`. Tray Helper (`crates/traction-tray/tests/daemon_client.rs`): `pause_status_resume_round_trip`, `pause_and_resume_replies_update_the_state_without_a_poll`, `a_stopped_daemon_is_offline_quickly_and_is_not_retried`. No test drives the real tray icon or hotkey on screen: CI builds and launches the helper only. | `47615860046` (`7195279`): daemon, bus and CLI tests green in `Rust` on all 3 OSes (the real-grab Frame control ran on Linux and Windows); Tray Helper tests green in `Idle Budget` on all 3 OSes |

### Box 6: idle RSS under 15 MB and CPU under 1% on all 3 OSes in CI

| Proving tests | CI evidence |
|---|---|
| The `budget` job in `.github/workflows/ci.yml` (matrix ubuntu, macOS, Windows) runs `traction-budget --tray`, which exits non-zero on a gated sample at or above 15 MiB or CPU at or above 1%. Pure rules and readers: `traction-daemon/src/bin/traction-budget.rs` tests `memory_gate_fails_at_exactly_15_mib`, `cpu_gate_fails_at_one_percent`, `summary_reports_peak_and_mean`, `reads_own_process`, `reading_a_dead_pid_fails`, `macos_gates_phys_footprint_and_records_resident_size`, `parses_proc_fixtures` (`macos_gates_phys_footprint_and_records_resident_size` runs on macOS only and `parses_proc_fixtures` on Linux only; the rest run on every OS) | `47615860046` (`7195279`), `Idle Budget` green on all 3 OSes; figures in the table below. The gated metric per OS is in `docs/steps.md` Step 1, deviation 4. Earlier, local macOS only: daemon `phys_footprint` peak 5,980,664 B, CPU 0.077% (ticket 01). |

Final figures from run `47615860046` (30 s warm-up, 60 s window, 1 s samples; limits 15,728,640 B (15 MiB) and CPU ratio 0.01; `pass: true` on every OS):

| OS (runner) | Daemon gated peak (mean) | Daemon recorded peak | Daemon CPU | Tray Helper (reported, not gated) |
|---|---|---|---|---|
| Linux (ubuntu-latest, x86_64) | `VmRSS` 10,633,216 B = 10.14 MiB (10,586,078 B) | `RssAnon` 2,060,288 B | 0.017% | `VmRSS` 89,460,736 B (mostly shared GTK pages), `RssAnon` 11,321,344 B, CPU 0.050% |
| macOS (macos-latest, aarch64) | `phys_footprint` 5,539,264 B = 5.28 MiB (5,494,136 B) | `resident_size` 18,743,296 B | 0.112% | `phys_footprint` 9,619,328 B, `resident_size` 45,383,680 B, CPU 0.004% |
| Windows (windows-latest, x86_64) | `WorkingSetSize` 12,304,384 B = 11.73 MiB (12,175,460 B) | `PrivateUsage` 4,132,864 B | 0.026% | `WorkingSetSize` 11,431,936 B, `PrivateUsage` 2,043,904 B, CPU 0.000% |

### Box 7: bus rejects missing or wrong tokens, foreign `Host`, foreign `Origin`

| Proving tests | CI evidence |
|---|---|
| `traction-daemon/tests/request_checks.rs::foreign_host_is_refused_with_403_even_with_a_valid_token`, `::missing_host_is_refused_with_403`, `::host_is_checked_before_the_token`, `::foreign_origin_is_refused_with_403_even_with_a_valid_token`, `::origin_is_checked_before_the_token_and_after_the_host`, `::oversized_body_without_a_token_returns_401`; `tests/unix_socket.rs::a_wrong_or_missing_token_over_the_socket_returns_401_and_nothing_is_stored`, `::the_socket_skips_only_the_host_check`; `tests/registration.rs::auth_host_and_origin_failures_match_the_event_endpoint`; `tests/bus_policy.rs::an_externally_sent_file_mutation_is_refused_and_not_stored` | `47615860046` (`7195279`), `Rust` green on all 3 OSes; earlier `47261221880` (`6246027`) |
| The three Device Pause routes: `traction-daemon/tests/pause_routes.rs::every_refusal_applies_to_every_pause_route_and_changes_nothing`, `::a_foreign_host_is_refused_on_http_for_every_pause_route`, `::the_socket_skips_only_the_host_check_for_the_pause_routes`, `::an_unknown_duration_or_malformed_body_is_400_and_pauses_nothing` | `47615860046` (`7195279`), `Rust` green on all 3 OSes |

## Step 2 Exit Gate

### Box 6: all of the above green on Windows, macOS and Linux in CI

| Proving tests | CI evidence |
|---|---|
| The five ticked boxes above it: `traction-core/tests/rollup.rs::gate_simulation_ten_idle_minutes_is_all_agent_and_mostly_unverified`, `::injected_ratio_flags_the_minute_and_it_earns_nothing`, `::robotic_cadence_flags_the_minute`; `tests/struggle.rs::a_fail_edit_fail_edit_pass_loop_scores_high_and_size_is_ignored`; `tests/credit_properties.rs::credited_time_never_exceeds_elapsed_wall_clock`, `::any_arrival_order_gives_byte_identical_output`, `::a_flood_at_one_timestamp_cannot_mint_time`; `tests/personas.rs` (whole file); daemon `tests/presence.rs::macos_injection_test_is_skipped_loudly` (the loud macOS skip line, printed by the `Report skipped macOS injection test` step in `ci.yml`) | `Rust` green on all 3 OSes in `47615860046` (`7195279`), and earlier in `47261221880` (`6246027`), `46664046687` (`f6a0958`) and `46003549496` (`01b596f`). The macOS job of `47615860046` printed: "SKIPPED (macOS injection): no prompt-free signal separates synthetic from hardware input (CGEventPost from an untrusted process is dropped by the OS; spike in ticket 01), so the backend is `reduced`. Counter-delta logic is unit-tested instead." Still open for the human: copying that run link and line into the two TODOs of `.scratch/step-2/issues/04-anti-spoof-suite-and-step-2-gate.md`. |

## Step 4 Exit Gate

The 3-OS and Linux-only split is deviation 1 in `docs/steps.md` Step 4. The spec's own gate status is in `.scratch/step-4/spec.md`.

### Gate 1: 15,488 MAU benchmark, p95 under 50 ms, server RSS under 512 MB

| Proving tests | CI evidence |
|---|---|
| The `load` binary (`crates/traction-server/src/bin/load.rs`), run at reduced scale (1,000 devices) by `load-smoke` in `ci.yml` and at full scale by `.github/workflows/load.yml` | Full scale passed in [48059104218](https://github.com/rubixnet/bounty/actions/runs/48059104218) on `2daf396`. The merged `main` commit `8b88307` contains that commit and passed `Load smoke` and the other 10 CI jobs in [48235823425](https://github.com/rubixnet/bounty/actions/runs/48235823425). Earlier full-scale run `47646664942` on `4e07879` recorded 1,804 ms overall p95. |

The `gate1-load-report` artifact covers 15,488 enrolled devices, 6,688,496 stored Work Buckets, 1,530 peak concurrent devices and a 16-connection Postgres pool. Each stage sent 15,940 paced requests across realtime and offline backlog. Gate 1 uses the overall p95 of those requests and peak server RSS sampled throughout the stage. The report lists synchronized burst latency separately for information.

| Offered req/s | Interval (ms) | Overall p95 (ms) | Realtime p95 (ms) | Backlog p95 (ms) | Pool acquire p95 (ms) | Transaction p95 (ms) | Peak server RSS (MiB) | Errors | Result |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|:---|
| 100 | 15,300 | 6.51 | 5.44 | 12.54 | 0.18 | 5.06 | 129.36 | 0 | Pass |
| 200 | 7,650 | 7.85 | 6.05 | 16.25 | 0.23 | 5.73 | 127.40 | 0 | Pass |
| 400 | 3,825 | 8.83 | 7.40 | 15.94 | 0.31 | 6.70 | 125.62 | 0 | Pass |
| **765** | **2,000** | **28.15** | **23.99** | **76.65** | **2.38** | **18.21** | **126.31** | **0** | **Pass** |

At 765 req/s (60× the modeled real-world peak of 12.75 req/s), overall ingest p95 was **28.15 ms** against the **50 ms** limit and peak server RSS was **126.31 MiB** against the **512 MiB** limit. The benchmark labels RSS as `MB` and calculates it in MiB.

### Gate 2: itemized monthly cost model at most $300, at most $500 at peak

| Proving tests | CI evidence |
|---|---|
| [Itemized monthly cost model](cost-model.md) | **$167.95/month** at 15,488 MAU and **$450.28/month** in the modeled peak scenario. Storage and backups use the [full-scale run](https://github.com/rubixnet/bounty/actions/runs/48059104218) measurement of 10,002,137,088 bytes across 6,688,496 Work Buckets (1,495.42 bytes per bucket with indexes and related rows). The server used 126.3 MiB peak RSS at 60× modeled real-world peak request rate. |

### Gate 3: recomputing a submitted Audit Bundle against anchored tips catches backdating, `frame_digest` tampering and clock skew

| Proving tests (Postgres-backed, Linux only) | CI evidence |
|---|---|
| `traction-server/tests/postgres_submission.rs::a_backdated_tip_is_late_anchor_red_when_common_and_yellow_when_rare`, `::a_cut_tail_is_red_because_an_anchor_is_missing_from_the_bundle`, `::rows_that_differ_from_the_live_sync_are_red`, `::a_rewritten_chain_with_the_same_key_fails_against_the_stored_anchors`, `::a_changed_frame_digest_is_red`, `::two_device_clock_skew_is_yellow_with_clock_skew_and_multi_device_overlap`; `tests/e2e_daemon.rs::traction_submit_sends_a_real_daemons_bundle_and_the_server_triages_it` | `Postgres 17 (ubuntu-latest)` green in `47615860046` (`7195279`), and earlier in `46003549496` (`01b596f`) and `47261221880` (`6246027`). `.scratch/step-4/spec.md` records this gate as ticked; the `docs/steps.md` box is left for the human. |

### Gate 4: `HeuristicEngine` with zero network calls; `JevEngine` contract tests

| Proving tests | CI evidence |
|---|---|
| `traction-server/src/heuristic.rs` tests `the_engine_runs_with_no_network_and_no_runtime`, `telemetry_tier_never_changes_the_colour`, `each_yellow_signal_alone_makes_yellow`; `tests/jev.rs::the_request_has_the_schema_shape_the_pinned_model_and_the_bearer_key`, `::no_choice_has_a_catch_all_other_and_each_has_a_companion_fits_noul`, `::nothing_fits_routes_to_yellow_and_a_fitting_option_uses_its_colour`, `::jev_escalates_heuristic_but_never_downgrades_it`, `::two_score_distributions_with_the_same_mean_route_differently`, `::noul_thresholds_start_at_0_7_and_0_3`, `::frames_under_280_px_are_skipped_and_an_all_skipped_bundle_is_at_least_yellow`, `::frames_go_only_with_submitted_or_flagged_bundles_with_the_danger_zone_header`, `::spend_never_crosses_the_monthly_limit_across_submissions_and_restarts`; `tests/transcode.rs::a_large_frame_is_downscaled_to_a_1568_px_longest_side_baseline_jpeg` | `Rust` green on all 3 OSes in `47615860046` (`7195279`), and earlier in `46003549496` (`01b596f`) and `47261221880` (`6246027`). `.scratch/step-4/spec.md` records this gate as ticked; the `docs/steps.md` box is left for the human. |

## Items for the human at sign-off

1. Ticked at human sign-off on 2026-12-06, citing run `47615860046`: Step 1 boxes 2, 3, 5 (both halves), 6 and 7; Step 2 box 6 (run link and macOS skip line now in `.scratch/step-2/issues/04-anti-spoof-suite-and-step-2-gate.md`); Step 4 Gates 3 and 4. Step 5 Gate 1 was ticked at the same time (evidence and dispositions in `docs/redteam-step-5.md`).
2. Step 1 box 5's tray half rests on the bus, CLI and Tray Helper client tests; no CI test clicks the real tray icon or presses the real hotkey.
3. Step 4 Gates 1 and 2 are ticked in `docs/steps.md`. The full-scale ladder passed on the load-fix commit, and all 11 CI jobs passed on the merge commit on `main`. [Full-scale load](https://github.com/rubixnet/bounty/actions/runs/48059104218) · [Merged `main` CI](https://github.com/rubixnet/bounty/actions/runs/48235823425)
