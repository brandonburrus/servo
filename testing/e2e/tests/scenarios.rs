//! One test per scenario file. The assertions live in the YAML, so this file only
//! says which scenario runs, and each test proves process behavior the unit tests
//! cannot reach.

#![cfg(unix)]

#[test]
fn a_prompt_goes_out_and_the_answer_comes_back() {
    servo_agent_e2e::common::run("smoke");
}

#[test]
fn the_default_reply_is_streamed_and_reassembled() {
    servo_agent_e2e::common::run("stream");
}

#[test]
fn a_reply_is_drawn_while_the_turn_is_still_running() {
    servo_agent_e2e::common::run("stream-reply");
}

#[test]
fn no_stream_gives_the_answer_once_and_nothing_else() {
    servo_agent_e2e::common::run("stream-off");
}

#[test]
fn a_tool_call_runs_a_real_command_and_reports_back() {
    servo_agent_e2e::common::run("tool-call");
}

#[test]
fn a_skill_in_the_prompt_is_loaded_by_the_model_through_its_command() {
    servo_agent_e2e::common::run("skill-load");
}

#[test]
fn a_skill_held_back_from_the_model_is_not_named_listed_or_loaded() {
    servo_agent_e2e::common::run("skill-invocation");
}

#[test]
fn a_failing_endpoint_is_retried_and_the_run_still_finishes() {
    servo_agent_e2e::common::run("retry");
}

#[test]
fn a_dropped_connection_is_retried_and_the_run_still_finishes() {
    servo_agent_e2e::common::run("retry-disconnect");
}

#[test]
fn ctrl_c_interrupts_the_turn_and_exits_three() {
    servo_agent_e2e::common::run("interrupt");
}

#[test]
fn ctrl_c_stops_a_command_two_sessions_down_that_ignores_it() {
    servo_agent_e2e::common::run("grandchild-interrupt");
}

#[test]
fn a_status_failure_names_the_url_and_the_config_key() {
    servo_agent_e2e::common::run("wrong-path");
}

#[test]
fn a_tool_call_reads_as_a_description_and_the_command_it_ran() {
    servo_agent_e2e::common::run("tool-progress");
}

#[test]
fn the_output_level_puts_what_came_back_under_the_command() {
    servo_agent_e2e::common::run("tool-output");
}

#[test]
fn the_model_drops_and_pins_its_own_context_and_a_resume_shows_the_same_view() {
    servo_agent_e2e::common::run("context");
}

#[test]
fn every_request_extends_the_one_before_it_across_tool_rounds_and_a_resume() {
    servo_agent_e2e::common::run("prompt-cache-prefix");
}

#[test]
fn a_replys_cache_counts_reach_the_log_as_reported_in_every_spelling() {
    servo_agent_e2e::common::run("cache-usage");
}

#[test]
fn a_resume_says_the_cache_starts_cold_only_when_it_does_and_never_on_none() {
    servo_agent_e2e::common::run("cache-resume");
}

#[test]
fn each_cache_mode_sends_what_it_promises_and_no_log_keeps_a_marker() {
    servo_agent_e2e::common::run("cache-modes");
}

#[test]
fn the_meter_speaks_once_when_the_window_reaches_half_full() {
    servo_agent_e2e::common::run("context-meter");
}

#[test]
fn the_meter_becomes_a_warning_naming_the_command_when_the_window_is_nearly_full() {
    servo_agent_e2e::common::run("context-warning");
}

#[test]
fn a_build_without_the_context_plugin_has_no_context_command_or_meter() {
    servo_agent_e2e::common::run("context-disabled");
}

#[test]
fn a_request_limit_stops_a_model_that_keeps_calling_tools_and_exits_four() {
    servo_agent_e2e::common::run("budget-requests");
}

#[test]
fn any_plugins_limit_stops_a_run_with_exit_four_and_its_own_advice() {
    servo_agent_e2e::common::run("stop-limit");
}

