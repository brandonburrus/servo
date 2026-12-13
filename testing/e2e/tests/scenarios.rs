//! One test per scenario file. The assertions live in the YAML, so this file only
//! says which scenario runs, and each test proves process behavior the unit tests
//! cannot reach.

#![cfg(unix)]

mod common;

#[test]
fn a_prompt_goes_out_and_the_answer_comes_back() {
    common::run("smoke");
}

#[test]
fn the_default_reply_is_streamed_and_reassembled() {
    common::run("stream");
}

#[test]
fn a_reply_is_drawn_while_the_turn_is_still_running() {
    common::run("stream-reply");
}

#[test]
fn no_stream_gives_the_answer_once_and_nothing_else() {
    common::run("stream-off");
}

#[test]
fn a_tool_call_runs_a_real_command_and_reports_back() {
    common::run("tool-call");
}

#[test]
fn a_failing_endpoint_is_retried_and_the_run_still_finishes() {
    common::run("retry");
}

#[test]
fn ctrl_c_interrupts_the_turn_and_exits_three() {
    common::run("interrupt");
}

#[test]
fn a_status_failure_names_the_url_and_the_config_key() {
    common::run("wrong-path");
}

#[test]
fn a_tool_call_reads_as_a_description_and_the_command_it_ran() {
    common::run("tool-progress");
}

#[test]
fn the_output_level_puts_what_came_back_under_the_command() {
    common::run("tool-output");
}

#[test]
fn a_session_killed_mid_command_resumes_where_it_stopped() {
    common::run("resume");
}

#[test]
fn a_resume_whose_config_is_broken_still_stops_the_killed_command() {
    common::run("resume-bad-config");
}

#[test]
fn a_session_resume_whose_config_is_broken_still_stops_the_killed_command() {
    common::run("session-resume-bad-config");
}

#[test]
fn a_resume_whose_task_is_empty_still_stops_the_killed_command() {
    common::run("resume-empty-task");
}

#[test]
fn a_resume_whose_log_is_corrupt_still_stops_the_killed_command() {
    common::run("resume-corrupt-log");
}

#[test]
fn a_resume_serves_the_model_its_log_recorded_not_a_stale_index() {
    common::run("resume-stale-index");
}

#[test]
fn a_stored_session_shows_up_in_the_listing() {
    common::run("session-ls");
}

#[test]
fn a_plugin_command_runs_through_its_shim_and_reports_both_ends() {
    common::run("plugin-command");
}

/// One command can be tried before anything is configured, and a name nothing
/// hosts exits with the status a shell gives a missing command.
#[test]
fn a_single_command_needs_no_model_and_a_missing_one_is_not_found() {
    common::run("plugin-command-standalone");
}

#[test]
fn a_build_lists_its_plugins_and_what_they_contribute() {
    common::run("plugin-listing");
}

#[test]
fn a_plugin_command_starts_a_child_session_and_reads_its_answer() {
    common::run("child-session");
}

#[test]
fn a_child_resumed_on_its_own_keeps_the_filter_it_was_spawned_under() {
    common::run("child-resume");
}
