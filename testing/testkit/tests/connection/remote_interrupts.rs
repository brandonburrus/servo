//! Interrupts of a session in another process, and the messages sent just before one.
//!
//! In one process a message has reached the session before the interrupt behind it has. Here
//! it is on its way, with its files ahead of it, and the interrupt does not wait for either.

use futures::future::BoxFuture;

use super::remote::joined;
use super::*;
use servo_agent_core::connection::RemoteSession;
use servo_agent_plugin_sdk::{Attachment, Input, SessionDriver as _, TurnId};

/// A message that does not fit on one line of the connection.
fn long(text: &str) -> Input {
    Input::new(format!("{text} {}", "x".repeat(600 * 1024)))
}

fn with_picture(text: &str) -> Input {
    let mut picture = PNG.to_vec();
    picture.resize(200 * 1024, 7);
    Input::new(text).with_attachments(vec![Attachment::new("a.png", picture)])
}

type Sent = Vec<JoinHandle<Result<TurnId>>>;

/// Send `messages` and interrupt the session behind them, all before anything has been
/// written to the host. What came of each message is awaited apart.
async fn sent_and_interrupted(session: &Arc<RemoteSession>, messages: Vec<Input>) -> Sent {
    let sent = send_all(session, messages);
    soon("the interrupt is answered", session.interrupt())
        .await
        .expect("it stops");
    sent
}

fn send_all(session: &Arc<RemoteSession>, messages: Vec<Input>) -> Sent {
    let send = |message| {
        let session = Arc::clone(session);
        let mut sending: BoxFuture<'static, _> =
            Box::pin(async move { session.send(message).await });
        // A surface polls each one in the order they were typed.
        assert!(sending.as_mut().now_or_never().is_none());
        tokio::spawn(sending)
    };
    messages.into_iter().map(send).collect()
}

async fn given_back(sent: Sent) {
    for sent in sent {
        let sent = soon("the message is given back", sent).await.unwrap();
        let why = sent.expect_err("it is not sent").to_string();
        assert!(why.contains("not sent"), "{why}");
    }
}

/// The messages in the log, cut to their first word, and how the turn each is in ended.
fn read(host: &Host) -> Vec<(String, TurnReason)> {
    let (mut read, mut open) = (Vec::new(), Vec::new());
    for payload in host.sink.payloads() {
        match payload {
            EventPayload::UserMessage { content, .. } => {
                let text = content.iter().find_map(|part| match part {
                    servo_agent_plugin_sdk::ContentPart::Text { text } => text.split(' ').next(),
                    _ => None,
                });
                open.push(text.unwrap_or_default().to_owned());
            }
            EventPayload::TurnFinished { reason, .. } => {
                read.extend(open.drain(..).map(|text| (text, reason)));
            }
            _ => {}
        }
    }
    read
}

/// Answer the model's request about `text`, which only the last turn asks about, and wait
/// until all is done. A turn that was cut can still be putting its own request together, and
/// have it seen later than that one.
async fn answered(host: &Host, session: &RemoteSession, text: &str) {
    let answering = async {
        loop {
            let about = |seen: &ModelRequest| format!("{seen:?}").contains(text);
            if host.model.seen.lock().unwrap().iter().any(about) {
                for reply in &*host.model.asked.lock().unwrap() {
                    for delta in text_reply("yes") {
                        let _ = reply.unbounded_send(Ok(delta));
                    }
                    reply.close_channel();
                }
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    tokio::select! {
        idle = soon("the turns end", session.wait_idle()) => drop(idle.unwrap()),
        () = answering => {}
    }
}

#[tokio::test]
async fn an_interrupt_gives_back_what_was_sent_just_before_it() {
    let shapes: [fn() -> Vec<Input>; 5] = [
        || vec!["short".into()],
        || vec!["one".into(), "two".into()],
        || vec![with_picture("look")],
        || vec![long("long")],
        || {
            vec![
                "one".into(),
                with_picture("two"),
                long("three"),
                "four".into(),
            ]
        },
    ];
    for messages in shapes {
        let host = Host::start();
        let (session, _left) = joined(&host).await;
        let locked = host.model.key.lock().await;
        let sent = sent_and_interrupted(&session, messages()).await;
        given_back(sent).await;
        drop(locked);
        assert!(host.logged().is_empty(), "{:?}", read(&host));

        session.send("again".into()).await.expect("it is taken");
        host.model.say(0, "done").await;
        soon("the turn ends", session.wait_idle()).await.unwrap();
        assert_eq!(read(&host), [("again".to_owned(), TurnReason::Completed)]);
    }
}

/// Whoever interrupts may do next what the messages wait for.
#[tokio::test]
async fn a_message_does_not_go_on_once_the_interrupt_behind_it_is_over() {
    for message in [with_picture("look"), long("long")] {
        let host = Host::start();
        let (session, _left) = joined(&host).await;
        let locked = host.model.key.lock().await;
        let sent = sent_and_interrupted(&session, vec![message]).await;
        drop(locked);
        given_back(sent).await;
        assert!(host.logged().is_empty(), "{:?}", read(&host));
    }
}

/// What a person sends after the interrupt is not what they wanted stopped.
#[tokio::test]
async fn an_interrupt_leaves_what_is_sent_after_it_alone() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let locked = host.model.key.lock().await;
    let sent = send_all(&session, vec![with_picture("look")]);
    let mut interrupting = Box::pin(session.interrupt());
    assert!(interrupting.as_mut().now_or_never().is_none());
    let after = send_all(&session, vec!["after".into()]);
    soon("it is answered", interrupting)
        .await
        .expect("it stops");
    given_back(sent).await;
    drop(locked);
    host.model.say(0, "done").await;
    for sent in after {
        let sent = soon("it is answered", sent).await.unwrap();
        sent.expect("it is sent");
    }
    soon("the turn ends", session.wait_idle()).await.unwrap();
    assert_eq!(read(&host), [("after".to_owned(), TurnReason::Completed)]);
}

/// With a turn running they would have waited behind it, and an interrupt is for the turn.
#[tokio::test]
async fn an_interrupt_leaves_messages_on_their_way_to_a_working_session_alone() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    session.send("go".into()).await.expect("it is taken");
    host.model.reply(0).await;
    let messages = vec![with_picture("look"), long("long"), "last".into()];
    let sent = sent_and_interrupted(&session, messages).await;
    for at in 1..=3 {
        host.model.say(at, "yes").await;
    }
    for sent in sent {
        let sent = soon("it is answered", sent).await.unwrap();
        sent.expect("it waits its turn");
    }
    soon("the turns end", session.wait_idle()).await.unwrap();
    let names = ["go", "look", "long", "last"].map(ToOwned::to_owned);
    let (cut, ran) = (TurnReason::Interrupted, TurnReason::Completed);
    let expected: Vec<_> = names.into_iter().zip([cut, ran, ran, ran]).collect();
    assert_eq!(read(&host), expected);
}

/// The first starts a turn, which is what the interrupt stops. The others waited behind it.
#[tokio::test]
async fn an_interrupt_stops_the_turn_that_a_message_on_its_way_starts() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let sent = sent_and_interrupted(&session, vec![long("long"), "last".into()]).await;
    for sent in sent {
        let sent = soon("it is answered", sent).await.unwrap();
        sent.expect("the session has it");
    }
    answered(&host, &session, "last").await;
    let read = read(&host);
    assert_eq!(
        read.last(),
        Some(&("last".to_owned(), TurnReason::Completed))
    );
    assert!(
        read[..read.len() - 1]
            .iter()
            .all(|(_, how)| *how == TurnReason::Interrupted),
        "{read:?}"
    );
}

