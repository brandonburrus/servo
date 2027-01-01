//! Older pages of a long session, which come while the person goes on.

use crossterm::event::{KeyCode, KeyModifiers};
use servo_agent_plugin_sdk::{CommittedPayload, NoticeKind, TurnReason};

use super::desk::Desk;
use super::host::Call;
use crate::app::log::Log;

const TURNS: usize = 1_000;

fn long() -> Log {
    let mut log = Log::default();
    for turn in 0..TURNS {
        let words = format!("question {turn}");
        log.turn(&words)
            .reply(None, &format!("Answer {turn}."), &[])
            .turn_ends(&words, TurnReason::Completed);
    }
    log
}

/// A surface on a session of [`TURNS`] turns.
async fn long_session() -> Desk {
    let desk = Desk::opening();
    *desk.host.log.lock().expect("not poisoned") = long().events;
    let desk = desk.opened().await;
    desk.shows(&format!("Answer {}.", TURNS - 1)).await;
    desk
}

fn loaded_from(desk: &Desk) -> Option<u64> {
    desk.shared.app().older
}

fn note(message: &str) -> CommittedPayload {
    CommittedPayload::Notice {
        kind: NoticeKind::Feedback,
        message: message.to_owned(),
        models: Vec::new(),
    }
}

/// The part of the screen that a page must leave where it is: the transcript, but for the
/// row that says that there is more.
fn transcript(desk: &Desk) -> Vec<String> {
    let screen = desk.screen();
    let rows = screen.lines().filter(|row| !row.contains('⋯'));
    let said = rows.filter(|row| row.contains("question") || row.contains("Answer"));
    said.map(str::to_owned).collect()
}

#[tokio::test(start_paused = true)]
async fn scrolling_up_reaches_the_first_message() {
    let desk = long_session().await;
    let opened_from = loaded_from(&desk).expect("the rest is not loaded");
    let mut presses = 0;
    while loaded_from(&desk).is_some() {
        for _ in 0..10 {
            desk.press(KeyCode::PageUp);
        }
        desk.settles().await;
        presses += 10;
        assert!(presses < 2_000, "it is never loaded: {}", desk.screen());
    }
    assert!(presses > 10, "it is not loaded all at once");
    assert!(opened_from > 2_000);
    for _ in 0..100 {
        desk.press(KeyCode::PageUp);
    }
    desk.shows("question 0").await;
}

#[tokio::test(start_paused = true)]
async fn the_key_for_the_first_message_goes_there_however_far_it_is() {
    let desk = long_session().await;
    desk.gates.hold(Call::History);
    desk.chord(KeyModifiers::CONTROL, KeyCode::Home);
    desk.shows("Loading older messages").await;
    desk.stays_up_during(Call::History).await;
    desk.gates.let_go(Call::History);
    desk.shows("question 0").await;
    assert_eq!(loaded_from(&desk), None);
}

/// One page is asked for at a time, and what the session says meanwhile is not lost.
#[tokio::test(start_paused = true)]
async fn a_page_that_takes_long_holds_nothing_up() {
    let desk = long_session().await;
    let before = loaded_from(&desk);
    desk.gates.hold(Call::History);
    while desk.gates.made(Call::History) == 0 {
        desk.press(KeyCode::PageUp);
        desk.settles().await;
    }
    for _ in 0..200 {
        desk.press(KeyCode::PageUp);
    }
    desk.shows("Loading older messages").await;
    desk.stays_up_during(Call::History).await;
    desk.commits(note("The session goes on."));
    desk.settles().await;
    assert_eq!(desk.gates.made(Call::History), 1, "one is on its way");
    assert_eq!(loaded_from(&desk), before);
    let seen = transcript(&desk);
    assert!(!seen.is_empty());

    desk.gates.let_go(Call::History);
    desk.until("the page", |desk| loaded_from(desk) < before)
        .await;
    desk.settles().await;
    assert_eq!(transcript(&desk), seen, "what is on screen moved");
    desk.chord(KeyModifiers::CONTROL, KeyCode::End);
    desk.shows("The session goes on.").await;
}

/// The host of the session is gone for a while.
#[tokio::test(start_paused = true)]
async fn a_page_that_cannot_be_had_is_asked_for_again_as_the_person_scrolls_up() {
    let desk = long_session().await;
    let before = loaded_from(&desk);
    desk.gates.refuse(Call::History, "the host is gone");
    for _ in 0..200 {
        desk.press(KeyCode::PageUp);
    }
    desk.shows("could not be loaded").await;
    desk.settles().await;
    desk.stays_up("a page that did not come").await;
    assert_eq!(loaded_from(&desk), before);

    // Held afresh, which forgets the refusal, and counts what is asked from here on.
    desk.gates.hold(Call::History);
    desk.settles().await;
    assert_eq!(
        desk.gates.made(Call::History),
        0,
        "it is not asked for by itself"
    );
    desk.press(KeyCode::PageUp);
    desk.until_stuck(Call::History).await;
    desk.gates.let_go(Call::History);
    desk.until("the page", |desk| loaded_from(desk) < before)
        .await;
}

#[tokio::test(start_paused = true)]
async fn a_page_of_a_session_that_was_left_is_nothing_to_the_next_one() {
    let desk = long_session().await;
    desk.gates.hold(Call::History);
    desk.chord(KeyModifiers::CONTROL, KeyCode::Home);
    desk.until_stuck(Call::History).await;
    desk.sends("/new");
    desk.until("the next session", |desk| loaded_from(desk).is_none())
        .await;
    desk.gates.let_go(Call::History);
    desk.settles().await;
    assert!(transcript(&desk).is_empty(), "{}", desk.screen());
    desk.stays_up("a page nobody waits for").await;
}
