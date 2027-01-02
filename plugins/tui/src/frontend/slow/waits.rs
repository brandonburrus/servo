//! The waits that are no [`Action`](crate::app::Action) of their own: the work behind a
//! command, the place of a session, a switch to another one, a turn settling, and leaving.

use crossterm::event::{KeyCode, KeyModifiers};
use servo_agent_plugin_sdk::{CommittedPayload, PermissionMode, TurnReason};

use super::command::{DETAIL, DONE, OFFERED, ROW};
use super::desk::{Desk, TYPED};
use super::host::{Call, NAMED};

#[tokio::test(start_paused = true)]
async fn a_slow_start_does_not_hold_the_surface() {
    let desk = Desk::opening();
    desk.stays_up_during(Call::Open).await;

    let desk = desk.opened().await;
    desk.settles().await;
    assert_eq!(desk.gates.made(Call::Open), 1);
    desk.keeps_what_was_typed();
}

#[tokio::test(start_paused = true)]
async fn finishing_an_argument_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Completions).await;
    desk.stays_up_during(Call::Completions).await;

    desk.gates.let_go(Call::Completions);
    desk.shows(OFFERED).await;
    assert_eq!(
        desk.shared.app().input.text(),
        format!("/work it is {TYPED}"),
        "an offer is not taken by itself"
    );
}

/// The answer is shown as it comes, with no key pressed.
#[tokio::test(start_paused = true)]
async fn finishing_the_name_of_a_file_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Files).await;
    desk.gates.let_go(Call::Files);
    desk.shows(NAMED).await;

    desk.gates.hold(Call::Files);
    desk.writes("still and @");
    desk.stays_up_during(Call::Files).await;
}

#[tokio::test(start_paused = true)]
async fn an_answer_kept_for_good_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::ConfigWrite).await;
    desk.stays_up_during(Call::ConfigWrite).await;

    desk.gates.let_go(Call::ConfigWrite);
    desk.until("the answer", |desk| desk.host.did().len() >= 2)
        .await;
    desk.settles().await;
    let did = desk.host.did();
    assert!(
        did.len() == 2 && did[1].starts_with("perm_1 Always("),
        "{did:?}"
    );
    desk.keeps_what_was_typed();
}

#[tokio::test(start_paused = true)]
async fn a_command_that_can_be_cancelled_does_not_hold_the_surface() {
    let desk = Desk::open().await;
    desk.gates.hold(Call::Command);
    desk.sends("/compute");
    desk.stays_up_during(Call::Command).await;

    desk.gates.let_go(Call::Command);
    desk.lands_once(DONE).await;
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_command_leaves_what_was_typed_meanwhile() {
    let desk = Desk::open().await;
    desk.gates.hold(Call::Command);
    desk.sends("/compute");
    desk.stays_up_during(Call::Command).await;

    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('c'));
    desk.lands_once("/compute was cancelled").await;
}

/// A command that waits for a program or a file the plain way takes its whole thread.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_command_that_blocks_its_thread_does_not_hold_the_surface() {
    let desk = Desk::on_threads().await;
    desk.gates.hold(Call::Command);
    desk.sends("/block");
    desk.stays_up_during(Call::Command).await;

    desk.gates.let_go(Call::Command);
    desk.lands_once(DONE).await;
}

/// The text behind a row can be on its way from another process.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reading_a_row_of_a_page_does_not_hold_the_surface() {
    let desk = Desk::on_threads().await;
    desk.gates.hold(Call::Detail);
    desk.sends("/rows");
    desk.shows(ROW).await;
    desk.until("a page that takes keys", |desk| {
        desk.shared.app().modal_takes_keys()
    })
    .await;
    desk.press(KeyCode::Enter);
    desk.until_stuck(Call::Detail).await;
    desk.shows("Esc back").await;
    desk.press(KeyCode::Esc);
    desk.shows("Esc close").await;

    desk.press(KeyCode::Enter);
    desk.shows("Esc back").await;
    desk.gates.let_go(Call::Detail);
    desk.shows(DETAIL).await;
    // It closes with a read still out.
    desk.press(KeyCode::Esc);
    desk.shows("Esc close").await;
    desk.gates.hold(Call::Detail);
    desk.press(KeyCode::Enter);
    desk.until_stuck(Call::Detail).await;
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('c'));
    desk.stays_up("a page that was closed").await;
}

