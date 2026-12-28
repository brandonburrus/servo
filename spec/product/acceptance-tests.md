---
type: Acceptance Test Map
title: Acceptance tests
description: "Which offline tests prove each acceptance criterion and edge case of the feature requirements, and which criteria wait for a feature."
tags: [spec, product, requirements, testing]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-27T00:00:00Z" }
---

# Acceptance tests

**Part of**: [PRD](../PRD.md) · **Criteria**: [Feature requirements](requirements.md) · **Strategy**: [Testing strategy](../tech/quality.md#testing-strategy)

Each entry quotes the opening words of one acceptance criterion, or stands for the edge cases of its area, and names the
tests that prove it. The list is the evidence for a criterion and not every test that touches it. None of these tests
needs a real model or a person. They run on every pull request, except the benchmark runner's own Python tests, which
`task verify` runs.

`task spec:lint` fails when a criterion has no entry, when an entry matches no criterion, and when a test named here is
gone or ignored. A criterion whose feature is not built says `Waiting on` and the feature's ID, and the check fails once
that feature is delivered.

## Agent loop with a single bash tool

- "The model can only act through bash"
  - `sdk/src/protocol/tool/tests.rs::offers_exactly_one_tool`
  - `testing/e2e/tests/scenarios.rs::a_tool_call_runs_a_real_command_and_reports_back`
- "A directory change in one fresh command"
  - `core/src/shell/tests.rs::a_change_of_directory_ends_with_its_command`
  - `testing/e2e/tests/named_shells.rs::a_shell_keeps_its_folder_and_exported_variables`
- "A command exceeding its timeout"
  - `core/src/shell/tests.rs::a_command_that_outlives_its_timeout_is_killed`
  - `core/src/shell/tests.rs::a_timeout_kills_what_the_command_started`
  - `core/src/shell/tests.rs::a_result_header_reports_the_exit_signal_timeout_and_duration`
- "Output larger than the inline limit"
  - `core/src/shell/tests.rs::long_output_keeps_the_head_and_the_tail`
  - `core/src/shell/tests.rs::a_long_command_saves_the_whole_output`
  - `core/src/shell/tests.rs::a_spill_past_its_cap_warns_names_the_file_and_drains_the_command`
- "Several commands requested in one model reply"
  - `testing/testkit/tests/loop.rs::several_calls_in_one_reply_run_in_order_and_each_gets_one_result`
- "A malformed command request"
  - `testing/testkit/tests/loop.rs::a_call_that_will_not_parse_becomes_its_own_result`
- "Works with any OpenAI-compatible"
  - `testing/e2e/tests/scenarios.rs::a_prompt_goes_out_and_the_answer_comes_back`
  - `testing/e2e/tests/messages.rs::a_session_keeps_its_thinking_recovers_from_a_refusal_and_can_be_inspected`
  - `testing/e2e/tests/responses.rs::a_session_keeps_its_thinking_recovers_from_a_refusal_and_can_be_inspected`
  - `testing/e2e/tests/interactions.rs::a_session_carries_its_thinking_across_processes_and_can_be_inspected`
  - `testing/e2e/tests/generate_content.rs::a_session_keeps_its_signatures_through_a_tool_call_and_a_resume_and_can_be_inspected`
- "The reply streams as the endpoint sends it"
  - `testing/e2e/tests/scenarios.rs::a_reply_is_drawn_while_the_turn_is_still_running`
  - `testing/e2e/tests/scenarios.rs::no_stream_gives_the_answer_once_and_nothing_else`
- "Transient endpoint failures"
  - `testing/e2e/tests/scenarios.rs::a_failing_endpoint_is_retried_and_the_run_still_finishes`
  - `testing/e2e/tests/scenarios.rs::a_dropped_connection_is_retried_and_the_run_still_finishes`
  - `core/src/retry/tests.rs::waits_double_and_stop_at_the_ceiling`
- "The API key is not visible"
  - `core/src/config/tests.rs::every_provider_key_is_withheld_from_commands`
  - `core/src/shell/tests.rs::a_withheld_variable_reaches_neither_later_commands_nor_background_jobs`
  - `cli/src/app/tests.rs::a_shell_withholds_the_variable_the_endpoint_reads_its_key_from`
- "Edge cases"
  - `testing/testkit/tests/loop.rs::a_reply_with_no_calls_ends_the_turn`
  - `core/src/shell/tests.rs::a_command_that_waits_for_input_gets_its_end_at_once`
  - `core/src/shell/tests.rs::binary_output_names_the_saved_file`
  - `core/src/shell/tests.rs::a_binary_output_is_saved_and_named`

## Plugin system and command index

- "A plugin adds a command"
  - `testing/e2e/tests/scenarios.rs::a_plugin_command_runs_through_its_shim_and_reports_both_ends`
- "Any optional plugin, including the TUI"
  - `core/src/plugins/tests.rs::a_disabled_plugin_is_not_asked_to_register`
  - `testing/e2e/tests/scenarios.rs::a_headless_run_works_with_the_tui_plugin_disabled`
  - `core/src/plugins/tests.rs::a_required_plugin_cannot_be_disabled`
- "Two plugins registering the same command name"
  - `core/src/plugins/tests.rs::two_plugins_cannot_install_one_command_name`
- "Only each command's name and short description"
  - `core/src/prompt/tests.rs::the_index_lists_one_line_per_command_in_order`
  - `testing/e2e/tests/inspect.rs::the_fixture_plugin_reaches_the_prompt_and_the_index`
- "`servo session inspect --system-prompt` shows"
  - `cli/src/inspect/tests.rs::the_human_report_prints_the_prompt_then_its_sizes`
- "Exceeding the configurable soft prompt budget"
  - `testing/e2e/tests/inspect.rs::an_over_budget_prompt_warns_once_in_the_human_report`
- "A plugin can block a command"
  - `testing/testkit/tests/hooks.rs::a_denied_call_never_runs_and_the_model_is_told_who_refused_it`
- "A plugin can start a child session"
  - `testing/e2e/tests/scenarios.rs::a_plugin_command_starts_a_child_session_and_reads_its_answer`
- "A plugin listing shows each plugin"
  - `testing/e2e/tests/scenarios.rs::a_build_lists_its_plugins_and_what_they_contribute`
  - `cli/src/plugins/tests.rs::a_disabled_plugin_is_listed_with_nothing_under_it`
- "Edge cases"
  - `core/src/dispatch/tests.rs::a_shim_replaces_what_it_finds_and_says_which_names_it_shadows`
  - `testing/e2e/tests/scenarios.rs::a_shim_is_reached_with_another_directory_ahead_on_path`
  - `core/src/plugins/tests.rs::a_register_failure_names_the_plugin`

## Interactive terminal UI

- "Multi-line input with history recall"
  - `plugins/tui/src/app/tests.rs::shift_enter_inserts_a_newline_instead_of_sending`
  - `plugins/tui/src/app/tests.rs::the_arrows_walk_the_prompts_that_were_sent`
- "Model replies stream as rendered Markdown"
  - `plugins/tui/src/view/tests.rs::a_reply_streams_as_markdown_beside_the_command_it_ran`
  - `plugins/tui/src/view/tests.rs::a_scripted_reply_stream_draws_each_delta_through_its_cache`
- "Each command shows as a block"
  - `plugins/tui/src/view/tests.rs::the_level_says_how_much_of_a_command_is_drawn`
  - `plugins/tui/src/view/tests.rs::an_expanded_command_shows_the_lines_the_preview_left_out`
  - `plugins/tui/src/view/tests.rs::a_captured_output_names_no_path_either_way`
- "`tui.transcript_verbosity` is `full` or `condensed`"
  - `plugins/tui/src/view/tests.rs::a_closed_group_folds_into_one_summary_row`
  - `plugins/tui/src/view/tests.rs::a_summary_names_only_the_halves_it_has`
  - `plugins/tui/src/view/tests.rs::full_verbosity_keeps_a_group_unfolded`
  - `plugins/tui/src/app/tests.rs::a_group_counts_only_successful_background_job_starts`
  - `plugins/tui/src/app/tests.rs::a_call_that_ran_mcp_tools_counts_them_and_not_itself`
  - `plugins/tui/src/app/tests.rs::listing_searching_and_help_call_no_mcp_tool`
  - `plugins/tui/src/app/tests.rs::questions_are_counted_apart_from_the_commands_that_asked_them`
  - `plugins/tui/src/app/tests.rs::a_group_counts_the_skills_loaded_apart_from_the_commands_run`
  - `plugins/tui/src/app/tests.rs::a_settled_tail_thought_folds_into_the_work_summary`
  - `plugins/tui/src/app/tests.rs::ctrl_o_toggles_an_expandable_group_but_not_a_running_command`
- "The title line shows the folder"
  - `plugins/tui/src/view/tests.rs::the_title_and_status_rows_at_80_columns`
  - `testing/e2e/tests/tui.rs::a_quit_straight_after_a_send_names_the_session_it_kept`
- "`/model` switches the model"
  - `core/src/session/tests.rs::the_next_turn_asks_the_model_the_session_switched_to`
  - `core/src/session/tests.rs::a_model_switch_is_committed_and_used_from_the_next_turn`
  - `core/src/session/tests.rs::a_model_that_does_not_resolve_leaves_the_session_alone`
  - `core/src/fold/tests.rs::the_last_model_change_is_the_one_a_resume_reaches`
  - `plugins/commands/src/model/tests.rs::asking_for_a_model_waits_for_the_turn_to_end`
  - `plugins/commands/src/model/tests.rs::a_model_that_was_not_taken_is_said_rather_than_claimed`
- "Enter sends a turn"
  - `plugins/tui/src/app/tests.rs::shift_enter_inserts_a_newline_instead_of_sending`
  - `plugins/tui/src/app/tests.rs::enter_follows_the_setting_while_a_turn_runs_and_ctrl_enter_does_the_other_thing`
  - `plugins/tui/src/app/tests.rs::alt_enter_is_the_alternate_submit_where_ctrl_enter_cannot_be_sent`
  - `plugins/tui/src/view/tests.rs::the_alternate_key_hint_names_alt_enter_where_ctrl_enter_cannot_be_sent`
  - `plugins/tui/src/app/tests.rs::the_arrows_walk_the_prompts_that_were_sent`
- "Ctrl-C or Esc during a turn"
  - `testing/e2e/tests/tui.rs::ctrl_c_stops_a_turn_that_is_still_running`
  - `testing/e2e/tests/tui.rs::ctrl_c_stops_the_child_a_delegate_is_waiting_on`
  - `testing/e2e/tests/scenarios.rs::ctrl_c_stops_a_command_two_sessions_down_that_ignores_it`
  - `plugins/tui/src/app/tests.rs::ctrl_c_asks_to_leave_only_from_an_idle_empty_prompt`
- "Slash commands:"
  - `testing/e2e/tests/tui.rs::help_lists_the_commands_this_build_has_and_writes_the_one_chosen`
  - `testing/e2e/tests/tui.rs::clear_starts_over_and_names_the_session_it_leaves`
  - `plugins/tui/src/commands/tests.rs::a_resumed_session_is_the_row_that_was_picked`
  - `testing/e2e/tests/tui.rs::copy_pipes_the_reply_as_it_was_written_to_the_clipboard_tool`
  - `plugins/tui/src/clipboard/tests.rs::a_copy_leaves_out_what_a_terminal_would_act_on`
  - `plugins/tui/src/commands/tests.rs::an_alias_reaches_the_command_it_aliases`
- "A paste is not typing"
  - `plugins/tui/src/input/tests.rs::a_large_paste_is_held_behind_a_placeholder`
  - `plugins/tui/src/input/tests.rs::a_pastes_line_breaks_are_line_feeds`
  - `testing/e2e/tests/tui.rs::a_pasted_path_is_a_turn_and_a_large_paste_is_sent_whole`
- "One completion list names commands and skills"
  - `testing/e2e/tests/tui.rs::one_list_completes_files_and_commands_and_names_where_its_rows_come_from`
  - `plugins/tui/src/menu/tests.rs::a_later_slash_opens_the_skills_and_replaces_only_its_word`
  - `testing/e2e/tests/tui.rs::a_line_sends_the_model_the_skill_and_the_file_it_names`
  - `core/src/names/index/tests.rs::a_scan_offers_the_workspace_and_leaves_out_what_is_not_worth_offering`
  - `core/src/names/index/tests.rs::an_old_reading_is_offered_while_a_new_one_is_made`
  - `testing/e2e/tests/tui/references.rs::an_issue_is_picked_from_the_list_and_sent_with_its_text`
- "A typed `@path` sends"
  - `testing/e2e/tests/tui.rs::a_mention_sends_the_file_after_the_line_and_a_missing_one_is_said`
  - `core/src/names/tests.rs::what_cannot_be_read_says_why`
  - `testing/testkit/tests/queue/names.rs::a_file_the_sandbox_protects_is_not_read`
  - `plugins/tui/src/view/tests.rs::the_files_a_line_named_are_a_row_each_under_it`
- "A typed `#<number>` naming"
  - `testing/e2e/tests/tui/references.rs::an_issue_is_picked_from_the_list_and_sent_with_its_text`
  - `testing/e2e/tests/tui/references.rs::a_number_is_a_word_where_there_are_no_issues`
  - `core/src/names/tests.rs::a_number_that_cannot_be_looked_up_is_sent_as_typed`
  - `core/src/names/tests.rs::what_the_numbers_of_a_line_bring_in_has_a_limit`
- "A typed `!command` runs"
  - `testing/e2e/tests/tui.rs::a_bang_line_runs_a_command_without_a_turn_and_the_model_reads_it_next`
  - `plugins/tui/src/app/tests.rs::a_command_waits_for_the_turn_to_end`
  - `testing/testkit/tests/shell.rs::an_interrupt_stops_the_command_and_the_session_is_idle_again`
  - `plugins/tui/src/app/tests.rs::a_command_with_a_hidden_paste_is_shown_before_it_runs`
- "Ctrl-E, between turns"
  - `testing/e2e/tests/tui.rs::ctrl_e_writes_the_line_in_the_editor_and_the_surface_comes_back`
  - `testing/e2e/tests/tui.rs::a_failed_editor_changes_nothing_and_no_editor_says_how_to_have_one`
- "Disabling the UI plugin"
  - `testing/e2e/tests/scenarios.rs::a_headless_run_works_with_the_tui_plugin_disabled`
- "Edge cases"
  - `plugins/tui/src/view/tests.rs::a_resize_in_the_middle_of_a_reply_reflows_it_without_losing_a_word`
  - `plugins/tui/src/view/tests.rs::a_width_change_keeps_a_scrolled_reader_on_the_same_message_and_row`
  - `plugins/tui/src/view/tests.rs::a_live_tools_output_never_draws_past_the_live_cap`

## Session persistence and resume

- "Every committed message, command, and result"
  - `testing/e2e/tests/scenarios.rs::a_session_killed_mid_command_resumes_where_it_stopped`
- "A killed session resumes"
  - `testing/e2e/tests/scenarios.rs::a_session_killed_mid_command_resumes_where_it_stopped`
  - `testing/testkit/tests/resume.rs::a_turn_cut_mid_command_resumes_with_the_call_marked_interrupted`
- "`servo session ls` lists sessions"
  - `testing/e2e/tests/scenarios.rs::a_stored_session_shows_up_in_the_listing`
  - `cli/src/sessions/tests.rs::a_listing_with_directories_keeps_its_columns_aligned`
- "`servo run --resume` with no id"
  - `testing/e2e/tests/resume.rs::a_subfolder_lists_the_repository_and_continues_the_latest_of_its_checkout`
  - `testing/e2e/tests/scenarios.rs::a_resume_with_no_id_continues_the_parent_even_when_its_child_holds_the_newest_log`
  - `cli/src/child/tests.rs::a_resumed_child_keeps_the_filter_it_was_spawned_under`
- "A session killed while a plugin's child session"
  - `testing/e2e/tests/scenarios.rs::a_resume_stops_the_command_a_killed_child_left_running_and_closes_the_child`
  - `testing/e2e/tests/scenarios.rs::a_resume_settles_every_level_below_it_not_only_the_child`
  - `cli/src/assemble/tests.rs::a_session_another_process_holds_is_unsettled_and_not_looked_below`
- "A session open in one Servo process"
  - `core/src/store/tests.rs::a_second_writer_is_told_who_has_the_session`
- "Edge cases"
  - `core/src/store/tests.rs::a_truncated_tail_is_recorded_in_the_session_directory`
  - `testing/e2e/tests/hosts/broken.rs::a_session_that_cannot_write_its_log_says_so_and_ends`
  - `testing/testkit/tests/loop.rs::a_log_that_dies_on_model_request_does_not_ask_the_model`

## Inspectability

- "Each request to the model can be reproduced"
  - `core/src/replay/tests.rs::a_sessions_request_replays_to_the_bytes_the_encoder_sent`
  - `testing/e2e/tests/inspect.rs::a_stored_response_is_inspected_and_its_parsed_reply_verified`
  - `cli/src/inspect/tests.rs::the_response_json_report_states_fidelity_and_verified_blob`
- "Credentials never appear"
  - `core/src/telemetry/tests.rs::include_content_redacts_configured_secrets_and_endpoint_urls`
  - `core/src/session/tests.rs::endpoint_secrets_are_redacted_from_session_output_spill_transcript_and_log`
  - `core/src/logging/tests.rs::every_record_is_one_escaped_redacted_line`
- "Traces are off by default"
  - `cli/src/telemetry/tests.rs::no_otlp_config_means_no_trace_handle_and_no_warning`
  - `core/src/telemetry/tests.rs::all_six_spans_correlate_by_event_ids`
- "Message contents are excluded"
  - `core/src/telemetry/tests.rs::default_export_omits_all_interaction_content`
- "`servo session inspect --system-prompt` prints"
  - `cli/src/inspect/tests.rs::the_human_report_prints_the_prompt_then_its_sizes`
  - `plugins/commands/src/inspect/tests.rs::the_prompt_and_the_tools_are_read_whole`
- "`/inspect` in the terminal UI"
  - `testing/e2e/tests/tui.rs::inspect_lists_the_steps_and_opens_what_is_behind_one`
  - `plugins/commands/src/inspect/tests.rs::every_step_is_a_row_that_says_how_it_came_out`
  - `plugins/commands/src/inspect/tests.rs::an_agent_is_gone_into_and_counts_for_the_session`
  - `plugins/commands/src/inspect/tests.rs::the_records_of_a_message_lead_to_their_steps`
  - `core/src/inspect/tests.rs::a_record_the_log_has_no_line_for_has_none`
- "`servo session inspect request <session> <seq>`"
  - `core/src/replay/tests.rs::a_sessions_request_replays_to_the_bytes_the_encoder_sent`
  - `core/src/replay/tests.rs::a_missing_prompt_blob_is_refused_naming_the_blob`
  - `core/src/replay/tests.rs::an_unsupported_encoder_version_is_refused_naming_the_supported_versions`
  - `core/src/replay/tests.rs::a_seq_that_names_another_kind_of_event_is_refused`
  - `core/src/replay/tests.rs::a_body_whose_hash_disagrees_with_the_record_is_refused`
  - `core/src/replay/tests.rs::a_body_whose_length_disagrees_with_the_record_is_refused`
  - `testing/e2e/tests/inspect.rs::a_running_sessions_request_is_inspected_without_waiting_for_its_writer`
- "Edge cases"
  - `testing/e2e/tests/scenarios.rs::an_unreachable_telemetry_collector_warns_and_the_run_completes`

## Background jobs

- "Starting a background command"
  - `testing/e2e/tests/scenarios.rs::background_jobs_start_wake_log_list_and_stop_with_the_session`
- "The model can list jobs"
  - `testing/e2e/tests/scenarios.rs::background_jobs_start_wake_log_list_and_stop_with_the_session`
  - `plugins/jobs/src/manager/tests.rs::start_list_logs_and_kill_reconcile_through_the_host`
- "Jobs still running when the session ends"
  - `testing/e2e/tests/scenarios.rs::background_jobs_start_wake_log_list_and_stop_with_the_session`
- "Edge cases"
  - `core/src/background/tests.rs::logs_are_capped_and_mark_truncation`

## Checkpoints and undo

- "A `bash` call that changes the checkout"
  - `plugins/checkpoints/src/hooks/tests.rs::a_call_that_changes_a_file_is_a_row_named_for_what_it_was_for`
  - `plugins/checkpoints/src/hooks/tests.rs::a_call_that_changes_nothing_is_no_row`
- "`/undo` lists the restore points"
  - `plugins/checkpoints/src/undo/page/tests.rs::the_points_are_under_the_messages_that_led_to_them`
  - `plugins/checkpoints/src/undo/page/tests.rs::a_point_says_what_going_back_to_it_does_to_the_files_now`
  - `plugins/checkpoints/src/undo/page/tests.rs::a_file_shows_the_lines_that_go_and_the_ones_that_come_back`
  - `plugins/checkpoints/src/undo/tests.rs::pressing_escape_changes_nothing`
- "Confirming a restore point"
  - `testing/e2e/tests/tui.rs::undo_restores_the_files_a_turn_changed_and_names_what_it_restored`
  - `plugins/checkpoints/src/undo/tests.rs::picking_a_change_puts_the_files_back_and_names_what_moved`
  - `plugins/checkpoints/src/summary/tests.rs::a_long_list_names_twenty_paths_and_counts_the_rest`
- "A file the model deleted"
  - `plugins/checkpoints/src/shadow/tests.rs::an_undo_recreates_a_file_deleted_since`
  - `plugins/checkpoints/src/shadow/tests.rs::an_undo_removes_a_file_created_since_and_the_directories_it_leaves_empty`
- "Ignored files are never captured"
  - `plugins/checkpoints/src/shadow/tests.rs::files_the_checkout_ignores_are_not_captured`
  - `plugins/checkpoints/src/shadow/tests.rs::an_undo_leaves_files_the_checkout_ignores_alone`
- "A file matched by `checkpoints.exclude`"
  - `plugins/checkpoints/src/shadow/tests.rs::a_file_the_checkout_tracks_is_skipped_when_a_pattern_matches_it`
  - `plugins/checkpoints/src/shadow/tests.rs::a_pattern_added_after_capture_keeps_older_rows_from_putting_a_file_back`
  - `plugins/checkpoints/src/shadow/tests.rs::a_file_the_checkout_starts_to_ignore_is_never_put_back_by_an_older_restore_point`
- "Changes made between calls"
  - `plugins/checkpoints/src/shadow/tests.rs::changes_made_by_hand_become_an_outside_row_and_are_named_by_the_undo`
  - `plugins/checkpoints/src/undo/tests.rs::the_persons_own_changes_are_saved_first_and_named`
  - `testing/e2e/tests/tui.rs::undo_reaches_back_past_a_hand_edit_leaves_ignored_files_alone_and_can_be_undone`
- "An undo is itself a restore point"
  - `plugins/checkpoints/src/shadow/tests.rs::undoing_an_undo_restores_the_state_before_the_undo`
  - `plugins/checkpoints/src/undo/tests.rs::an_undo_can_itself_be_undone`
- "At most `checkpoints.max_history`"
  - `plugins/checkpoints/src/settings/tests.rs::nothing_configured_keeps_fifty_restore_points`
  - `plugins/checkpoints/src/shadow/tests.rs::retention_keeps_the_newest_rows_and_the_oldest_kept_one_still_undoes`
  - `plugins/checkpoints/src/shadow/tests.rs::the_first_row_since_the_owners_message_outlives_the_history_until_they_speak_again`
  - `plugins/checkpoints/src/hooks/tests.rs::the_end_of_a_session_reclaims_what_dropped_rows_held`
- "The checkout's git history is untouched"
  - `plugins/checkpoints/src/shadow/tests.rs::a_snapshot_changes_nothing_in_the_users_repository`
  - `plugins/checkpoints/src/shadow/tests.rs::an_undo_changes_nothing_in_the_users_repository`
- "Outside a git checkout"
  - `plugins/checkpoints/src/hooks/tests.rs::outside_a_checkout_the_plugin_says_so_once_and_stays_off`
  - `plugins/checkpoints/src/undo/tests.rs::a_directory_that_is_not_a_checkout_is_named`
- "`/undo` says when there is nothing to undo"
  - `plugins/checkpoints/src/undo/tests.rs::before_any_call_there_is_nothing_to_undo_and_no_repository_is_made`
  - `plugins/checkpoints/src/undo/tests.rs::a_running_turn_refuses_the_undo`
  - `plugins/checkpoints/src/undo/tests.rs::a_session_whose_checkpoint_hooks_are_off_refuses_the_undo_and_changes_nothing`
- "A restore point's label is"
  - `plugins/checkpoints/src/hooks/tests.rs::a_credential_in_a_description_is_scrubbed_before_the_label_is_kept`
  - `plugins/checkpoints/src/hooks/tests.rs::a_call_without_a_description_is_not_named_for_its_command`
- "The next message the person sends"
  - `plugins/checkpoints/src/hooks/tests.rs::what_an_undo_left_is_appended_to_the_next_message_once`
- "A restore that cannot be completed"
  - `plugins/checkpoints/src/shadow/tests.rs::a_restore_that_fails_partway_is_rolled_back_and_the_refusal_says_both`
  - `plugins/checkpoints/src/shadow/tests.rs::an_undo_needing_an_object_that_is_gone_is_refused_and_changes_nothing`
- "A resumed session lists"
  - `plugins/checkpoints/src/shadow/tests.rs::row_numbers_and_history_survive_reopening_the_shadow`
  - `core/src/store/tests.rs::a_fork_starts_with_none_of_its_sources_plugin_state`
- "Edge cases"
  - `plugins/checkpoints/src/shadow/tests.rs::a_change_inside_only_a_nested_repository_is_not_a_change`
  - `plugins/checkpoints/src/shadow/tests.rs::a_nested_repository_that_moved_on_is_left_as_it_is`
  - `plugins/checkpoints/src/shadow/tests.rs::symlinks_and_the_executable_bit_survive_an_undo`
  - `plugins/checkpoints/src/shadow/tests.rs::a_directory_holding_ignored_files_where_a_file_must_return_is_refused_untouched`
  - `plugins/checkpoints/src/shadow/tests.rs::an_ignored_file_an_undo_would_overwrite_with_other_content_is_refused`
  - `plugins/checkpoints/src/hooks/tests.rs::every_call_looks_for_outside_changes_before_it_runs`
  - `plugins/checkpoints/src/undo/tests.rs::changes_from_an_interrupted_first_call_can_be_picked_and_undone`
  - `plugins/checkpoints/src/shadow/tests.rs::pruning_deletes_only_what_dropped_rows_alone_held_and_then_the_marker`
  - `plugins/checkpoints/src/hooks/tests.rs::a_session_with_no_handle_on_itself_checkpoints_nothing`
  - `plugins/checkpoints/src/shadow/tests.rs::an_undo_needing_an_object_that_is_gone_is_refused_and_changes_nothing`

## Evaluation and test harness

- "The offline suite never calls a real model"
  - Held by the suite's setup: the end-to-end harness clears the environment, gives Servo a made-up key and points it at the mock server, and CI runs the suite on every pull request.
- "The offline suite covers acceptance criteria"
  - Held by this page and its check.
- "The benchmark runner uses a fixed task list"
  - `evals/benchmark/tests/test_cli.py::test_build_job_config_uses_fixed_dataset_and_model`
  - `evals/benchmark/tests/test_pricing_events.py::test_fixed_pricing_and_cached_clamp`
  - `evals/benchmark/tests/test_adapter.py::test_run_command_records_servo_artifacts`
  - `evals/benchmark/tests/test_compare.py::test_committed_baseline_template_matches_the_fixed_subset`
- "Results include per-task"
  - `evals/benchmark/tests/test_report.py::test_build_report_classifies_tasks_and_aggregates`
- "Edge cases"
  - `evals/benchmark/tests/test_report.py::test_report_records_harbor_exception_for_infra_failure`
