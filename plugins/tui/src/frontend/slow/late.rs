//! What a call that was stuck comes to: said once when it is refused, and in the way of
//! nothing that was asked for meanwhile.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyModifiers};
use servo_agent_sdk::PermissionMode;

use super::command::says;
use super::desk::Desk;
use super::host::Call;

const WHY: &str = "the log is full";

/// Refuse a `call` that was stuck, and see that the reason is said once and that the
/// surface is still one to type at.
async fn is_refused(call: Call) {
    let desk = Desk::stuck_on(call).await;
    desk.settles().await;
    desk.gates.refuse(call, WHY);
    desk.says_once(WHY).await;
    desk.stays_up(&format!("a refused {call:?}")).await;
}

#[tokio::test(start_paused = true)]
async fn a_prompt_that_is_refused_late_says_why_once() {
    is_refused(Call::Send).await;
}

#[tokio::test(start_paused = true)]
async fn a_steer_that_is_refused_late_says_why_once() {
    is_refused(Call::Steer).await;
}

/// What was said of the files a line names goes with the line: the next one read says it
/// again.
#[tokio::test(start_paused = true)]
async fn a_skill_the_turn_would_not_take_says_why_once_and_leaves_nothing_behind() {
    let desk = Desk::in_a_turn().await;
    desk.gates.hold(Call::Steer);
    let line = "follow /okf here with @missing.txt";
    desk.sends(line);
    desk.settles().await;
    let handed = desk.shared.app().handed.clone();
    let handed: Vec<&str> = handed.iter().map(|held| &*held.draft.text).collect();
    assert_eq!(handed, [line], "it waits in the dock");
    desk.gates.refuse(Call::Steer, WHY);
    desk.says_once(WHY).await;

    let mut app = desk.shared.app();
    assert!(app.handed.is_empty());
    assert!(app.take_mention_notes(line).is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_interrupt_that_is_refused_late_says_why_once() {
    is_refused(Call::Interrupt).await;
}

#[tokio::test(start_paused = true)]
async fn a_shell_command_that_is_refused_late_says_why_once() {
    is_refused(Call::Shell).await;
}

#[tokio::test(start_paused = true)]
async fn an_approval_that_is_refused_late_says_why_once() {
    is_refused(Call::Approval).await;
}

#[tokio::test(start_paused = true)]
async fn an_answer_that_is_refused_late_says_why_once() {
    is_refused(Call::Question).await;
}

#[tokio::test(start_paused = true)]
async fn a_permission_that_is_refused_late_says_why_once() {
    is_refused(Call::Permission).await;
}

#[tokio::test(start_paused = true)]
async fn a_permission_mode_that_is_refused_late_says_why_once() {
    is_refused(Call::PermissionMode).await;
}

#[tokio::test(start_paused = true)]
async fn stopping_jobs_when_it_is_refused_late_says_why_once() {
    is_refused(Call::StopJobs).await;
}

#[tokio::test(start_paused = true)]
async fn a_command_that_is_refused_late_says_why_once() {
    is_refused(Call::Command).await;
}

#[tokio::test(start_paused = true)]
async fn placing_a_session_when_it_is_refused_late_says_why_once() {
    is_refused(Call::Place).await;
}

#[tokio::test(start_paused = true)]
async fn opening_another_session_when_it_is_refused_late_says_why_once() {
    is_refused(Call::Open).await;
}

#[tokio::test(start_paused = true)]
async fn closing_the_previous_session_when_it_is_refused_late_says_why_once() {
    is_refused(Call::Close).await;
}

/// The line still runs, for this session only.
#[tokio::test(start_paused = true)]
async fn an_answer_that_could_not_be_kept_for_good_says_why_once() {
    let desk = Desk::stuck_on(Call::ConfigWrite).await;
    desk.settles().await;
    desk.gates.refuse(Call::ConfigWrite, WHY);
    desk.says_once(WHY).await;
    let did = desk.host.did();
    assert!(
        did.len() == 2 && did[1].starts_with("perm_1 Session("),
        "{did:?}"
    );
}

/// One that is steered while another is out waits for nothing the person can see, and
/// neither is lost or goes twice.
#[tokio::test(start_paused = true)]
async fn a_second_steer_goes_as_well() {
    let desk = Desk::stuck_on(Call::Steer).await;
    desk.sends("then the docs");
    desk.settles().await;

    desk.gates.let_go(Call::Steer);
    desk.until("both", |desk| desk.host.did().len() >= 3).await;
    desk.settles().await;
    let mut did = desk.host.did();
    did.sort();
    assert_eq!(
        did,
        ["send fix it", "steer then the docs", "steer use tabs"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_prompt_sent_while_a_command_works_goes_once_it_is_done() {
    let desk = Desk::stuck_on(Call::Command).await;
    desk.sends("fix it");
    desk.settles().await;
    assert!(desk.host.did().is_empty(), "{:?}", desk.host.did());

    desk.gates.let_go(Call::Command);
    desk.until("the prompt", |desk| !desk.host.did().is_empty())
        .await;
    desk.settles().await;
    assert_eq!(desk.host.did(), ["send fix it"]);
}

/// A session that is still being put away would lose the end of its log to a process that
/// is gone.
#[tokio::test(start_paused = true)]
async fn leaving_waits_for_the_previous_session_to_close() {
    let desk = Desk::stuck_on(Call::Close).await;
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('c'));
    desk.settles().await;
    assert!(!desk.has_ended());

    desk.gates.let_go(Call::Close);
    let host = Arc::clone(&desk.host);
    assert_eq!(desk.ends().await, 0);
    let mut did = host.did();
    did.sort();
    assert_eq!(did, ["close session-0", "close session-1"]);
}

/// Placing goes on, because there may be a worktree half made, and nothing is sent after it.
#[tokio::test(start_paused = true)]
async fn escape_takes_back_a_prompt_while_its_session_is_placed() {
    let desk = Desk::stuck_on(Call::Place).await;
    desk.shows("fix it").await;
    // The host of this test has a status that takes the row.
    desk.until("what it waits for", |desk| {
        desk.shared.app().activity.as_deref() == Some("Preparing the session")
    })
    .await;
    desk.shows("Esc Cancel").await;
    desk.sends("then this");
    desk.press(KeyCode::Esc);
    desk.shows("because you asked to stop").await;
    assert_eq!(desk.shared.app().input.text(), "fix it\nthen this");

    desk.gates.let_go(Call::Place);
    desk.settles().await;
    assert!(desk.host.did().is_empty(), "{:?}", desk.host.did());
    assert_eq!(desk.shared.app().input.text(), "fix it\nthen this");

    desk.press(KeyCode::Enter);
    desk.until("the prompt", |desk| {
        desk.host.did() == ["send fix it\nthen this"]
    })
    .await;
    assert_eq!(desk.gates.made(Call::Place), 1, "it has its place");
}

/// What is sent while the session is placed joins the turn that starts then, as it joins one
/// that runs.
#[tokio::test(start_paused = true)]
async fn words_sent_while_a_session_is_placed_join_its_first_turn() {
    let desk = Desk::stuck_on(Call::Place).await;
    desk.sends("use tabs");
    desk.settles().await;
    assert!(desk.host.did().is_empty(), "{:?}", desk.host.did());

    desk.gates.let_go(Call::Place);
    desk.until("both", |desk| {
        desk.host.did() == ["send fix it", "steer use tabs"]
    })
    .await;
}

/// The files of a prompt and what was said of them go where the prompt goes.
#[tokio::test(start_paused = true)]
async fn a_prompt_that_is_moved_keeps_what_was_said_of_its_files() {
    let desk = Desk::open().await;
    *desk.host.moves.lock().expect("not poisoned") = true;
    let line = "fix @missing.txt";
    desk.sends(line);
    desk.until("the prompt", |desk| !desk.host.did().is_empty())
        .await;
    assert_eq!(desk.host.did()[0], format!("send {line}"));
    assert_eq!(desk.shared.app().take_mention_notes(line).len(), 1);
}

/// It is as good as sent, so the person is asked, and the session that it was moved to is
/// closed as well when they leave all the same.
#[tokio::test(start_paused = true)]
async fn leaving_while_a_session_is_placed_asks_and_closes_what_was_opened() {
    let desk = Desk::open().await;
    *desk.host.moves.lock().expect("not poisoned") = true;
    desk.gates.hold(Call::Place);
    desk.sends("fix it");
    desk.until_stuck(Call::Place).await;
    desk.sends("/quit");
    desk.settles().await;
    assert!(!desk.has_ended(), "it waits behind the prompt");
    desk.shared.app().quit = true;
    desk.settles().await;
    assert!(!desk.has_ended(), "there may be a worktree half made");

    desk.gates.let_go(Call::Place);
    desk.until("the end", Desk::has_ended).await;
    let mut did = desk.host.did();
    did.sort();
    assert_eq!(did, ["close session-0", "close session-1"]);
    let history = desk.shared.app().history.entries().to_vec();
    assert_eq!(history, ["fix it"], "it is there to recall");
}

/// The person is asked about a prompt that has yet to go as about a turn that runs.
#[tokio::test(start_paused = true)]
async fn asking_to_leave_while_a_session_is_placed_counts_the_prompt() {
    let desk = Desk::stuck_on(Call::Place).await;
    desk.shared.app().leave = true;
    desk.shows("Still running: 1 turn").await;
    assert!(!desk.has_ended());
}

/// A line sent while the next session is read is for that one.
#[tokio::test(start_paused = true)]
async fn a_line_sent_while_a_session_is_read_goes_to_that_session() {
    let desk = Desk::stuck_on(Call::Subscribe).await;
    // The host of this test has a status that takes the row.
    desk.until("what it waits for", |desk| {
        desk.shared.app().activity.as_deref() == Some("Opening the session")
    })
    .await;
    desk.sends("fix it");
    desk.settles().await;
    assert!(desk.host.did().is_empty(), "{:?}", desk.host.did());

    desk.gates.let_go(Call::Subscribe);
    desk.until("the prompt", |desk| {
        desk.host.did().contains(&"send fix it".to_owned())
    })
    .await;
    assert!(*desk.host.session(1).tree.turn.borrow());
    assert!(!*desk.host.session(0).tree.turn.borrow());
}

/// The same beside a turn of the session that is left, which goes nowhere near the new one.
#[tokio::test(start_paused = true)]
async fn a_session_opened_beside_a_turn_takes_only_what_the_command_said() {
    let desk = Desk::in_a_turn().await;
    desk.gates.hold(Call::Subscribe);
    desk.sends("/new");
    desk.until_stuck(Call::Subscribe).await;
    desk.sends("start over");
    desk.settles().await;

    desk.gates.let_go(Call::Subscribe);
    desk.until("the prompt", |desk| {
        desk.host.did().contains(&"send start over".to_owned())
    })
    .await;
    assert!(*desk.host.session(1).tree.turn.borrow());
    desk.settles().await;
    assert!(!desk.screen().contains("fix it"), "{}", desk.screen());
}

/// The editor takes the terminal, and would keep the prompt from going.
#[tokio::test(start_paused = true)]
async fn the_editor_does_not_open_while_a_session_is_placed() {
    let desk = Desk::stuck_on(Call::Place).await;
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('e'));
    desk.shows("The session is being prepared").await;
}

/// A surface whose first prompt moved to another session, which is being read.
async fn moving(line: &str) -> Desk {
    let desk = Desk::open().await;
    *desk.host.moves.lock().expect("not poisoned") = true;
    desk.gates.hold(Call::Subscribe);
    desk.sends(line);
    desk.until_stuck(Call::Subscribe).await;
    desk
}

async fn switched(desk: &Desk) {
    desk.until("the switch", |desk| {
        desk.host.did().contains(&"close session-0".to_owned())
    })
    .await;
    desk.settles().await;
}

fn mode_of(desk: &Desk, session: usize) -> PermissionMode {
    *desk
        .host
        .session(session)
        .mode
        .lock()
        .expect("not poisoned")
}

/// The prompt must not run what the person asked to see first.
#[tokio::test(start_paused = true)]
async fn the_mode_chosen_while_a_prompt_moves_is_the_mode_it_runs_in() {
    let desk = moving("fix it").await;
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('p'));
    desk.settles().await;
    desk.gates.let_go(Call::Subscribe);
    switched(&desk).await;
    assert_eq!(mode_of(&desk, 1), PermissionMode::Manual);
    assert_eq!(desk.shared.app().mode, PermissionMode::Manual);
    let did = desk.host.did();
    let at = |what: &str| did.iter().rposition(|did| did == what);
    assert!(at("mode manual") < at("send fix it"), "{did:?}");
}

/// The manager has already given the new session the mode of the old one when it answers.
#[tokio::test(start_paused = true)]
async fn the_mode_chosen_while_a_prompt_is_placed_is_the_mode_it_runs_in() {
    let desk = Desk::open().await;
    *desk.host.moves.lock().expect("not poisoned") = true;
    desk.gates.hold(Call::Place);
    desk.sends("fix it");
    desk.until_stuck(Call::Place).await;
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('p'));
    desk.settles().await;
    desk.gates.let_go(Call::Place);
    switched(&desk).await;
    assert_eq!(mode_of(&desk, 1), PermissionMode::Manual);
}

/// A press that the old session has not taken yet counts as well.
#[tokio::test(start_paused = true)]
async fn the_mode_chosen_while_another_session_opens_goes_with_the_person() {
    let desk = Desk::stuck_on(Call::Subscribe).await;
    desk.gates.hold(Call::PermissionMode);
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('p'));
    desk.until_stuck(Call::PermissionMode).await;
    desk.gates.let_go(Call::Subscribe);
    desk.settles().await;
    desk.gates.let_go(Call::PermissionMode);
    switched(&desk).await;
    assert_eq!(mode_of(&desk, 1), PermissionMode::Manual);
    assert_eq!(desk.shared.app().mode, PermissionMode::Manual);
}