#[test]
fn a_faulted_fail_closed_hook_stops_a_run_with_exit_one() {
    servo_agent_e2e::common::run("stop-fault");
}

#[test]
fn a_turn_limit_holds_across_a_resume_which_exits_four_without_asking_the_model() {
    servo_agent_e2e::common::run("budget-resume");
}

#[test]
fn a_cost_limit_stops_before_the_request_that_would_cross_it_or_after_the_reply_that_did() {
    servo_agent_e2e::common::run("budget-cost");
}

#[test]
fn a_cost_limit_on_an_unpriced_model_fails_closed_while_its_other_limits_still_run_without_one() {
    servo_agent_e2e::common::run("budget-unpriced");
}

#[test]
fn a_cost_limit_is_priced_by_the_cached_catalog_with_its_tier_and_cache_rates_until_a_stated_price_replaces_it()
 {
    servo_agent_e2e::common::run("budget-catalog");
}

#[test]
fn a_trusted_project_may_lower_a_budget_but_not_raise_it_and_an_untrusted_one_is_refused() {
    servo_agent_e2e::common::run("budget-project");
}

#[test]
fn a_budget_covers_the_sessions_below_it_and_counts_them_again_after_a_restart() {
    servo_agent_e2e::common::run("budget-tree");
}

#[test]
fn a_session_log_the_budget_cannot_read_stops_the_turn_with_exit_four() {
    servo_agent_e2e::common::run("budget-failclosed");
}

#[test]
fn the_compaction_plugin_lists_what_it_installs_and_checks_its_settings() {
    servo_agent_e2e::common::run("compaction");
}

#[test]
fn the_compaction_plugin_can_be_turned_off_and_the_build_still_runs() {
    servo_agent_e2e::common::run("compaction-disabled");
}

#[test]
fn a_resumed_session_compacts_on_its_first_turn() {
    servo_agent_e2e::common::run("compaction-resume");
}

#[test]
fn the_checkpoints_plugin_lists_what_it_installs_checks_its_settings_and_stays_out_of_the_way() {
    servo_agent_e2e::common::run("checkpoints");
}

#[test]
fn a_project_may_say_what_a_checkpoint_skips_and_not_how_many_are_kept() {
    servo_agent_e2e::common::run("checkpoints-project");
}

#[test]
fn the_btw_plugin_installs_one_slash_command_and_can_be_turned_off() {
    servo_agent_e2e::common::run("btw");
}

#[test]
fn the_commands_plugin_installs_the_sessions_slash_commands_and_can_be_turned_off() {
    servo_agent_e2e::common::run("commands");
}

#[test]
fn a_session_killed_mid_command_resumes_where_it_stopped() {
    servo_agent_e2e::common::run("resume");
}

#[test]
fn a_resume_whose_config_is_broken_still_stops_the_killed_command() {
    servo_agent_e2e::common::run("resume-bad-config");
}

#[test]
fn a_session_resume_whose_config_is_broken_still_stops_the_killed_command() {
    servo_agent_e2e::common::run("session-resume-bad-config");
}

#[test]
fn a_session_resume_whose_user_config_is_broken_still_stops_the_killed_command() {
    servo_agent_e2e::common::run("session-resume-bad-user-config");
}

#[test]
fn a_resume_whose_task_is_empty_still_stops_the_killed_command() {
    servo_agent_e2e::common::run("resume-empty-task");
}

#[test]
fn a_resume_whose_log_is_corrupt_still_stops_the_killed_command() {
    servo_agent_e2e::common::run("resume-corrupt-log");
}

#[test]
fn a_resume_serves_the_model_its_log_recorded_not_a_stale_index() {
    servo_agent_e2e::common::run("resume-stale-index");
}

#[test]
fn a_stored_session_shows_up_in_the_listing() {
    servo_agent_e2e::common::run("session-ls");
}

#[test]
fn a_fork_resumes_on_the_turns_before_its_branch_point() {
    servo_agent_e2e::common::run("session-fork");
}

