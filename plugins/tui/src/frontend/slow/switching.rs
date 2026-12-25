//! Switching away from a session that goes on without this surface.

use std::sync::atomic::Ordering;

use super::desk::Desk;
use super::host::Call;

/// A surface whose session has a process of its own, with `empty` of what it says of itself.
async fn hosted(empty: bool) -> Desk {
    let desk = Desk::open().await;
    desk.session().tree.in_its_own_process(1, empty);
    desk
}

async fn switches(desk: &Desk) {
    desk.sends("/new");
    desk.until("the switch", |desk| {
        desk.host.did().contains(&"leave session-0".to_owned())
    })
    .await;
    desk.settles().await;
    let did = desk.host.did();
    assert!(!did.contains(&"close session-0".to_owned()), "{did:?}");
}

#[tokio::test(start_paused = true)]
async fn a_switch_leaves_a_session_at_work_and_says_what_goes_on() {
    let desk = Desk::in_a_turn().await;
    let session = desk.session();
    session.tree.in_its_own_process(1, false);
    session.tree.jobs.store(2, Ordering::Relaxed);
    *session.title.lock().expect("not poisoned") = Some("Rate limiter".to_owned());
    switches(&desk).await;
    desk.says_once("Rate limiter goes on: 1 turn, 2 jobs. /resume session-0 goes back to it.")
        .await;
    assert!(
        !desk.screen().contains("previous session"),
        "{}",
        desk.screen()
    );
    assert!(*session.tree.turn.borrow(), "nothing stopped it");
}

/// There is nothing to count in one that waits for the model to read an agent's result, and
/// it can have no title yet.
#[tokio::test(start_paused = true)]
async fn a_switch_says_so_of_a_session_that_is_not_done() {
    let desk = hosted(false).await;
    switches(&desk).await;
    desk.says_once("The previous session is not done yet. /resume session-0 goes back to it.")
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_switch_names_a_session_that_has_nothing_to_do() {
    let desk = hosted(true).await;
    switches(&desk).await;
    desk.says_once("The previous session is session-0; /resume session-0 opens it again.")
        .await;
    assert!(!desk.screen().contains("goes on"), "{}", desk.screen());
}

/// It ends as it is left, and nothing of it is kept.
#[tokio::test(start_paused = true)]
async fn a_switch_does_not_name_a_session_that_was_never_used() {
    let desk = Desk::open().await;
    desk.session().tree.in_its_own_process_unused();
    switches(&desk).await;
    assert!(!desk.screen().contains("session-0"), "{}", desk.screen());
}

/// A process that hangs is named with what ends it.
#[tokio::test(start_paused = true)]
async fn a_session_that_does_not_answer_is_said_to_be_left_running() {
    let desk = hosted(false).await;
    desk.gates.hold(Call::Close);
    desk.sends("/new");
    desk.until_stuck(Call::Close).await;
    desk.gates
        .refuse(Call::Close, "session session-0 did not answer");
    desk.shows("session session-0 did not answer").await;
    desk.shows("servo session stop session-0").await;
}

/// It is the same session to the person, and goes on as the one on screen.
#[tokio::test(start_paused = true)]
async fn a_session_that_moves_is_not_said_to_be_left() {
    let desk = hosted(true).await;
    *desk.host.moves.lock().expect("not poisoned") = true;
    desk.sends("fix it");
    desk.until("the move", |desk| {
        desk.host.did().contains(&"leave session-0".to_owned())
    })
    .await;
    desk.says_once("working in a new worktree").await;
    assert!(!desk.screen().contains("session-0"), "{}", desk.screen());
}