/// A mode chosen before has nothing to do with the session that `/new` opens.
#[tokio::test(start_paused = true)]
async fn a_mode_chosen_before_does_not_go_to_another_session() {
    let desk = Desk::open().await;
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('p'));
    desk.settles().await;
    desk.sends("/new");
    switched(&desk).await;
    assert_eq!(mode_of(&desk, 0), PermissionMode::Manual);
    assert_eq!(mode_of(&desk, 1), PermissionMode::All);
}

/// The same for one chosen while a command that opened nothing was at work.
#[tokio::test(start_paused = true)]
async fn a_mode_chosen_during_an_earlier_command_does_not_go_to_another_session() {
    let desk = Desk::stuck_on(Call::Command).await;
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('p'));
    desk.settles().await;
    desk.gates.let_go(Call::Command);
    desk.settles().await;
    desk.sends("/new");
    switched(&desk).await;
    assert_eq!(mode_of(&desk, 0), PermissionMode::Manual);
    assert_eq!(mode_of(&desk, 1), PermissionMode::All);
}

/// The command that opens it has only just begun.
#[tokio::test(start_paused = true)]
async fn the_mode_chosen_while_new_is_at_work_goes_with_the_person() {
    let desk = Desk::stuck_on(Call::Open).await;
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('p'));
    desk.settles().await;
    desk.gates.let_go(Call::Open);
    switched(&desk).await;
    assert_eq!(mode_of(&desk, 1), PermissionMode::Manual);
}