/// So can what is behind a row beside the list, and the rows that a search finds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn looking_through_a_page_does_not_hold_the_surface() {
    let desk = Desk::on_threads().await;
    desk.gates.hold(Call::Detail);
    desk.sends("/look");
    desk.shows(ROW).await;
    desk.until_stuck(Call::Detail).await;
    desk.until("a page that takes keys", |desk| {
        desk.shared.app().modal_takes_keys()
    })
    .await;
    desk.press(KeyCode::Enter);
    desk.shows("Esc Back").await;
    desk.gates.let_go(Call::Detail);
    desk.shows(DETAIL).await;
    desk.press(KeyCode::Esc);
    desk.shows("Esc Close").await;

    // It closes with a search still out.
    desk.gates.hold(Call::Detail);
    desk.press(KeyCode::Char('/'));
    desk.press(KeyCode::Char('x'));
    desk.until_stuck(Call::Detail).await;
    desk.chord(KeyModifiers::CONTROL, KeyCode::Char('c'));
    desk.stays_up("a page that was closed").await;
}

#[tokio::test(start_paused = true)]
async fn a_skill_steered_into_a_turn_does_not_hold_the_surface() {
    let desk = Desk::in_a_turn().await;
    desk.gates.hold(Call::Steer);
    desk.sends("follow /okf here");
    desk.stays_up_during(Call::Steer).await;

    desk.gates.let_go(Call::Steer);
    desk.does_once(&["send fix it", "steer follow /okf here"])
        .await;
}

/// The prompt goes to the session it was moved to, and the one it was typed in is put
/// away.
#[tokio::test(start_paused = true)]
async fn moving_a_session_to_its_place_does_not_hold_the_surface() {
    let desk = Desk::open().await;
    *desk.host.moves.lock().expect("not poisoned") = true;
    desk.gates.hold(Call::Close);
    desk.sends("fix it");
    desk.stays_up_during(Call::Close).await;

    desk.gates.let_go(Call::Close);
    desk.lands_once("fix it").await;
    let mut did = desk.host.did();
    did.sort();
    assert_eq!(did, ["close session-0", "send fix it"]);
    assert!(*desk.host.session(1).tree.turn.borrow());
}

/// Hold the surface to the rule while `call` of a switch is stuck, and see that the switch
/// is made after it.
async fn switches_past(call: Call, desk: Desk) {
    desk.stays_up_during(call).await;

    desk.gates.let_go(call);
    desk.does_once(&["close session-0"]).await;
    // Said to the new session, which is the one on screen.
    desk.press(KeyCode::Enter);
    desk.until("a prompt", |desk| desk.host.did().len() >= 2)
        .await;
    assert!(*desk.host.session(1).tree.turn.borrow());
}

#[tokio::test(start_paused = true)]
async fn opening_another_session_does_not_hold_the_surface() {
    switches_past(Call::Open, Desk::stuck_on(Call::Open).await).await;
}

#[tokio::test(start_paused = true)]
async fn closing_the_previous_session_does_not_hold_the_surface() {
    switches_past(Call::Close, Desk::stuck_on(Call::Close).await).await;
}

/// The switch is over once the new session is up, whatever the old one still does.
#[tokio::test(start_paused = true)]
async fn a_prompt_goes_to_the_new_session_while_the_previous_one_closes() {
    let desk = Desk::stuck_on(Call::Close).await;
    desk.sends("fix it");
    desk.until("the prompt sent", |desk| desk.host.did() == ["send fix it"])
        .await;

    desk.gates.let_go(Call::Close);
    desk.until("the close", |desk| desk.host.did().len() >= 2)
        .await;
    desk.settles().await;
    assert_eq!(desk.host.did(), ["send fix it", "close session-0"]);
}

