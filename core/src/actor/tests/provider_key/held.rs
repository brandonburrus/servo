//! What a session is sent while it is settled where the session goes on.

use super::*;
use crate::actor::Held;

async fn hold(open: &Opened) -> Held {
    let held = soon(open.closer.hold()).await;
    held.expect("it has not begun")
}

#[tokio::test]
async fn what_waits_is_read_by_the_session_that_takes_over_in_the_order_it_was_sent() {
    let (left, other) = (open(STORED), open(STORED));
    // Before it is held, and it waits for a key.
    let first = left.client_sends("one").await;
    left.keychain.asked(1).await;
    let held = hold(&left).await;
    let second = left.send("two").await;
    let session = Arc::clone(&left.session);
    let asking = tokio::spawn(async move { session.ask("three").await });
    settle().await;
    assert!(left.session.activity().busy, "it has something to do");
    left.unlock();
    settle().await;
    assert_eq!(left.log(), NOTHING, "nothing starts here");

    let there = hold(&other).await;
    let own = other.send("four").await;
    held.hand_on(&there).await;
    assert_eq!(other.log(), NOTHING, "nor there before it is let go");
    // It has read the key on its own by then, as it would for any message.
    other.unlock();
    drop(there);
    taken(first).await;
    taken(second).await;
    assert_eq!(taken(asking).await, "done");
    taken(own).await;
    other.idle().await;
    let mut read = other.log();
    read.retain(|line| line.starts_with("read"));
    assert_eq!(
        read,
        ["read: one", "read: two", "read: three", "read: four"]
    );
    assert_eq!(left.log(), NOTHING);
    assert!(!left.session.activity().busy, "nothing is left to do");
}

/// There is no turn to join where it was sent, nor where it goes.
#[tokio::test]
async fn words_for_a_turn_are_one_in_the_session_that_takes_over() {
    let (left, other) = (open(NAMED), open(NAMED));
    let held = hold(&left).await;
    let steered = left.steer("one").await;
    let there = hold(&other).await;
    held.hand_on(&there).await;
    drop(there);
    let delivery = taken(steered).await;
    assert!(matches!(delivery, Delivery::Queued(_)), "{delivery:?}");
    other.idle().await;
    assert_eq!(other.log(), ["read: one"]);
}

#[tokio::test]
async fn what_waits_goes_on_in_the_session_once_it_is_let_go() {
    let open = open(NAMED);
    let held = hold(&open).await;
    let sent = open.send("one").await;
    assert!(!sent.is_finished());
    drop(held);
    taken(sent).await;
    open.idle().await;
    assert_eq!(open.log(), ["read: one"]);
    // It has begun, so it stays.
    assert!(soon(open.closer.hold()).await.is_none());
}

/// The command came first, so what came after it does not keep it from running.
#[tokio::test]
async fn a_command_that_waited_runs_before_what_was_sent_after_it() {
    let open = open(NAMED);
    let held = hold(&open).await;
    let session = Arc::clone(&open.session);
    let command = tokio::spawn(async move { session.run_shell("true").await });
    settle().await;
    assert!(!command.is_finished());
    let sent = open.send("one").await;
    drop(held);
    taken(command).await;
    taken(sent).await;
    open.idle().await;
    assert_eq!(open.commands_ended(), 1);
    assert_eq!(open.log().last().map(String::as_str), Some("read: one"));
}

#[tokio::test]
async fn an_interrupt_gives_back_what_is_held() {
    let open = open(NAMED);
    let held = hold(&open).await;
    let sent = open.send("one").await;
    let session = Arc::clone(&open.session);
    let command = tokio::spawn(async move { session.run_shell("true").await });
    settle().await;
    open.session.interrupt().await.expect("it is interrupted");
    not_sent(sent).await;
    not_sent(command).await;
    drop(held);
    open.idle().await;
    assert_eq!(open.log(), NOTHING);
    assert!(!open.session.activity().busy);
}

#[tokio::test]
async fn a_session_at_work_is_not_held() {
    let open = open(NAMED);
    open.run_command().await;
    assert!(soon(open.closer.hold()).await.is_none());
    open.end_command().await;
    assert!(soon(open.closer.hold()).await.is_none(), "it did something");
}

#[tokio::test]
async fn what_waits_when_the_session_ends_is_not_sent() {
    let open = open(NAMED);
    let held = hold(&open).await;
    let sent = open.send("one").await;
    open.closer
        .close(EndReason::Completed)
        .await
        .expect("it ends");
    let why = soon(sent).await.expect("it ran").unwrap_err();
    assert!(why.to_string().contains("no longer running"), "{why}");
    drop(held);
    assert!(soon(open.closer.hold()).await.is_none());
}
