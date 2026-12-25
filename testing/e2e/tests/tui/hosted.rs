//! The flows of this suite that come to the same when a session runs in a process of its
//! own, and the terminal only shows it.

use std::cell::Cell;

use servo_agent_core::host::HostFiles;

use super::*;

thread_local! {
    /// Whether a surface that starts now has its sessions run in hosts.
    static HOSTED: Cell<bool> = const { Cell::new(false) };
    /// Whether one of them did.
    static HAD_A_HOST: Cell<bool> = const { Cell::new(false) };
}

/// Walk `flow` with the test build, whose sessions run in hosts.
fn hosted(flow: fn()) {
    HOSTED.set(true);
    flow();
    assert!(HAD_A_HOST.get(), "no session was in a host");
}

/// The hosts in the Servo home of a surface. Dropping this ends those that are left.
pub(super) struct Hosts(PathBuf);

/// The program to start where a flow starts `binary`. Only the test build has hosts.
pub(super) fn binary(binary: &str) -> &str {
    if HOSTED.get() {
        "servo-fixture"
    } else {
        binary
    }
}

impl Hosts {
    /// Those of the surface that `command` starts, if it is to have any.
    pub(super) fn of(command: &mut CommandBuilder) -> Option<Self> {
        if !HOSTED.get() {
            return None;
        }
        command.env("FIXTURE_HOSTS", "1");
        let path = command.get_env("PATH").unwrap_or_default().to_owned();
        let entries = std::iter::once(harness::notifiers()).chain(std::env::split_paths(&path));
        command.env("PATH", std::env::join_paths(entries).expect("a path"));
        let home = match command.get_env("SERVO_HOME") {
            Some(home) => PathBuf::from(home),
            None => Path::new(command.get_env("HOME").expect("a home")).join(".servo"),
        };
        harness::used_before(&home, &harness::binary("servo-fixture"));
        Some(Self(home))
    }
}

impl Drop for Hosts {
    fn drop(&mut self) {
        HAD_A_HOST.set(HAD_A_HOST.get() || self.0.join("run/hosts").exists());
        for host in HostFiles::new(&self.0).list().unwrap_or_default().hosts {
            let pid = host.pid.to_string();
            let _ = std::process::Command::new("kill")
                .args(["-KILL", &pid])
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

macro_rules! hosted {
    ($($name:ident: $flow:path,)*) => {
        $(
            #[test]
            fn $name() {
                hosted($flow);
            }
        )*
    };
}

hosted! {
    an_agent_is_watched_told_something_and_stopped:
        the_owner_watches_messages_and_stops_an_agent_the_model_started,
    what_agents_ask_is_answered: permissions::what_two_agents_ask_waits_for_the_owner_and_one_answer_settles_both,
    a_question_is_answered_with_no_once_and_for_the_session:
        permissions::an_answer_for_the_session_outlives_the_process_until_it_is_forgotten,
    a_question_is_answered_for_good: permissions::always_writes_an_entry_and_keeps_the_files_comments,
    the_mode_is_changed_with_a_key: permissions::a_key_and_a_flag_choose_the_mode_and_the_status_row_shows_it,
    a_command_shows_a_page_whose_rows_open: inspect_lists_the_messages_and_opens_the_records_behind_one,
    a_command_asks_before_it_goes_on: undo_restores_the_files_a_turn_changed_and_names_what_it_restored,
    a_command_answers_in_a_box: a_side_question_is_answered_in_a_box_and_leaves_no_trace,
    a_command_is_cancelled: ctrl_c_cancels_a_compaction_and_does_not_leave_the_surface,
    a_skill_starts_a_turn: a_skill_typed_by_name_is_sent_to_the_model_as_the_turn,
    lines_behind_a_command_go_out: held_lines_behind_session_commands_that_did_their_work_are_sent,
    a_line_behind_a_command_that_refused_comes_back:
        a_held_line_behind_a_session_command_that_refused_comes_back,
    a_reload_brings_other_commands: reload_and_plugin_work_from_the_surface,
    a_wait_for_the_keychain_is_said: a_turn_blocked_on_the_keychain_says_it_is_waiting,
    lines_that_wait_for_the_keychain_come_back:
        lines_sent_while_the_keychain_is_locked_are_not_lost_when_the_turn_is_stopped,
    a_line_steers_the_turn: a_line_typed_over_a_running_turn_steers_it_by_default,
    a_line_waits_behind_the_turn: a_line_typed_over_a_running_turn_queues_when_the_config_says_to,
    a_line_waits_with_the_other_key: alt_enter_queues_a_line_when_enter_steers,
    messages_that_wait_are_changed: messages_that_wait_can_be_changed_before_the_model_reads_them,
    a_message_that_was_not_sent_is_sent_later:
        a_message_that_waited_at_the_quit_can_be_sent_after_a_resume,
    a_removed_worktree_is_left_for_another_session: the_worktree_servo_was_started_in_can_be_removed,
    the_first_prompt_makes_a_worktree: worktrees_are_made_on_the_first_prompt_and_managed_from_the_surface,
    a_worktree_that_is_not_trusted_says_why: an_automatic_worktree_that_is_not_trusted_says_why,
    a_command_before_the_first_prompt_makes_the_worktree:
        a_command_before_the_first_prompt_runs_in_the_worktree_the_prompt_goes_to,
    a_file_named_in_the_first_prompt_is_the_one_on_screen:
        the_files_of_the_prompt_that_moves_a_session_are_the_ones_the_person_sees,
    a_mode_goes_along_to_the_worktree:
        permissions::a_mode_chosen_before_the_first_prompt_holds_in_the_worktree,
}
