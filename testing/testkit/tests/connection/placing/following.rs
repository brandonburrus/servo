//! What a surface that holds a session makes of it when another one takes its place.

use servo_agent_core::connection::Waited;
use servo_agent_plugin_sdk::protocol::connection::Moved;
use servo_agent_plugin_sdk::{
    Completions, EventStream, Input, SessionDriver as _, SessionOps as _, SessionRef as _,
};

use super::super::remote::joined;
use super::super::scripted::{Scripted, tell};
use super::*;

/// Read `events` to their end.
async fn over(mut events: EventStream) {
    soon("the events end", async {
        while events.next().await.is_some() {}
    })
    .await;
}

fn named(text: &str) -> Input {
    let name = text.find('@').expect("a name")..text.len();
    Input::new(text).with_expand(one(name))
}

#[tokio::test]
async fn a_surface_is_told_where_its_session_went() {
    let two = Two::new();
    let (asks, _left) = joined(&two.old).await;
    let (other, left) = joined(&two.old).await;
    let events = other.subscribe(None).await.expect("its events");
    assert!(!other.is_moved());
    two.mover.go();
    let settled = asks.place().await.expect("it is settled");
    assert_eq!(without_folder(settled, &two.new), moved());
    assert!(asks.is_moved());

    over(events).await;
    assert!(other.is_moved());
    // It is not over: it goes on as another one.
    assert!(!other.activity().ended && !other.activity().busy);
    let settled = other.place().await.expect("it is settled");
    assert_eq!(without_folder(settled, &two.new), moved());
    other.leave().await.expect("it leaves");
    let left = soon("the host sees it leave", left).await.unwrap();
    assert_eq!(left, Left::Deliberately);
}

/// It is neither finished nor lost.
#[tokio::test]
async fn whoever_waits_for_a_session_that_moved_is_told_where_it_went() {
    let two = Two::new();
    let (asks, _left) = joined(&two.old).await;
    two.mover.go();
    asks.place().await.expect("it is settled");
    let waited = soon("it is told", asks.until_finished()).await;
    assert_eq!(waited, Waited::Moved(NEW.into()));
}

/// Its events end as soon as it is asked for them.
#[tokio::test]
async fn a_surface_that_joins_a_session_that_moved_is_told_too() {
    let two = Two::new();
    let (asks, _left) = joined(&two.old).await;
    two.mover.go();
    asks.place().await.expect("it is settled");
    let (late, _left) = joined(&two.old).await;
    over(late.subscribe(None).await.expect("its events")).await;
    assert!(late.is_moved());
}

/// Once the host is gone, a surface still knows where to go, though not why.
#[tokio::test]
async fn where_a_session_went_is_known_after_its_host_is_gone() {
    let two = Two::new();
    let (asks, left) = joined(&two.old).await;
    two.mover.go();
    asks.place().await.expect("it is settled");
    left.abort();
    let known = Settled::default().with_moved(Some(Moved::new(NEW.into())));
    soon("the connection ends", async {
        while asks.place().await.expect("it is known") != known {
            settle().await;
        }
    })
    .await;
    assert!(!asks.activity().ended);
}

/// A session whose host is gone without a word did not move.
#[tokio::test]
async fn a_session_that_is_lost_is_not_placed() {
    let two = Two::new();
    let (asks, left) = joined(&two.old).await;
    left.abort();
    let failed = asks.place().await.expect_err("nobody is there");
    assert!(failed.to_string().contains("was lost"), "{failed}");
    assert!(!asks.is_moved() && asks.activity().ended);
}

/// One that somebody ended is over where it is. That is no error, though nobody is left to
/// ask.
#[tokio::test]
async fn a_session_that_ended_stays_where_it_is() {
    let two = Two::new();
    let (one, _left) = joined(&two.old).await;
    let (other, _left) = joined(&two.old).await;
    let events = other.subscribe(None).await.unwrap();
    one.stop().await.expect("it ends");
    over(events).await;
    let settled = other.place().await.expect("it stays");
    assert_eq!(settled, Settled::default());
}

