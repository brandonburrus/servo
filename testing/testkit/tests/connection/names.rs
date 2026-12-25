//! The names a person typed in a message, read by the host for a client that only says
//! where they are.

use servo_agent_sdk::mention_block;

use super::*;

/// The one name a text has, at `name`.
fn one(name: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
    vec![name]
}

/// What each message says that `events` record, and what they warn of after it.
fn said(events: &[Event]) -> Vec<String> {
    let said = events.iter().filter_map(|event| match &event.payload {
        EventPayload::UserMessage { content, .. } => content.iter().find_map(|part| match part {
            servo_agent_sdk::ContentPart::Text { text } => Some(text.clone()),
            _ => None,
        }),
        EventPayload::Warning { code, message, .. } if code == "mention_unread" => {
            Some(format!("warned: {message}"))
        }
        _ => None,
    });
    said.collect()
}

#[tokio::test]
async fn the_host_reads_the_files_a_client_names() {
    let host = Host::start();
    std::fs::write(host.cwd.join("a.txt"), "alpha").expect("a file");
    let mut surface = host.join().await;
    surface.open().await;
    let line = "see @a.txt and @gone.txt";
    let sent = SendInput::new(line).with_expand([4..10, 15..24].to_vec());
    surface.client.call(sent).await.expect("it is taken");
    host.model.say(0, "done").await;
    let read = format!("{line}{}", mention_block("a.txt", "alpha"));
    let gone =
        "warned: @gone.txt was sent as typed: there is no such file in this workspace".to_owned();
    assert_eq!(said(&surface.turn().await), [read, gone]);
}

/// A script marks no names, so its text is only text.
#[tokio::test]
async fn a_message_that_marks_nothing_names_nothing() {
    let host = Host::start();
    std::fs::write(host.cwd.join("a.txt"), "alpha").expect("a file");
    let mut surface = host.join().await;
    surface.open().await;
    surface.send("see @a.txt").await;
    host.model.say(0, "done").await;
    assert_eq!(said(&surface.turn().await), ["see @a.txt"]);
}

/// The host decides what a message says, whatever a client claims about it, and one that
/// it refuses leaves nothing behind.
#[tokio::test]
async fn a_range_a_client_made_up_is_refused() {
    let host = Host::start();
    let surface = host.join().await;
    for (start, end) in [(0, 3), (4, 999), (6, 4), (0, usize::MAX)] {
        let expand = vec![std::ops::Range { start, end }];
        let sent = SendInput::new("see @a.txt").with_expand(expand.clone());
        invalid(surface.client.call(sent).await, "hold no name to read");
        let steered = SteerInput::new("see @a.txt").with_expand(expand);
        invalid(surface.client.call(steered).await, "hold no name to read");
    }
    assert!(host.logged().is_empty());
}

/// Two clients see one list, and whichever takes a message back can go on typing it.
#[tokio::test]
async fn a_message_that_waits_is_given_back_with_its_names() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    surface.send("first").await;
    host.model.reply(0).await;
    let expand = one(4..10);
    let sent = SendInput::new("see @a.txt").with_expand(expand.clone());
    surface.client.call(sent).await.expect("it is taken");
    let steered = SteerInput::new("or @a.txt now").with_expand(one(3..9));
    surface.client.call(steered).await.expect("it is taken");
    let listed = loop {
        if let EventPayload::Transient(TransientPayload::QueueChanged { queue, .. }) =
            surface.event().await.payload
            && queue.len() == 2
        {
            break queue;
        }
    };
    let listed: Vec<_> = listed.into_iter().map(|waits| waits.expand).collect();
    assert_eq!(listed, [one(3..9), one(4..10)]);
    let take = TakeQueued::new(QueueId::new("queue_2"));
    let taken = surface.client.call(take).await.expect("nobody read it");
    assert_eq!((taken.text.as_str(), taken.expand), ("see @a.txt", expand));
}
