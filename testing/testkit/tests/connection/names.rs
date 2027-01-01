//! The names a person typed in a message, read by the host for a client that only says
//! where they are.

use servo_agent_plugin_sdk::{
    CommandActivity, ContentPart, Excerpt, SlashCommandOptions, mention_block,
};

use super::*;

/// The one name a text has, at `name`.
pub(super) fn one(name: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
    vec![name]
}

/// What each message says that `events` record, and what they warn of after it.
pub(super) fn said(events: &[Event]) -> Vec<String> {
    let said = events.iter().filter_map(|event| match &event.payload {
        EventPayload::UserMessage { content, .. } => content.iter().find_map(|part| match part {
            servo_agent_plugin_sdk::ContentPart::Text { text } => Some(text.clone()),
            _ => None,
        }),
        EventPayload::Warning { code, message, .. }
            if ["mention_unread", "skill_not_loaded"].contains(&code.as_str()) =>
        {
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

/// `/review`, which has `<review>` for the model, or which is broken.
struct Review {
    broken: bool,
}

#[async_trait]
impl SlashCommand for Review {
    fn name(&self) -> &str {
        "review"
    }

    fn summary(&self) -> &str {
        "Reviews"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        _: &str,
        services: &dyn FrontendServices,
        _: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        match self.broken {
            true => Err(Error::Invalid("the file is gone".to_owned())),
            false => services.submit("<review>".to_owned()),
        }
    }
}

fn reviewing(broken: bool) -> Host {
    let options = SlashCommandOptions::default().with_kind("Skill");
    let review = SlashCommandEntry::new(Arc::new(Review { broken }), options);
    Host::with(Contributed {
        commands: vec![Arc::new(review)],
        ..Contributed::default()
    })
}

#[tokio::test]
async fn the_host_loads_the_skills_a_client_names() {
    let host = reviewing(false);
    let mut surface = host.join().await;
    surface.open().await;
    let sent = SendInput::new("do a /review").with_expand(one(5..12));
    surface.client.call(sent).await.expect("it is taken");
    host.model.say(0, "done").await;
    assert_eq!(
        said(&surface.turn().await),
        ["<review>\n\nARGUMENTS: do a /review"]
    );
}

/// The client that sent it is told at once of a skill there is not, and by the events of
/// one that has nothing to say.
#[tokio::test]
async fn a_client_hears_of_a_skill_that_cannot_be_loaded() {
    let host = reviewing(true);
    let mut surface = host.join().await;
    surface.open().await;
    let sent = SendInput::new("do a /revue").with_expand(one(5..11));
    let refused = surface.client.call(sent).await.expect_err("it is no skill");
    assert_eq!(refused.message(), "there is no /revue skill");
    let sent = SendInput::new("do a /review").with_expand(one(5..12));
    surface.client.call(sent).await.expect("it is taken");
    let warned = "warned: the message was not sent, because /review could not be loaded: \
                  the file is gone";
    assert_eq!(said(&surface.turn().await), [warned]);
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
    assert_eq!(
        (taken.message.text.as_str(), taken.message.expand),
        ("see @a.txt", expand)
    );
}

/// Lines that the person selected are put after the text, wait with the message, and are
/// refused for a file that a name would not read either.
#[tokio::test]
async fn lines_of_a_file_go_with_a_message() {
    let host = Host::start();
    std::fs::write(host.cwd.join("a.txt"), "one\ntwo\n").unwrap();
    let surface = host.join().await;
    let outside = SendInput::new("why?").with_excerpts(vec![Excerpt::new("../b", 1, 1, "x")]);
    let refused = surface
        .client
        .call(outside)
        .await
        .expect_err("no such place");
    assert!(refused.to_string().contains("outside"), "{refused}");

    let lines = vec![Excerpt::new("a.txt", 2, 2, "two")];
    let first = SendInput::new("why?").with_excerpts(lines.clone());
    surface.client.call(first).await.expect("it is sent");
    surface
        .client
        .call(SendInput::new("and?").with_excerpts(lines.clone()))
        .await
        .unwrap();
    let waits = surface.open().await.queue.remove(0);
    let range = waits.excerpts[0].range.expect("which lines");
    assert_eq!((waits.excerpts[0].path.as_str(), range.first), ("a.txt", 2));
    let taken = surface
        .client
        .call(TakeQueued::new(waits.id))
        .await
        .unwrap();
    assert_eq!(
        (taken.message.text.as_str(), taken.message.excerpts),
        ("and?", lines)
    );

    host.model.say(0, "because").await;
    let read = "why?\n\n<file path=\"a.txt\" lines=\"2\">\ntwo\n</file>";
    let said = host.sink.committed().into_iter().any(|event| {
        matches!(&event.payload, EventPayload::UserMessage { content, .. }
            if matches!(&content[..], [ContentPart::Text { text }] if text == read))
    });
    assert!(said, "{:?}", host.sink.committed());
}
