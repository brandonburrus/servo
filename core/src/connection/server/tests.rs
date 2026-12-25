use futures::stream;
use servo_agent_sdk::testing::{FakeManager, FakeSession};
use servo_agent_sdk::{Event, Sessions, TransientPayload};
use tokio::io::AsyncReadExt as _;

use super::*;

/// How many events a client that stalled has still to be given.
const MISSED: usize = 24;

/// A greeted client with [`MISSED`] events of 1 MiB to be given, none of which says when
/// it was made: what a session recovers for a client that fell behind does not.
fn behind() -> Served {
    let sessions = Arc::new(FakeManager::new(crate::fold)) as Arc<dyn Sessions>;
    let session = Arc::new(FakeSession::new(crate::fold)) as Arc<dyn SessionHandle>;
    let server = Server::new(session, FrontendHost::new(sessions), "1.2.3");
    let arriving = server.shared.register.arrives();
    let mut served = Served::new(server.shared, Outbound::new(), arriving);
    let missed = StreamItem::Event {
        event: Box::new(Event::transient(TransientPayload::ToolOutput {
            call_id: "call_1".into(),
            data: "x".repeat(1024 * 1024),
        })),
        queued_at_unix_us: None,
    };
    let events = stream::iter(vec![missed; MISSED]).chain(stream::pending());
    served.greeting = Greeting::Given;
    served.events = Some(events.boxed().fuse());
    served
}

#[tokio::test]
async fn a_client_that_missed_much_is_given_it_as_it_reads() {
    let mut served = behind();
    served.tell_state();
    let waiting = served.out.waiting();
    assert!(waiting >= UNREAD_MOST, "{waiting}");
    assert!(waiting < UNREAD_MOST + 2 * 1024 * 1024, "{waiting}");
}

/// The answer to a call waits until there was room for each event before it.
#[tokio::test]
async fn an_answer_goes_behind_all_a_client_missed() {
    let mut served = behind();
    let done = answered::<Set>(7, Ok(EmptyResult::new()));
    assert!(served.finish(done).is_none());
    let waiting = served.out.waiting();
    assert!(waiting < UNREAD_MOST + 2 * 1024 * 1024, "{waiting}");

    let (near, mut far) = tokio::io::duplex(64 * 1024);
    let writer = tokio::spawn({
        let out = served.out.clone();
        async move { out.write_to(near).await }
    });
    let reader = tokio::spawn(async move {
        let mut read = Vec::new();
        far.read_to_end(&mut read).await.expect("it is written");
        read
    });
    while !served.due.is_empty() {
        served.out.below(UNREAD_MOST).await;
        assert!(served.give_due().is_none());
        assert!(served.out.waiting() < UNREAD_MOST + 2 * 1024 * 1024);
    }
    served.out.close();
    writer.await.expect("it ran").expect("it wrote");
    let read = reader.await.expect("it ran");
    let mut messages = Reader::new(read.as_slice(), MESSAGE_MOST);
    let mut events = 0;
    loop {
        match messages.next().await.expect("it is read") {
            Some(Incoming::Tell { method, .. }) if method == "event" => events += 1,
            Some(Incoming::Reply { id, .. }) => {
                assert_eq!((id, events), (7, MISSED));
                break;
            }
            Some(_) => {}
            None => panic!("it is never answered"),
        }
    }
}

/// A file of a message that waited goes back to its client, up to what one may have there.
#[test]
fn files_are_handed_back_until_a_client_has_as_much_as_it_may() {
    let files = Files::default();
    files.held().bytes = STAGED_MOST - 1;
    files.have_room().expect("there is some");
    files.keep(Attachment::new("a.txt", vec![b'a'; 2]));
    let refused = files.have_room().expect_err("there is none").to_string();
    assert!(refused.contains("send them first"), "{refused}");
}