#[tokio::test(start_paused = true)]
async fn a_prompt_does_not_go_to_a_session_that_refuses_the_mode_that_was_chosen() {
    let desk = moving("fix it").await;
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('p'));
    desk.settles().await;
    desk.gates.refuse(Call::PermissionMode, "the log is full");
    desk.gates.let_go(Call::Subscribe);
    switched(&desk).await;
    desk.shows("could not be changed").await;
    assert_eq!(desk.shared.app().input.text(), "fix it");
    let did = desk.host.did();
    assert!(!did.contains(&"send fix it".to_owned()), "{did:?}");
}

#[tokio::test(start_paused = true)]
async fn what_was_for_a_session_that_cannot_be_read_is_there_to_recall() {
    let desk = moving("fix it").await;
    let elsewhere = Desk::stuck_on(Call::Subscribe).await;
    for (desk, ahead) in [(desk, "fix it"), (elsewhere, "/new")] {
        desk.sends("then this");
        desk.writes("a draft");
        desk.settles().await;
        desk.gates.refuse(Call::Subscribe, "the log is full");
        let shared = Arc::clone(&desk.shared);
        assert_eq!(desk.ends().await, 1);
        let recall = shared.app().history.entries().to_vec();
        assert_eq!(recall, [ahead, "then this", "a draft"]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_placement_refused_after_escape_is_said() {
    let desk = Desk::stuck_on(Call::Place).await;
    desk.press(KeyCode::Esc);
    desk.settles().await;
    desk.gates.refuse(Call::Place, "the log is full");
    desk.says_once("the log is full").await;
    assert_eq!(desk.shared.app().input.text(), "fix it");
}

#[tokio::test(start_paused = true)]
async fn lines_taken_back_while_a_session_is_read_say_so_in_it() {
    let desk = moving("fix it").await;
    desk.sends("then this");
    desk.settles().await;
    desk.press(KeyCode::Esc);
    desk.settles().await;
    desk.gates.let_go(Call::Subscribe);
    switched(&desk).await;
    desk.says_once("because you asked to stop").await;
    assert_eq!(desk.shared.app().input.text(), "fix it\nthen this");
    assert_eq!(desk.host.did(), ["close session-0"]);

    let desk = Desk::stuck_on(Call::Subscribe).await;
    desk.sends("fix it");
    desk.sends("!make");
    desk.settles().await;
    desk.press(KeyCode::Esc);
    desk.settles().await;
    desk.gates.let_go(Call::Subscribe);
    switched(&desk).await;
    desk.shows("1 command was not run").await;
    assert_eq!(desk.shared.app().input.text(), "fix it");
}

/// What the person read before stays where it was said.
#[tokio::test(start_paused = true)]
async fn a_move_takes_nothing_an_earlier_command_said() {
    let desk = Desk::open().await;
    *desk.host.moves.lock().expect("not poisoned") = true;
    desk.sends("/nope");
    desk.shows("there is no /nope").await;
    desk.sends("fix it");
    switched(&desk).await;
    assert!(!desk.screen().contains("there is no /nope"));
}

/// It is closed too, though nobody saw it.
#[tokio::test(start_paused = true)]
async fn leaving_while_a_session_is_read_closes_both_and_keeps_the_prompt() {
    let desk = moving("fix it").await;
    desk.shared.app().quit = true;
    desk.settles().await;
    desk.gates.let_go(Call::Subscribe);
    desk.until("the end", Desk::has_ended).await;
    let mut did = desk.host.did();
    did.sort();
    assert_eq!(did, ["close session-0", "close session-1"]);
    assert_eq!(desk.shared.app().history.entries(), ["fix it"]);
}

/// Asked about as the turn, or the command, that it is about to be.
#[tokio::test(start_paused = true)]
async fn asking_to_leave_while_a_session_is_read_counts_what_goes_to_it() {
    for (line, counted) in [
        ("fix it", "Still running: 1 turn"),
        ("!make", "Still running: 1 command"),
    ] {
        let desk = moving(line).await;
        desk.shared.app().leave = true;
        desk.shows(counted).await;
        assert!(!desk.has_ended());
    }
}

/// As they do while it is placed.
#[tokio::test(start_paused = true)]
async fn words_sent_while_a_session_is_read_join_its_first_turn() {
    let desk = moving("fix it").await;
    desk.sends("use tabs");
    desk.settles().await;
    desk.gates.let_go(Call::Subscribe);
    switched(&desk).await;
    let did = desk.host.did();
    let sent: Vec<_> = did.iter().filter(|did| !did.starts_with("close")).collect();
    assert_eq!(sent, ["send fix it", "steer use tabs"]);
}

/// Whoever else has the session open can have it load its plugins again.
#[tokio::test(start_paused = true)]
async fn the_commands_of_plugins_that_are_loaded_again_are_there_without_being_asked_for() {
    let desk = Desk::open().await;
    desk.sends("/later");
    desk.shows("there is no /later").await;
    let again = vec![says("later", "it is there now")];
    *desk.host.commands.lock().expect("not poisoned") = again;
    desk.settles().await;
    desk.sends("/later");
    desk.shows("it is there now").await;
    // Those that are gone go, and the surface's own stay.
    desk.sends("/work");
    desk.shows("there is no /work").await;
    desk.sends("/help");
    desk.shows("@ for file mentions").await;
}

/// A line that waits behind a command which loads the plugins again is read with the
/// commands that there are then.
#[tokio::test(start_paused = true)]
async fn a_line_behind_a_command_finds_the_commands_it_leaves_behind() {
    let desk = Desk::stuck_on(Call::Command).await;
    desk.sends("/later");
    desk.settles().await;
    let again = vec![says("later", "it is there now")];
    *desk.host.commands.lock().expect("not poisoned") = again;
    // With no time in between for the clock to look at them.
    desk.gates.let_go(Call::Command);
    desk.shows("it is there now").await;
}