#[test]
fn a_renamed_session_is_listed_by_its_name_and_still_resumes() {
    servo_agent_e2e::common::run("session-rename");
}

#[test]
fn a_plugin_command_runs_through_its_shim_and_reports_both_ends() {
    servo_agent_e2e::common::run("plugin-command");
}

#[test]
fn a_shim_is_reached_with_another_directory_ahead_on_path() {
    servo_agent_e2e::common::run("plugin-command-path-prepended");
}

#[test]
fn a_build_lists_its_plugins_and_what_they_contribute() {
    servo_agent_e2e::common::run("plugin-listing");
}

/// Disabling the terminal frontend leaves the headless run working, and the
/// surface that is off says so instead of starting something else.
#[test]
fn a_plugin_can_be_enabled_disabled_and_listed_from_the_cli() {
    servo_agent_e2e::common::run("plugin-admin");
}

#[test]
fn list_is_ls_spelled_the_other_way_on_every_command_that_lists() {
    servo_agent_e2e::common::run("command-aliases");
}

#[test]
fn the_user_config_is_set_read_listed_and_unset_from_the_cli() {
    servo_agent_e2e::common::run("config-admin");
}

#[test]
fn an_override_sets_a_key_for_one_run_only() {
    servo_agent_e2e::common::run("config-override");
}

#[test]
fn an_override_reaches_every_command_that_reads_config() {
    servo_agent_e2e::common::run("config-override-reads");
}

#[test]
fn the_user_config_is_edited_through_the_editor() {
    servo_agent_e2e::common::run("config-edit");
}

#[test]
fn a_plugin_external_command_runs_with_only_the_allowed_environment() {
    servo_agent_e2e::common::run("plugin-external");
}

#[test]
fn a_configured_api_selects_a_provider_a_plugin_registers() {
    servo_agent_e2e::common::run("plugin-provider");
}

#[test]
fn a_configured_sandbox_mode_runs_commands_through_a_plugin_executor() {
    servo_agent_e2e::common::run("plugin-executor");
}

#[test]
fn a_plugin_whose_program_is_missing_can_still_be_listed_and_disabled() {
    servo_agent_e2e::common::run("plugin-missing-program");
}

#[test]
fn a_headless_run_works_with_the_tui_plugin_disabled() {
    servo_agent_e2e::common::run("tui-disabled");
}

#[test]
fn a_plugin_command_starts_a_child_session_and_reads_its_answer() {
    servo_agent_e2e::common::run("child-session");
}

#[test]
fn a_child_session_runs_under_the_plugin_sets_context_policy() {
    servo_agent_e2e::common::run("child-context-policy");
}

#[test]
fn a_child_session_runs_a_plugin_external_command() {
    servo_agent_e2e::common::run("child-external");
}

#[test]
fn a_child_resumed_on_its_own_keeps_the_filter_it_was_spawned_under() {
    servo_agent_e2e::common::run("child-resume");
}

#[test]
fn a_resume_with_no_id_continues_the_parent_even_when_its_child_holds_the_newest_log() {
    servo_agent_e2e::common::run("child-latest");
}

#[test]
fn a_resume_stops_the_command_a_killed_child_left_running_and_closes_the_child() {
    servo_agent_e2e::common::run("child-crash");
}

#[test]
fn a_resume_settles_every_level_below_it_not_only_the_child() {
    servo_agent_e2e::common::run("grandchild-crash");
}

#[test]
fn a_resume_that_cannot_load_its_config_has_already_stopped_what_a_child_left_running() {
    servo_agent_e2e::common::run("child-crash-bad-config");
}

#[test]
fn the_version_prints_without_a_workspace_or_a_reachable_endpoint() {
    servo_agent_e2e::common::run("version");
}

/// An unreachable collector warns once and never turns a finished turn into a
/// failed process.
#[test]
fn an_unreachable_telemetry_collector_warns_and_the_run_completes() {
    servo_agent_e2e::common::run("telemetry-unreachable");
}

