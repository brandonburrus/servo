//! The waits that are no [`Action`](crate::app::Action) of their own.

use super::command::OFFERED;
use super::desk::{Desk, TYPED};
use super::host::Call;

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