/// It found the first message there. The second one waited behind it, on its way or not.
#[tokio::test]
async fn an_interrupt_that_found_a_message_leaves_the_ones_behind_it_alone() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let sent = sent_and_interrupted(&session, vec!["go".into(), long("long")]).await;
    for sent in sent {
        let sent = soon("it is answered", sent).await.unwrap();
        sent.expect("the session has it");
    }
    answered(&host, &session, "long xxx").await;
    let read = read(&host);
    assert_eq!(
        read.last(),
        Some(&("long".to_owned(), TurnReason::Completed))
    );
    assert!(
        !read.contains(&("go".to_owned(), TurnReason::Completed)),
        "{read:?}"
    );
}

/// A command of the person holds the session as a turn does.
#[tokio::test]
async fn an_interrupt_for_a_command_leaves_messages_on_their_way_alone() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    session.run_shell("sleep 30").await.expect("it is idle");
    let sent = sent_and_interrupted(&session, vec![long("long")]).await;
    host.model.say(0, "yes").await;
    for sent in sent {
        let sent = soon("it is answered", sent).await.unwrap();
        sent.expect("the session has it");
    }
    soon("the turn ends", session.wait_idle()).await.unwrap();
    assert_eq!(read(&host), [("long".to_owned(), TurnReason::Completed)]);
}

/// A client that joins a turn is told of it by what surrounds the conversation.
#[tokio::test]
async fn an_interrupt_for_a_turn_from_before_leaves_messages_on_their_way_alone() {
    let host = Host::start();
    host.session.send("go".into()).await.expect("it is taken");
    host.model.reply(0).await;
    let (session, _left) = joined(&host).await;
    let sent = sent_and_interrupted(&session, vec![long("long")]).await;
    host.model.say(1, "yes").await;
    for sent in sent {
        let sent = soon("it is answered", sent).await.unwrap();
        sent.expect("the session has it");
    }
    soon("the turns end", session.wait_idle()).await.unwrap();
    let names = ["go", "long"].map(ToOwned::to_owned);
    let how = [TurnReason::Interrupted, TurnReason::Completed];
    assert_eq!(read(&host), names.into_iter().zip(how).collect::<Vec<_>>());
}

#[tokio::test]
async fn an_interrupt_does_not_wait_for_a_message_that_is_still_on_its_way() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    session.send("go".into()).await.expect("it is taken");
    host.model.reply(0).await;
    let mut picture = PNG.to_vec();
    picture.resize(32 * 1024 * 1024, 0);
    let big = Input::new("look").with_attachments(vec![Attachment::new("big.png", picture)]);
    let sent = sent_and_interrupted(&session, vec![big]).await;
    let last = soon("the turn ends", async {
        while host.session.activity().last.is_none() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        host.session.activity().last
    })
    .await;
    assert_eq!(last.unwrap().reason, TurnReason::Interrupted);
    assert!(sent.iter().all(|sent| !sent.is_finished()), "it came first");
}
