//! A session on a machine that cannot be reached any more.

use std::sync::Arc;

use crossterm::event::KeyCode;

use super::desk::Desk;
use super::host::Call;

const LOST: &str = "The session goes on there.";

/// A surface with a draft in it, whose machine was just lost.
async fn cut_off() -> Desk {
    let desk = Desk::open().await;
    desk.gates.hold(Call::Reach);
    desk.gates.hold(Call::Place);
    desk.session().tree.in_its_own_process(1, false);
    desk.writes("a draft");
    desk.settles().await;
    *desk.host.cut_off.lock().expect("not poisoned") = true;
    desk.session().tree.falls_silent();
    desk.shows(LOST).await;
    desk
}

/// The old session has nobody to answer for it, also once its machine is there again.
#[tokio::test(start_paused = true)]
async fn it_is_shown_again_with_what_was_typed() {
    let desk = cut_off().await;
    desk.stays_up_during(Call::Reach).await;
    desk.gates.let_go(Call::Reach);
    desk.until("the session again", |desk| {
        desk.shared.app().cut_off.is_none()
    })
    .await;
    desk.settles().await;
    assert!(!desk.screen().contains(LOST), "{}", desk.screen());
    assert_eq!(desk.gates.made(Call::Place), 0, "nobody asks where it went");
    assert_eq!(desk.gates.made(Call::Reach), 1);
    assert_eq!(desk.host.did()[0], "reach false");
    let draft = desk.shared.app().input.text().to_owned();
    assert!(draft.starts_with("a draft"), "{draft}");
}

#[tokio::test(start_paused = true)]
async fn enter_hurries_it_and_sends_nothing() {
    let desk = cut_off().await;
    desk.gates.let_go(Call::Reach);
    desk.press(KeyCode::Enter);
    desk.until("the session again", |desk| {
        desk.shared.app().cut_off.is_none()
    })
    .await;
    desk.settles().await;
    let did = desk.host.did();
    assert_eq!(did[0], "reach false", "nothing was to be asked");
    assert!(!did.iter().any(|did| did.starts_with("send")), "{did:?}");
    assert_eq!(desk.shared.app().input.text(), "a draft");
}

#[tokio::test(start_paused = true)]
async fn it_can_be_left_meanwhile() {
    let desk = cut_off().await;
    desk.press(KeyCode::Esc);
    for _ in 0.."a draft".len() {
        desk.press(KeyCode::Backspace);
    }
    desk.sends("/detach");
    let host = Arc::clone(&desk.host);
    assert_eq!(desk.ends().await, 0);
    let did = host.did();
    assert!(!did.iter().any(|did| did.starts_with("close")), "{did:?}");
}