/// The session is idle and its log never said that the turn ended, so the surface waits
/// for a while for the rest of it.
#[tokio::test(start_paused = true)]
async fn a_turn_whose_ending_is_missing_does_not_hold_the_surface() {
    let desk = Desk::in_a_turn().await;
    desk.session().tree.turn.send_replace(false);
    desk.stays_up("a turn whose ending does not come").await;

    desk.until("an idle prompt", |desk| !desk.shared.app().status.busy())
        .await;
    desk.does_once(&["send fix it"]).await;
}

/// The same for a turn the session cannot say anything of.
#[tokio::test(start_paused = true)]
async fn a_turn_nothing_is_known_of_does_not_hold_the_surface() {
    let desk = Desk::in_a_turn().await;
    desk.gates.refuse(Call::Outcome, "the session is gone");
    desk.session().tree.turn.send_replace(false);
    desk.stays_up("a turn nothing is known of").await;

    desk.until("an idle prompt", |desk| !desk.shared.app().status.busy())
        .await;
    desk.does_once(&["send fix it"]).await;
}

#[tokio::test(start_paused = true)]
async fn asking_for_the_mode_after_a_turn_does_not_hold_the_surface() {
    let desk = Desk::in_a_turn().await;
    desk.gates.hold(Call::Permissions);
    desk.session().tree.finish_turn(TurnReason::Completed);
    desk.stays_up_during(Call::Permissions).await;

    desk.gates.let_go(Call::Permissions);
    desk.until("an idle prompt", |desk| !desk.shared.app().status.busy())
        .await;
    desk.does_once(&["send fix it"]).await;
}

/// The mode was set where this surface did not see it.
#[tokio::test(start_paused = true)]
async fn asking_for_a_mode_that_changed_does_not_hold_the_surface() {
    let desk = Desk::open().await;
    desk.gates.hold(Call::Permissions);
    let mode = PermissionMode::Manual;
    *desk.session().mode.lock().expect("not poisoned") = mode;
    desk.commits(CommittedPayload::PermissionModeChanged { mode });
    desk.stays_up_during(Call::Permissions).await;

    desk.gates.let_go(Call::Permissions);
    desk.lands_once("Manual  \\ Enter").await;
}

/// No event says so before the next turn.
#[tokio::test(start_paused = true)]
async fn a_mode_that_another_terminal_set_is_shown() {
    let desk = Desk::open().await;
    desk.session().tree.in_its_own_process(2, false);
    *desk.session().mode.lock().expect("not poisoned") = PermissionMode::Manual;
    desk.shows("Manual  \\ Enter").await;

    *desk.session().mode.lock().expect("not poisoned") = PermissionMode::All;
    desk.until("the mode is gone", |desk| {
        desk.shared.app().mode == PermissionMode::All
    })
    .await;
}

/// What is shown is one behind until then, and not one ahead.
#[tokio::test(start_paused = true)]
async fn a_mode_that_is_being_set_is_shown_once_it_is() {
    let desk = Desk::stuck_on(Call::PermissionMode).await;
    desk.session().tree.in_its_own_process(2, false);
    *desk.session().mode.lock().expect("not poisoned") = PermissionMode::Manual;
    desk.stays_up_during(Call::PermissionMode).await;
    assert_eq!(desk.shared.app().mode, PermissionMode::All);
}

/// The prompt was held behind a command, and waits to hear how that one ended.
#[tokio::test(start_paused = true)]
async fn a_line_held_behind_a_silent_command_does_not_hold_the_surface() {
    let desk = Desk::opening();
    desk.sends("!make all");
    desk.sends("fix it");
    desk.until("the held lines", |desk| {
        desk.shared.app().waiting.texts().count() == 2
    })
    .await;
    let desk = desk.opened_without_a_word_of_commands().await;
    desk.until("the command", |desk| !desk.host.did().is_empty())
        .await;
    desk.stays_up("a command nothing is said of").await;

    desk.until("the prompt back", |desk| {
        desk.shared.app().input.text().contains("fix it")
    })
    .await;
    desk.settles().await;
    assert_eq!(desk.host.did(), ["run make all"]);
    assert_eq!(desk.shared.app().input.text().matches(TYPED).count(), 1);
}

