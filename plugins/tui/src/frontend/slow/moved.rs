//! A session that another surface had moved: it says no more, and has not ended.

use std::sync::Arc;

use crossterm::event::KeyCode;

use super::desk::Desk;
use super::host::Call;

const NOTE: &str = "working in a new worktree";

/// A surface with a draft in it, whose session has just been moved by somebody else and
/// which has asked where to.
async fn left_behind() -> Desk {
    let desk = Desk::open().await;
    *desk.host.moves.lock().expect("not poisoned") = true;
    desk.gates.hold(Call::Place);
    desk.writes("a draft");
    desk.settles().await;
    desk.session().tree.falls_silent();
    desk
}

#[tokio::test(start_paused = true)]
async fn a_terminal_goes_along_with_its_session() {
    let desk = left_behind().await;
    desk.stays_up_during(Call::Place).await;
    desk.gates.let_go(Call::Place);
    desk.shows(NOTE).await;
    desk.until("the first session is put away", |desk| {
        desk.host.did() == ["close session-0"]
    })
    .await;
    let draft = desk.shared.app().input.text().to_owned();
    assert!(draft.starts_with("a draft"), "{draft}");

    desk.press(KeyCode::Enter);
    let sent = format!("send {draft}");
    desk.until("the draft is sent", |desk| {
        desk.host.did() == ["close session-0", &sent]
    })
    .await;
    assert!(*desk.host.session(1).tree.turn.borrow(), "it has the turn");
    assert_eq!(desk.gates.made(Call::Place), 1, "it has its place");
}

/// A line that is sent before it is known where the session went goes there.
#[tokio::test(start_paused = true)]
async fn a_line_sent_on_the_way_goes_to_the_session_that_is_left() {
    let desk = left_behind().await;
    desk.until_stuck(Call::Place).await;
    desk.press(KeyCode::Enter);
    desk.settles().await;
    assert!(desk.host.did().is_empty(), "{:?}", desk.host.did());
    desk.gates.let_go(Call::Place);
    desk.until("the line", |desk| {
        desk.host.did().contains(&"send a draft".to_owned())
    })
    .await;
    desk.settles().await;
    assert!(*desk.host.session(1).tree.turn.borrow(), "it has the turn");
    assert_eq!(desk.host.did().len(), 2, "{:?}", desk.host.did());
}

/// It said no more for some other reason, so there is nothing to go on with.
#[tokio::test(start_paused = true)]
async fn a_session_that_went_nowhere_is_left() {
    let desk = left_behind().await;
    *desk.host.moves.lock().expect("not poisoned") = false;
    desk.until_stuck(Call::Place).await;
    desk.gates.let_go(Call::Place);
    let host = Arc::clone(&desk.host);
    assert_eq!(desk.ends().await, 0);
    assert_eq!(host.gates.made(Call::Place), 1, "it is asked once");
    assert_eq!(host.did(), ["leave session-0"], "nobody asked to end it");
}

/// The person is told why, and finds what they typed.
#[tokio::test(start_paused = true)]
async fn a_session_that_cannot_be_followed_is_left_with_what_was_typed() {
    let desk = left_behind().await;
    desk.until_stuck(Call::Place).await;
    desk.gates
        .refuse(Call::Place, "the session is over already");
    let shared = Arc::clone(&desk.shared);
    assert_eq!(desk.ends().await, 1);
    assert_eq!(shared.app().history.entries(), ["a draft"]);
}

/// One that somebody ended has gone nowhere either, and what was typed was not for it alone.
#[tokio::test(start_paused = true)]
async fn a_session_that_ended_is_left_as_one_that_did() {
    let desk = Desk::open().await;
    desk.writes("a draft");
    desk.settles().await;
    desk.session().ends();
    let (gates, shared) = (Arc::clone(&desk.gates), Arc::clone(&desk.shared));
    assert_eq!(desk.ends().await, 0);
    assert_eq!(gates.made(Call::Place), 1);
    assert_eq!(shared.app().history.entries(), ["a draft"]);
}

/// Its process died while nothing went on. A line that was typed is not gone with it.
#[tokio::test(start_paused = true)]
async fn a_session_that_is_lost_says_so_and_leaves_what_was_typed() {
    let desk = Desk::open().await;
    desk.gates.hold(Call::Place);
    desk.writes("a draft");
    desk.settles().await;
    desk.session().ends();
    desk.until_stuck(Call::Place).await;
    desk.gates
        .refuse(Call::Place, "the connection to the session was lost");
    let shared = Arc::clone(&desk.shared);
    assert_eq!(desk.ends().await, 1);
    assert_eq!(shared.app().history.entries(), ["a draft"]);
}

/// The host was lost while the worktree was being made, and the prompt was never sent.
#[tokio::test(start_paused = true)]
async fn a_first_prompt_whose_session_is_lost_is_there_to_recall() {
    let desk = Desk::stuck_on(Call::Place).await;
    desk.session().ends();
    desk.settles().await;
    desk.gates
        .refuse(Call::Place, "the connection to the session was lost");
    let shared = Arc::clone(&desk.shared);
    assert_eq!(desk.ends().await, 1);
    assert_eq!(shared.app().history.entries(), ["fix it"]);
}