/// Only the message that was on its way when the session moved was typed in the other one.
#[tokio::test]
async fn a_message_that_was_typed_in_the_session_before_is_read_there() {
    let two = Two::new();
    std::fs::write(two.old.cwd.join("a.txt"), "not committed").unwrap();
    std::fs::write(two.new.cwd.join("a.txt"), "committed").unwrap();
    let old = two.old.session.id();
    let (first, _left) = joined(&two.new).await;
    first.was_typed_in(old.clone());
    first.send(named("one @a.txt")).await.expect("it is sent");
    first.send(named("two @a.txt")).await.expect("it is sent");
    // One that is not taken keeps where it was typed.
    let (second, _left) = joined(&two.new).await;
    second.was_typed_in(old.clone());
    let wrong = Input::new("nothing").with_expand(one(0..3));
    second.send(wrong).await.expect_err("it holds no name");
    second
        .steer(named("three @a.txt"))
        .await
        .expect("it is sent");
    // Whoever is offered the files here types here.
    let (third, _left) = joined(&two.new).await;
    third.was_typed_in(old.clone());
    let _: Completions = third.complete("a").await.expect("it is answered");
    third.send(named("four @a.txt")).await.expect("it is sent");
    // As one does that runs a command here first.
    let (fourth, _left) = joined(&two.new).await;
    fourth.was_typed_in(old);
    fourth.run_shell("true").await.expect_err("a turn runs");
    fourth.send(named("five @a.txt")).await.expect("it is sent");

    let speaking = tokio::spawn({
        let model = Arc::clone(&two.new.model);
        async move {
            for turn in 0..5 {
                model.say(turn, "done").await;
            }
        }
    });
    eventually("all are read", || read(&two.new).len() == 5).await;
    speaking.abort();
    let mut all = read(&two.new);
    all.sort();
    let with = |at: &str, body: &str| format!("{at} @a.txt{}", mention_block("a.txt", body));
    assert_eq!(
        all,
        [
            with("five", "committed"),
            with("four", "committed"),
            with("one", "not committed"),
            with("three", "not committed"),
            with("two", "committed"),
        ]
    );
}

/// What a surface says can cross with the host's last word, and then nobody reads it.
#[tokio::test]
async fn what_the_host_said_last_is_read_though_it_reads_no_more() {
    for _ in 0..64 {
        let (mut host, session) = Scripted::join().await;
        let (left, unread) = tokio::join!(session.leave(), async {
            let leave = host.asked("leave").await;
            host.answer(&leave, serde_json::json!({})).await;
            drop(host);
            session.interrupt().await
        });
        left.expect("the host has answered");
        unread.expect_err("the host is gone");
    }
}

#[tokio::test]
async fn why_the_host_hung_up_is_why_the_connection_was_lost() {
    let (mut host, session) = Scripted::join().await;
    let (stopped, ()) = tokio::join!(session.interrupt(), async {
        host.asked("interrupt").await;
        let refusal = serde_json::json!({
            "jsonrpc": "2.0", "id": null,
            "error": {"code": -32700, "message": "the line is too long"},
        });
        host.say(&[refusal]).await;
        drop(host);
    });

    let error = stopped.expect_err("the host is gone");
    assert!(
        error.message().contains("the line is too long"),
        "{}",
        error.message()
    );
}

#[tokio::test]
async fn what_of_the_host_cannot_be_read_is_written_down_once() {
    let (mut host, session) = Scripted::join().await;
    let (log, logged) = std::sync::mpsc::channel();
    session.on_unread(move |method| log.send(method.to_owned()).expect("it is kept"));
    let unreadable = tell("state", serde_json::json!({"activity": 5}));
    host.say(&[unreadable.clone(), unreadable]).await;
    let (stopped, ()) = tokio::join!(session.interrupt(), async {
        let call = host.asked("interrupt").await;
        host.answer(&call, serde_json::json!({})).await;
    });

    stopped.expect("the host has answered");
    assert_eq!(logged.try_iter().collect::<Vec<_>>(), ["state"]);
}