/// A session that never says that it is idle has something going, which is asked about.
#[tokio::test(start_paused = true)]
async fn leaving_a_session_that_says_nothing_asks_once_and_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Outcome).await;
    desk.stays_up_during(Call::Outcome).await;

    desk.lands_once("Still running: 1 turn").await;
    assert!(!desk.has_ended());
}

#[tokio::test(start_paused = true)]
async fn placing_a_session_for_a_prompt_does_not_hold_the_surface() {
    let desk = Desk::stuck_on(Call::Place).await;
    desk.stays_up_during(Call::Place).await;

    desk.gates.let_go(Call::Place);
    desk.lands_once("fix it").await;
    assert_eq!(desk.host.did(), ["send fix it"]);
    assert_eq!(desk.gates.made(Call::Place), 1);
}

#[tokio::test(start_paused = true)]
async fn placing_a_session_for_a_shell_command_does_not_hold_the_surface() {
    let desk = Desk::open().await;
    desk.gates.hold(Call::Place);
    desk.sends("!make all");
    desk.stays_up_during(Call::Place).await;

    desk.gates.let_go(Call::Place);
    desk.lands_once("make all").await;
    assert_eq!(desk.host.did(), ["run make all"]);
}

#[tokio::test(start_paused = true)]
async fn placing_a_session_for_a_commands_turn_does_not_hold_the_surface() {
    let desk = Desk::open().await;
    desk.gates.hold(Call::Place);
    desk.sends("/okf");
    desk.stays_up_during(Call::Place).await;

    desk.gates.let_go(Call::Place);
    desk.does_once(&["send the okf skill"]).await;
}

#[tokio::test(start_paused = true)]
async fn placing_a_session_for_a_skill_does_not_hold_the_surface() {
    let desk = Desk::open().await;
    desk.gates.hold(Call::Place);
    desk.sends("follow /okf here");
    desk.stays_up_during(Call::Place).await;

    desk.gates.let_go(Call::Place);
    desk.does_once(&["send follow /okf here"]).await;
}

#[tokio::test(start_paused = true)]
async fn reading_another_session_does_not_hold_the_surface() {
    switches_past(Call::Watch, Desk::stuck_on(Call::Watch).await).await;
}

#[tokio::test(start_paused = true)]
async fn asking_another_session_for_its_mode_does_not_hold_the_surface() {
    switches_past(Call::Permissions, Desk::stuck_on(Call::Permissions).await).await;
}

/// The settings are read from files, which takes the thread it is done on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reading_the_settings_of_another_session_does_not_hold_the_surface() {
    let desk = Desk::on_threads().await;
    desk.gates.hold(Call::Presentation);
    desk.sends("/new");
    switches_past(Call::Presentation, desk).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_line_behind_a_command_told_to_stop_comes_back_though_it_finished() {
    let desk = Desk::on_threads().await;
    desk.gates.hold(Call::Command);
    desk.sends("/grind");
    desk.until_stuck(Call::Command).await;
    desk.sends("!make all");
    desk.until("the line behind it", |desk| {
        desk.shared.app().waiting.texts().count() == 1
    })
    .await;
    desk.press(KeyCode::Esc);
    desk.until("told to stop", |desk| !desk.shared.app().cancellable)
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    desk.gates.let_go(Call::Command);
    desk.until("the end", |desk| !desk.shared.app().running)
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
    assert_eq!(desk.host.did(), Vec::<String>::new(), "{}", desk.screen());
}

/// The host reads files for what other sessions have to tell, and those can be slow.
#[tokio::test(start_paused = true)]
async fn looking_at_other_sessions_does_not_hold_the_surface() {
    let desk = Desk::open().await;
    desk.gates.hold(Call::News);
    let line = "Billing export: needs you";
    desk.host
        .news
        .lock()
        .expect("not poisoned")
        .push(line.to_owned());
    desk.stays_up_during(Call::News).await;
    assert_eq!(desk.gates.made(Call::News), 1, "one question at a time");

    desk.gates.let_go(Call::News);
    desk.lands_once(line).await;
}