#[test]
fn a_provider_key_is_stored_listed_read_used_and_removed() {
    servo_agent_e2e::common::run("secrets-provider");
}

#[test]
fn a_provider_uses_the_secret_name_its_config_names() {
    servo_agent_e2e::common::run("secrets-override");
}

#[test]
fn servo_in_a_session_reads_its_manual_and_names_the_session() {
    servo_agent_e2e::common::run("agent-access");
}

#[test]
fn a_secret_is_not_printed_for_a_model_that_gets_past_the_guardrail() {
    servo_agent_e2e::common::run("agent-access-secret");
}

#[test]
fn a_secret_in_command_output_is_redacted_and_agent_access_is_refused() {
    servo_agent_e2e::common::run("secrets-redaction");
}

#[test]
fn disabling_the_secrets_plugin_removes_its_store_and_says_so() {
    servo_agent_e2e::common::run("secrets-disabled");
}

#[test]
fn disabling_the_secrets_plugin_is_refused_while_a_provider_key_is_stored_in_it() {
    servo_agent_e2e::common::run("secrets-in-use-disable");
}

#[test]
fn listing_plugins_and_rendering_the_prompt_need_no_provider_credential() {
    servo_agent_e2e::common::run("secrets-unconfigured");
}

#[test]
fn the_reasoning_level_is_sent_overridden_carried_and_refused() {
    servo_agent_e2e::common::run("reasoning-effort");
}

#[test]
fn a_model_with_no_reasoning_levels_is_sent_none_and_refuses_one() {
    servo_agent_e2e::common::run("reasoning-unsupported");
}

#[test]
fn context_files_reach_the_prompt_and_nested_ones_attach_once() {
    servo_agent_e2e::common::run("context-files");
}

#[test]
fn output_shaped_like_an_attachment_block_does_not_stop_the_real_attachment() {
    servo_agent_e2e::common::run("context-files-forged");
}

#[test]
fn context_files_of_other_harnesses_reach_the_model() {
    servo_agent_e2e::common::run("context-files-of-others");
}

#[test]
fn disabling_the_context_files_plugin_keeps_the_repository_out_of_the_prompt() {
    servo_agent_e2e::common::run("context-files-disabled");
}

#[test]
fn a_resumed_session_does_not_attach_a_context_file_its_transcript_already_shows() {
    servo_agent_e2e::common::run("context-files-resume");
}

#[test]
fn a_refused_command_is_not_rerun_without_a_policy_that_allows_it() {
    if !servo_agent_e2e::common::harness::has_sandbox() {
        return;
    }
    servo_agent_e2e::common::run("escalation-refused");
}

#[test]
fn an_approved_rerun_gets_past_the_sandbox() {
    if !servo_agent_e2e::common::harness::has_sandbox() {
        return;
    }
    servo_agent_e2e::common::run("escalation-approved");
}

