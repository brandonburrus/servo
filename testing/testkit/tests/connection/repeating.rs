//! Messages that their sender named, and what a client reads back of what it sent.

use servo_agent_plugin_sdk::protocol::connection::{BLOB_PART_MOST, ReadBlob};
use servo_agent_plugin_sdk::{
    Attachment, BlobRef, ContentPart, Delivery, Input, SessionDriver as _, Withdrawal,
};

use super::remote::joined;
use super::*;

fn named(text: &str, id: &str) -> Input {
    Input::new(text).with_send_id(Some(QueueId::from(id.to_owned())))
}

/// What the log says was handed to the session, and what the model read of it.
fn taken(host: &Host) -> (Vec<String>, Vec<Option<QueueId>>) {
    let (mut queued, mut read) = (Vec::new(), Vec::new());
    for payload in host.sink.payloads() {
        match payload {
            EventPayload::MessageQueued { text, .. } => queued.push(text),
            EventPayload::UserMessage { queue_id, .. } => read.push(queue_id),
            _ => {}
        }
    }
    (queued, read)
}

#[tokio::test]
async fn a_repeated_message_is_sent_once_and_answered_as_the_first_was() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let (other, _left) = joined(&host).await;
    // It opens a turn, joins it, or waits behind it.
    let opened = session.send(named("one", "a-1")).await.expect("it starts");
    host.model.reply(0).await;
    let joins = session.steer(named("two", "a-2")).await.expect("it joins");
    let waits = session.send(named("three", "a-3")).await.expect("it waits");

    let again = other.send(named("one", "a-1")).await.expect("answered");
    assert_eq!(again, opened);
    let again = other.steer(named("two", "a-2")).await.expect("answered");
    assert_eq!(again, joins);
    assert_eq!(joins, Delivery::Steered(opened.clone()));
    let again = other.steer(named("three", "a-3")).await.expect("answered");
    assert_eq!(again, Delivery::Queued(waits.clone()));
    let again = other.send(named("two", "a-2")).await.expect("answered");
    assert_eq!(again, opened, "however it is asked again");

    let watched = session.watch(WatchFrom::Newest(1)).await.unwrap();
    let ids: Vec<_> = watched
        .moment
        .queue
        .iter()
        .map(|it| it.id.as_str())
        .collect();
    assert_eq!(
        ids,
        ["a-2", "a-3"],
        "a surface knows its own by their names"
    );
    for n in 0..3 {
        host.model.say(n, "done").await;
    }
    soon("the turns end", session.wait_idle()).await.unwrap();
    let again = other.send(named("three", "a-3")).await.expect("answered");
    assert_eq!(again, waits, "also once it was read");
    let (queued, read) = taken(&host);
    assert_eq!(queued, ["one", "two", "three"]);
    let ids = ["a-1", "a-2", "a-3"].map(|id| Some(QueueId::from(id.to_owned())));
    assert_eq!(read, ids);
    assert!(host.session.standing().finished, "none is still counted");
}

#[tokio::test]
async fn a_message_is_known_again_after_the_session_was_closed() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let read = session.send(named("one", "a-1")).await.expect("it starts");
    host.model.reply(0).await;
    let unread = session.send(named("two", "a-2")).await.expect("it waits");
    let log = host.sink.committed();

    let host = Host::with(Contributed {
        stored: (log, Arc::clone(&host.blobs)),
        ..Contributed::default()
    });
    let (session, _left) = joined(&host).await;
    let again = session.send(named("one", "a-1")).await.expect("answered");
    assert_eq!(again, read);
    // It was not sent, which is for its owner to decide about, and a repeat does not.
    let again = session.send(named("two", "a-2")).await.expect("answered");
    assert_eq!(again, unread);
    let watched = session.watch(WatchFrom::Newest(1)).await.unwrap();
    let id = watched.moment.unsent[0].id.clone();
    assert_eq!(id.as_str(), "a-2");
    assert!(host.model.seen.lock().unwrap().is_empty());

    let sent = session.send_unsent(&id).await.expect("the owner sends it");
    host.model.say(0, "done").await;
    soon("the turn ends", session.wait_idle()).await.unwrap();
    let again = session.send(named("two", "a-2")).await.expect("answered");
    assert_eq!(again, sent, "as when it was sent last");
}

#[tokio::test]
async fn a_message_that_was_refused_can_be_sent_again() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    host.disk_full.store(true, Ordering::SeqCst);
    let refused = session.send(named("one", "a-1")).await;
    refused.expect_err("the log does not take it");
    let refused = session.send(named("one", "a-1")).await;
    refused.expect_err("nothing says that it was taken");

    let host = Host::start();
    let (session, _left) = joined(&host).await;
    for id in ["", "queue_1", "two words", &"x".repeat(65)] {
        invalid(session.send(named("one", id)).await, "a send_id is");
        invalid(session.steer(named("one", id)).await, "a send_id is");
    }
    session.send(named("one", "a-1")).await.expect("it starts");
    host.model.reply(0).await;
    session.send(named("two", "a-2")).await.expect("it waits");
    let id = QueueId::from("a-2".to_owned());
    session.drop_queued(&id).await.expect("it still waits");
    session.send(named("two", "a-2")).await.expect("answered");
    let withdrawn = host.sink.payloads().into_iter().any(|payload| {
        matches!(
            payload,
            EventPayload::MessageWithdrawn {
                why: Withdrawal::Dropped,
                ..
            }
        )
    });
    assert!(withdrawn);
    assert_eq!(
        taken(&host).0,
        ["one", "two"],
        "a repeat does not bring it back"
    );
}

#[tokio::test]
async fn a_file_that_was_sent_is_read_in_parts() {
    let host = Host::start();
    let (session, _left) = joined(&host).await;
    let mut picture = PNG.to_vec();
    picture.resize(BLOB_PART_MOST + 10, 7);
    let files = vec![Attachment::new("a.png", picture.clone())];
    let input = Input::new("look").with_attachments(files);
    session.send(input).await.expect("it starts");
    host.model.reply(0).await;
    let blob = host
        .sink
        .payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::UserMessage { content, .. } => {
                content.into_iter().find_map(|part| match part {
                    ContentPart::Image { blob, .. } => Some(blob),
                    _ => None,
                })
            }
            _ => None,
        });
    let blob = blob.expect("the log names it");
    assert!(session.read_blob(&blob).await.expect("it is kept") == picture);

    let surface = host.join().await;
    let part = |offset| surface.client.call(ReadBlob::new(blob.clone(), offset));
    let last = part(BLOB_PART_MOST as u64).await.expect("the rest");
    assert_eq!((last.next, last.bytes), (None, picture.len() as u64));
    assert_eq!(STANDARD.decode(last.data_b64).unwrap(), [7; 10]);
    let past = part(u64::MAX).await.expect("nothing is there");
    assert_eq!((past.data_b64.as_str(), past.next), ("", None));
    let other = BlobRef::new(format!("sha256:{}", "0".repeat(64)));
    session.read_blob(&other).await.expect_err("none such");
}