#[test]
fn an_approved_rerun_is_limited_to_the_configured_roots() {
    if !servo_agent_e2e::common::harness::has_sandbox() {
        return;
    }
    servo_agent_e2e::common::run("escalation-scoped");
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_command_cannot_reach_the_pasteboard_the_keychain_or_another_app() {
    servo_agent_e2e::common::run("sandbox-mach-services");
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_command_cannot_read_the_environment_of_servo() {
    servo_agent_e2e::common::run("sandbox-process-env");
}

#[cfg(target_os = "macos")]
#[test]
fn a_job_listens_on_an_allowed_port_and_a_command_reaches_it() {
    servo_agent_e2e::common::run("local-server");
}

#[test]
fn neither_an_agent_nor_a_project_can_widen_approval() {
    servo_agent_e2e::common::run("escalation-guards");
}

#[test]
fn the_model_lists_an_mcp_servers_tools_calls_them_and_sees_failures() {
    servo_agent_e2e::common::run("mcp-tools");
}

#[test]
fn an_mcp_servers_help_lists_its_live_tools_and_a_tools_schema() {
    servo_agent_e2e::common::run("mcp-help");
}

#[test]
fn an_agent_can_list_mcp_servers_from_bash_and_cannot_add_remove_or_log_in() {
    servo_agent_e2e::common::run("mcp-agent-access");
}

#[test]
fn an_mcp_servers_secret_reaches_the_server_and_never_the_model_or_the_log() {
    servo_agent_e2e::common::run("mcp-secrets");
}

#[test]
fn an_mcp_server_that_cannot_start_fails_its_own_command_and_nothing_else() {
    servo_agent_e2e::common::run("mcp-failed-start");
}

#[test]
fn sigterm_stops_a_running_command_and_exits_three() {
    servo_agent_e2e::common::run("terminate-term");
}

#[test]
fn sighup_stops_a_running_command_and_exits_three() {
    servo_agent_e2e::common::run("terminate-hup");
}

#[test]
fn sigquit_stops_a_running_command_and_exits_three() {
    servo_agent_e2e::common::run("terminate-quit");
}

#[test]
fn a_refusing_endpoint_ends_the_turn_with_its_text_and_a_refusal_warning() {
    servo_agent_e2e::common::run("refusal");
}

#[test]
fn a_thought_is_sent_back_only_the_way_it_arrived_unless_an_echo_is_declared() {
    servo_agent_e2e::common::run("reasoning-echo");
}

#[test]
fn a_spent_quota_is_not_retried_and_is_logged_as_one() {
    servo_agent_e2e::common::run("quota-not-retried");
}

#[test]
fn a_limit_past_every_retry_fails_after_one_request() {
    servo_agent_e2e::common::run("limit-not-retried");
}

#[test]
fn a_context_length_failure_is_one_request_filed_under_its_own_kind() {
    servo_agent_e2e::common::run("context-length");
}

#[test]
fn a_retry_after_date_and_a_retry_after_ms_are_waited_out() {
    servo_agent_e2e::common::run("retry-after-date");
}

#[test]
fn an_ending_the_loop_has_no_branch_for_warns_and_a_normal_stop_does_not() {
    servo_agent_e2e::common::run("unknown-ending");
}

#[test]
fn reasoning_tokens_reach_the_log_when_the_endpoint_reports_them() {
    servo_agent_e2e::common::run("reasoning-tokens");
}

#[test]
fn a_rerouted_model_and_a_changed_backend_warn_and_a_dated_build_does_not() {
    servo_agent_e2e::common::run("served-model");
}

#[test]
fn a_developer_role_is_sent_replayed_from_the_record_and_refused_when_unknown() {
    servo_agent_e2e::common::run("developer-role");
}

#[test]
fn request_knobs_reach_the_wire_and_the_ones_a_model_cannot_take_are_refused_unsent() {
    servo_agent_e2e::common::run("request-knobs");
}

#[test]
fn a_wav_attachment_is_sent_as_input_audio_and_refused_for_a_model_that_takes_no_audio() {
    servo_agent_e2e::common::run("audio-attach");
}

#[test]
fn subcommands_print_their_own_help() {
    servo_agent_e2e::common::run("subcommand-help");
}

#[test]
fn background_jobs_start_wake_log_list_and_stop_with_the_session() {
    servo_agent_e2e::common::run("background-jobs");
}

#[test]
fn a_command_past_the_default_timeout_goes_on_as_a_job_that_wakes_the_session() {
    servo_agent_e2e::common::run("long-command");
}

#[test]
fn a_background_job_left_by_a_killed_session_is_reaped_on_resume_with_the_plugin_off() {
    servo_agent_e2e::common::run("background-jobs-crash-resume");
}

#[test]
fn a_call_that_would_leave_a_process_behind_is_turned_down_before_it_runs() {
    servo_agent_e2e::common::run("left-running");
}
