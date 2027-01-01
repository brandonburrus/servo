use std::sync::Arc;
use std::sync::atomic::Ordering;

use async_trait::async_trait;
use crossterm::event::{KeyCode, KeyModifiers};
use servo_agent_plugin_sdk::{
    Attachment, CommandActivity, CommittedPayload, Error, FrontendServices, Input, Result,
    SessionHandle, SlashCommand, SlashCommandEntry, SlashCommandOptions, StoppedBy, TurnReason,
};

use crate::agents::fake::FakeTree;
use crate::app::permission::tests::app;
use crate::app::{Block, NoteKind};
use crate::frontend::tests::{Taking, attended};
use crate::held::Line;
use crate::opening::tests::{Desk, a_millisecond};
use crate::queue::fake::FakeQueue;
use crate::surface::Signals;

/// A command that sends a turn of its own, as a skill does.
struct Reviews;

#[async_trait]
impl SlashCommand for Reviews {
    fn name(&self) -> &str {
        "review"
    }

    fn summary(&self) -> &str {
        "reads every line"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        services.submit("the review skill".to_owned())
    }
}

/// Give the surface that command.
fn reviews(desk: &Desk) {
    let command = Arc::new(SlashCommandEntry::new(
        Arc::new(Reviews),
        SlashCommandOptions::new().yielding().with_kind("Skill"),
    ));
    desk.shared.replace_slash_commands(vec![command]);
}

/// A surface over a session that says what waits in it, with `left` never sent when it was
/// last open.
async fn over(left: Vec<Input>) -> (Desk, Arc<FakeTree>) {
    let desk = Desk::new();
    desk.shared.replace_slash_commands(Vec::new());
    let session = Arc::clone(desk.host.session());
    let mut queue = FakeQueue::default();
    for input in left {
        queue.left(input);
    }
    *session.queue.lock().expect("not poisoned") = Some(queue);
    desk.host.goes_on();
    desk.ready().await;
    (desk, session)
}

/// The same with a turn running, and `queued` waiting behind it.
async fn busy(queued: &[&str]) -> (Desk, Arc<FakeTree>) {
    let (desk, session) = over(Vec::new()).await;
    desk.sends("start");
    desk.until("a turn", |_| *session.turn.borrow()).await;
    for text in queued {
        queues(&desk, text);
    }
    desk.until("the messages", |_| session.waiting() == queued)
        .await;
    desk.until("the list", |desk| {
        desk.shared.app().queue.queued() == queued
    })
    .await;
    (desk, session)
}

/// Type `text` and have it wait for the turn that runs.
fn queues(desk: &Desk, text: &str) {
    desk.writes(text);
    desk.press(KeyCode::Enter, KeyModifiers::CONTROL);
}

fn edits_first(desk: &Desk) {
    desk.press(KeyCode::Up, KeyModifiers::ALT);
}

fn edits_last(desk: &Desk) {
    desk.press(KeyCode::Down, KeyModifiers::ALT);
}

fn enters(desk: &Desk) {
    desk.press(KeyCode::Enter, KeyModifiers::NONE);
}

fn escapes(desk: &Desk) {
    desk.press(KeyCode::Esc, KeyModifiers::NONE);
}

fn clears(desk: &Desk) {
    desk.press(KeyCode::Char('x'), KeyModifiers::CONTROL);
}

fn erases(desk: &Desk, text: &str) {
    for _ in text.chars() {
        desk.press(KeyCode::Backspace, KeyModifiers::NONE);
    }
}

async fn waits(desk: &Desk, session: &FakeTree, texts: &[&str]) {
    waits_as(desk, session, texts, texts).await;
}

/// [`waits`], where the dock shows them as `shown`.
async fn waits_as(desk: &Desk, session: &FakeTree, texts: &[&str], shown: &[&str]) {
    desk.until(&format!("{texts:?} waiting"), |_| {
        session.waiting() == texts
    })
    .await;
    desk.until(&format!("{shown:?} in the dock"), |desk| {
        desk.shared.app().queue.queued() == shown
    })
    .await;
}

async fn unsent(desk: &Desk, texts: &[&str]) {
    desk.until(&format!("{texts:?} not sent"), |desk| {
        desk.screen().matches("Not sent").count() == texts.len()
            && texts.iter().all(|text| desk.screen().contains(text))
    })
    .await;
}

/// Everything the surface told the person, but for the hints.
fn said(desk: &Desk) -> Vec<String> {
    let app = desk.shared.app();
    let blocks = app.blocks.iter().filter_map(|block| match block {
        Block::Note {
            kind: NoteKind::Feedback,
            text,
        } => Some(text.clone()),
        Block::Warning { message, .. } => Some(message.clone()),
        Block::Failure { problem, .. } => Some(problem.clone()),
        _ => None,
    });
    blocks.collect()
}

fn recalls(desk: &Desk) -> Vec<String> {
    desk.shared.app().history.entries().to_vec()
}

fn asked(session: &FakeTree) -> Vec<String> {
    let heard = session.heard();
    let of_queue = |call: &String| {
        ["take", "drop", "send"]
            .iter()
            .any(|to| call.starts_with(to))
    };
    heard.into_iter().filter(of_queue).collect()
}

/// Give anything that would still happen the time to.
async fn settles(desk: &Desk) {
    let frames = desk.shared.drawn().len();
    for _ in 0..600 {
        a_millisecond().await;
    }
    assert!(desk.shared.drawn().len() >= frames);
}

#[tokio::test(start_paused = true)]
async fn a_message_at_either_end_opens_in_the_prompt_and_goes_back_to_that_end() {
    let (desk, session) = busy(&["one", "two", "three"]).await;
    desk.writes("a draft");

    edits_first(&desk);
    desk.draft_is("one").await;
    waits(&desk, &session, &["two", "three"]).await;
    enters(&desk);
    desk.draft_is("a draft").await;
    waits(&desk, &session, &["one", "two", "three"]).await;

    edits_last(&desk);
    desk.draft_is("three").await;
    waits(&desk, &session, &["one", "two"]).await;
    enters(&desk);
    desk.draft_is("a draft").await;
    waits(&desk, &session, &["one", "two", "three"]).await;
    assert_eq!(said(&desk), [""; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_changed_message_goes_back_to_its_place() {
    let (desk, session) = busy(&["one", "two", "three"]).await;
    edits_first(&desk);
    desk.draft_is("one").await;
    desk.sends(", please");
    waits(&desk, &session, &["one, please", "two", "three"]).await;

    edits_last(&desk);
    desk.draft_is("three").await;
    // Either of the keys that send does it.
    queues(&desk, " times");
    waits(&desk, &session, &["one, please", "two", "three times"]).await;
    desk.draft_is("").await;
    let recalls = recalls(&desk);
    assert_eq!(recalls[recalls.len() - 2..], ["one, please", "three times"]);
}

#[tokio::test(start_paused = true)]
async fn an_emptied_message_is_dropped_and_kept_to_recall() {
    let (desk, session) = busy(&["one", "two"]).await;
    desk.writes("a draft");
    edits_first(&desk);
    desk.draft_is("one").await;
    erases(&desk, "one");
    desk.draft_is("").await;
    enters(&desk);
    desk.draft_is("a draft").await;
    waits(&desk, &session, &["two"]).await;
    assert_eq!(
        said(&desk),
        ["1 message was dropped; Up brings it back from input history"]
    );
    assert_eq!(recalls(&desk).last().map(String::as_str), Some("one"));
}

/// It is not in the session any more, so the turn that ends does not send it.
#[tokio::test(start_paused = true)]
async fn a_message_that_is_open_when_the_session_comes_to_rest_starts_a_turn() {
    for changed in ["", ", please"] {
        let (desk, session) = busy(&["one"]).await;
        edits_first(&desk);
        desk.draft_is("one").await;
        session.finish_turn(TurnReason::Completed);
        desk.until("at rest", |desk| !desk.shared.app().status.busy())
            .await;
        assert_eq!(desk.host.took(), ["start", "one"], "it was queued once");

        desk.sends(changed);
        let sent = format!("one{changed}");
        desk.until("a turn", |desk| {
            desk.host.took() == ["start", "one", &*sent]
        })
        .await;
        assert!(*session.turn.borrow());
        waits(&desk, &session, &[]).await;
    }
}

/// The turn that ends has the next message read, and the one that is open is still ahead of
/// the rest.
#[tokio::test(start_paused = true)]
async fn the_messages_behind_the_open_one_go_on_being_read() {
    let (desk, session) = busy(&["one", "two", "three"]).await;
    edits_first(&desk);
    desk.draft_is("one").await;
    session.reads_the_next();
    waits(&desk, &session, &["three"]).await;
    enters(&desk);
    waits(&desk, &session, &["one", "three"]).await;
}

#[tokio::test(start_paused = true)]
async fn an_edit_key_puts_the_open_message_back_first() {
    let (desk, session) = busy(&["one", "two", "three"]).await;
    desk.writes("a draft");
    edits_first(&desk);
    desk.draft_is("one").await;
    desk.writes(", please");
    edits_last(&desk);
    desk.draft_is("three").await;
    waits(&desk, &session, &["one, please", "two"]).await;

    edits_first(&desk);
    desk.draft_is("one, please").await;
    waits(&desk, &session, &["two", "three"]).await;
    escapes(&desk);
    desk.draft_is("a draft").await;
    waits(&desk, &session, &["one, please", "two", "three"]).await;
}

/// There is no other message at that end, so what was typed into this one stays.
#[tokio::test(start_paused = true)]
async fn the_key_of_the_open_message_leaves_it_open() {
    let (desk, session) = busy(&["one"]).await;
    edits_first(&desk);
    desk.draft_is("one").await;
    desk.writes(" more");
    edits_first(&desk);
    edits_last(&desk);
    settles(&desk).await;
    desk.draft_is("one more").await;
    assert_eq!(asked(&session), ["take queue_1"]);

    // One that was emptied goes back as it was: only `Enter` drops it.
    erases(&desk, "one more");
    session.hears_from_elsewhere("two".into());
    edits_last(&desk);
    desk.draft_is("two").await;
    waits(&desk, &session, &["one"]).await;
}

/// The first of either key ends the edit, and the turn goes on.
#[tokio::test(start_paused = true)]
async fn escape_and_ctrl_c_put_the_message_back_as_it_was() {
    let keys = [
        (KeyCode::Esc, KeyModifiers::NONE),
        (KeyCode::Char('c'), KeyModifiers::CONTROL),
    ];
    for (code, held) in keys {
        let (desk, session) = busy(&["one", "two"]).await;
        desk.writes("a draft");
        edits_last(&desk);
        desk.draft_is("two").await;
        desk.writes(" more");
        desk.press(code, held);
        desk.draft_is("a draft").await;
        waits(&desk, &session, &["one", "two"]).await;
        assert!(!session.heard().contains(&"interrupt".to_owned()));
        // What was changed is not lost with it.
        assert_eq!(recalls(&desk).last().map(String::as_str), Some("two more"));

        desk.press(code, held);
        desk.until("an interrupt", |_| {
            session.heard().contains(&"interrupt".to_owned())
        })
        .await;
    }
}

#[tokio::test(start_paused = true)]
async fn the_draft_comes_back_whole() {
    let (desk, session) = busy(&["one"]).await;
    let pasted = (1..=20).map(|line| format!("line {line}\n"));
    let pasted: String = pasted.collect();
    desk.writes("read @notes.txt and ");
    desk.pastes(&pasted);
    desk.writes(" too");
    desk.press(KeyCode::Left, KeyModifiers::NONE);
    let shown = "read @notes.txt and [Pasted 20 lines] too";
    desk.draft_is(shown).await;

    edits_first(&desk);
    desk.draft_is("one").await;
    escapes(&desk);
    desk.draft_is(shown).await;
    assert_eq!(desk.shared.app().input.cursor(), shown.len() - 1);
    waits(&desk, &session, &["one"]).await;
    queues(&desk, "");
    let sent = format!("read @notes.txt and {pasted} too");
    waits(&desk, &session, &["one", &sent]).await;
    let named = session.named.lock().expect("not poisoned").clone();
    assert_eq!(named, ["@notes.txt"]);
}

/// A walk through the history that was under way goes on from where it was.
#[tokio::test(start_paused = true)]
async fn a_prompt_that_was_recalled_comes_back_with_its_draft_behind_it() {
    let (desk, _) = busy(&["one"]).await;
    desk.writes("a draft");
    desk.press(KeyCode::Up, KeyModifiers::NONE);
    desk.press(KeyCode::Up, KeyModifiers::NONE);
    desk.draft_is("start").await;
    edits_first(&desk);
    desk.draft_is("one").await;
    escapes(&desk);
    desk.draft_is("start").await;
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.press(KeyCode::Down, KeyModifiers::NONE);
    desk.draft_is("a draft").await;
}

#[tokio::test(start_paused = true)]
async fn what_steers_the_turn_is_left_alone() {
    let (desk, session) = busy(&[]).await;
    desk.sends("use tabs");
    desk.until("a steer", |desk| {
        desk.shared.app().queue.steering() == ["use tabs"]
    })
    .await;
    desk.writes("a draft");
    edits_first(&desk);
    edits_last(&desk);
    clears(&desk);
    settles(&desk).await;
    desk.draft_is("a draft").await;
    assert_eq!(asked(&session), [""; 0]);
    assert_eq!(desk.shared.app().queue.steering(), ["use tabs"]);
    assert_eq!(said(&desk), [""; 0]);
}

/// The session answers in its own time, and what is typed until then is the draft's.
#[tokio::test(start_paused = true)]
async fn what_is_typed_before_the_message_opens_stays_with_the_draft() {
    let (desk, session) = busy(&["one", "two"]).await;
    session.sits_on("take queue_1");
    edits_first(&desk);
    desk.until("the call", |_| asked(&session) == ["take queue_1"])
        .await;
    // Another press while one is on its way takes no second message.
    edits_last(&desk);
    desk.writes("a draft");
    desk.draft_is("a draft").await;
    session.answers("take queue_1", Ok(()));
    desk.draft_is("one").await;
    escapes(&desk);
    desk.draft_is("a draft").await;
    waits(&desk, &session, &["one", "two"]).await;
    assert_eq!(asked(&session), ["take queue_1"]);
}

/// The list of the session comes a moment after the line shows, and the key means the line
/// that shows.
#[tokio::test(start_paused = true)]
async fn the_key_waits_for_a_line_that_is_on_its_way() {
    let (desk, session) = busy(&["one"]).await;
    session.sits_on("two");
    queues(&desk, "two");
    edits_last(&desk);
    desk.until("the line", |desk| {
        desk.shared.app().queue.queued() == ["one", "two"] && desk.shared.app().input.is_empty()
    })
    .await;
    session.answers("two", Ok(()));
    desk.draft_is("two").await;
    waits(&desk, &session, &["one"]).await;
}

#[tokio::test(start_paused = true)]
async fn a_message_that_somebody_else_was_faster_with_is_said_to_be_gone() {
    let (desk, session) = busy(&["one", "two"]).await;
    desk.writes("a draft");
    session.sits_on("take queue_1");
    edits_first(&desk);
    desk.until("the call", |_| asked(&session) == ["take queue_1"])
        .await;
    session.loses("queue_1");
    session.answers("take queue_1", Ok(()));
    desk.until("a word of it", |desk| !said(desk).is_empty())
        .await;
    settles(&desk).await;
    assert_eq!(
        said(&desk),
        ["That message is not waiting any more: it was sent or dropped"]
    );
    desk.draft_is("a draft").await;
    waits(&desk, &session, &["two"]).await;
    // The next press finds the next one.
    edits_first(&desk);
    desk.draft_is("two").await;
}

#[tokio::test(start_paused = true)]
async fn a_message_whose_files_cannot_come_along_stays_where_it_is() {
    let (desk, session) = busy(&[]).await;
    let files = vec![Attachment::new("plan.pdf", vec![1])];
    session.hears_from_elsewhere(Input::new("read this").with_attachments(files));
    desk.until("the list", |desk| {
        desk.shared.app().queue.queued() == ["[File: plan.pdf] read this"]
    })
    .await;
    desk.writes("a draft");
    session.sits_on("take queue_1");
    let refused = "message queue_1 cannot be taken back with its files: plan.pdf";
    session.answers("take queue_1", Err(Error::Invalid(refused.to_owned())));
    edits_first(&desk);
    desk.until("a word of it", |desk| !said(desk).is_empty())
        .await;
    settles(&desk).await;
    assert_eq!(
        said(&desk),
        ["That message stays in the queue: its files cannot be brought into the prompt"]
    );
    desk.draft_is("a draft").await;
    let shown = ["[File: plan.pdf] read this"];
    waits_as(&desk, &session, &["read this"], &shown).await;
}

/// Only what was typed as a name is one, whoever typed it.
#[tokio::test(start_paused = true)]
async fn an_edited_message_keeps_its_names_and_its_files() {
    let (desk, session) = busy(&[]).await;
    let text = "read @a.rs for the @Override";
    let name = 5..10;
    let input = Input::new(text)
        .with_expand(vec![name])
        .with_attachments(vec![Attachment::new("plan.pdf", vec![1])]);
    session.hears_from_elsewhere(input);
    desk.until("the list", |desk| {
        desk.shared.app().queue.queued() == [format!("[File: plan.pdf] {text}").as_str()]
    })
    .await;
    edits_last(&desk);
    desk.draft_is(&format!("[File: plan.pdf] {text}")).await;
    desk.shows("Editing queued message").await;
    // The list of files does not open over a name that was only given back.
    assert!(desk.shared.app().list().is_none());
    desk.sends(" and @b.rs");
    let sent = "read @a.rs for the @Override and @b.rs";
    let shown = format!("[File: plan.pdf] {sent}");
    waits_as(&desk, &session, &[sent], &[&shown]).await;
    let named = session.named.lock().expect("not poisoned").clone();
    assert_eq!(named, ["@a.rs", "@b.rs"]);
    let files = session.files.lock().expect("not poisoned").clone();
    assert_eq!(files, ["plan.pdf"]);
}

/// What a skill says is long, and nobody typed it: the line that ran it opens instead, and
/// left as it is the same words go back.
#[tokio::test(start_paused = true)]
async fn a_message_that_a_command_sent_opens_as_the_line_that_was_typed() {
    let (desk, session) = busy(&[]).await;
    let words = "<skill name=\"review\">\nRead every line.\n</skill>\n\nARGUMENTS: the parser";
    session.hears_from_elsewhere(words.into());
    desk.until("the list", |desk| {
        desk.shared.app().queue.queued() == ["/review the parser"]
    })
    .await;
    edits_first(&desk);
    desk.draft_is("/review the parser").await;
    enters(&desk);
    desk.until("the words", |_| session.waiting() == [words])
        .await;
    assert_eq!(desk.shared.app().queue.queued(), ["/review the parser"]);
}

#[tokio::test(start_paused = true)]
async fn the_oldest_unsent_message_is_the_first_and_stays_until_it_is_sent() {
    let (desk, session) = over(vec!["left over".into(), "then this".into()]).await;
    unsent(&desk, &["left over", "then this"]).await;
    edits_first(&desk);
    desk.draft_is("left over").await;
    desk.shows("Editing unsent message").await;
    unsent(&desk, &["then this"]).await;
    escapes(&desk);
    unsent(&desk, &["left over", "then this"]).await;
    assert_eq!(asked(&session), [""; 0], "nobody else has to know");

    edits_first(&desk);
    desk.draft_is("left over").await;
    enters(&desk);
    desk.until("a turn", |desk| desk.host.took() == ["left over"])
        .await;
    unsent(&desk, &["then this"]).await;
    assert_eq!(asked(&session), ["send queue_1"]);

    // One after the other they are read in the order they were typed.
    session.hears_from_elsewhere("theirs".into());
    edits_first(&desk);
    desk.draft_is("then this").await;
    enters(&desk);
    waits(&desk, &session, &["theirs", "then this"]).await;
    unsent(&desk, &[]).await;
}

#[tokio::test(start_paused = true)]
async fn an_unsent_message_is_sent_as_it_was_changed_to() {
    let name = 5..10;
    let (desk, session) = over(vec![Input::new("read @a.rs").with_expand(vec![name])]).await;
    edits_last(&desk);
    desk.draft_is("read @a.rs").await;
    desk.sends(" first");
    desk.until("a turn", |desk| desk.host.took() == ["read @a.rs first"])
        .await;
    unsent(&desk, &[]).await;
    desk.draft_is("").await;
    assert_eq!(asked(&session), ["take queue_1"]);
    let named = session.named.lock().expect("not poisoned").clone();
    assert_eq!(named, ["@a.rs"]);
}

/// The session gives it up once, and the second press sends nothing else.
#[tokio::test(start_paused = true)]
async fn a_changed_unsent_message_is_asked_for_once() {
    let (desk, session) = over(vec!["left over".into()]).await;
    session.sits_on("take queue_1");
    edits_first(&desk);
    desk.draft_is("left over").await;
    desk.sends(" now");
    enters(&desk);
    desk.until("the call", |_| !asked(&session).is_empty())
        .await;
    settles(&desk).await;
    session.answers("take queue_1", Ok(()));
    desk.until("a turn", |desk| desk.host.took() == ["left over now"])
        .await;
    settles(&desk).await;
    assert_eq!(asked(&session), ["take queue_1"]);
    assert_eq!(said(&desk), [""; 0]);
}

#[tokio::test(start_paused = true)]
async fn an_unsent_message_is_dropped_when_it_is_emptied() {
    let (desk, session) = over(vec!["left over".into()]).await;
    desk.writes("a draft");
    edits_first(&desk);
    desk.draft_is("left over").await;
    erases(&desk, "left over");
    enters(&desk);
    desk.draft_is("a draft").await;
    unsent(&desk, &[]).await;
    desk.until("a word of it", |desk| {
        said(desk) == ["1 message was dropped; Up brings it back from input history"]
    })
    .await;
    assert_eq!(asked(&session), ["drop queue_1"]);
    assert_eq!(recalls(&desk), ["left over"]);
    assert_eq!(desk.host.took(), [""; 0]);
}

/// It was open here and decided about elsewhere.
#[tokio::test(start_paused = true)]
async fn an_unsent_message_that_is_gone_at_the_enter_is_kept_to_recall() {
    for changed in ["", " more"] {
        let (desk, session) = over(vec!["left over".into()]).await;
        desk.writes("a draft");
        edits_first(&desk);
        desk.draft_is("left over").await;
        session.loses("queue_1");
        desk.sends(changed);
        desk.until("a word of it", |desk| !said(desk).is_empty())
            .await;
        settles(&desk).await;
        assert_eq!(
            said(&desk),
            ["That message is not waiting any more: it was sent or dropped"]
        );
        desk.draft_is("a draft").await;
        assert_eq!(recalls(&desk), [format!("left over{changed}")]);
        assert_eq!(desk.host.took(), [""; 0]);
        assert!(!desk.shared.app().status.busy());
    }
}

/// One key drops it and one keeps it, and its words are in the history either way.
#[tokio::test(start_paused = true)]
async fn an_unsent_message_whose_file_is_gone_can_be_dropped() {
    for drops in [true, false] {
        let files = vec![Attachment::new("plan.pdf", vec![1])];
        let (desk, session) = over(vec![Input::new("read this").with_attachments(files)]).await;
        desk.writes("a draft");
        session.sits_on("send queue_1");
        let gone = "attachment plan.pdf could not be read";
        session.answers("send queue_1", Err(Error::Other(gone.to_owned())));
        edits_first(&desk);
        desk.draft_is("read this").await;
        enters(&desk);
        desk.shows(gone).await;
        desk.shows("Enter drops the message, Esc keeps it").await;
        desk.draft_is("").await;
        assert_eq!(recalls(&desk), ["read this"]);
        desk.until("at rest", |desk| !desk.shared.app().status.busy())
            .await;

        match drops {
            true => enters(&desk),
            false => escapes(&desk),
        }
        desk.draft_is("a draft").await;
        settles(&desk).await;
        let left: &[&str] = if drops { &[] } else { &["read this"] };
        unsent(&desk, left).await;
        assert_eq!(asked(&session).contains(&"drop queue_1".to_owned()), drops);
    }
}

/// The message is still there with its files, and so is what was typed into it.
#[tokio::test(start_paused = true)]
async fn an_unsent_message_that_cannot_be_changed_stays_open() {
    let files = vec![Attachment::new("plan.pdf", vec![1])];
    let (desk, session) = over(vec![Input::new("read this").with_attachments(files)]).await;
    session.sits_on("take queue_1");
    let refused = "message queue_1 cannot be taken back with its files: plan.pdf";
    session.answers("take queue_1", Err(Error::Invalid(refused.to_owned())));
    edits_first(&desk);
    desk.draft_is("read this").await;
    desk.sends(" now");
    desk.shows("The changed message was not sent").await;
    desk.draft_is("read this now").await;
    erases(&desk, " now");
    enters(&desk);
    desk.until("a turn", |desk| desk.host.took() == ["read this"])
        .await;
    assert_eq!(asked(&session), ["take queue_1", "send queue_1"]);
}

#[tokio::test(start_paused = true)]
async fn everything_that_waits_is_dropped_at_once() {
    let (desk, session) = over(vec!["left over".into()]).await;
    desk.sends("start");
    desk.until("a turn", |_| *session.turn.borrow()).await;
    queues(&desk, "one");
    desk.sends("use tabs");
    queues(&desk, "two");
    waits(&desk, &session, &["one", "two"]).await;
    desk.writes("a draft");
    clears(&desk);
    waits(&desk, &session, &[]).await;
    unsent(&desk, &[]).await;
    settles(&desk).await;
    assert_eq!(
        said(&desk),
        ["3 messages were dropped; Up brings them back from input history"]
    );
    let recalls = recalls(&desk);
    assert_eq!(recalls[recalls.len() - 3..], ["left over", "one", "two"]);
    assert_eq!(desk.shared.app().queue.steering(), ["use tabs"]);
    desk.draft_is("a draft").await;
    assert!(desk.shared.app().status.busy(), "the turn goes on");
}

#[tokio::test(start_paused = true)]
async fn the_message_that_is_open_is_not_dropped_with_the_others() {
    let (desk, session) = busy(&["one", "two", "three"]).await;
    edits_first(&desk);
    desk.draft_is("one").await;
    clears(&desk);
    waits(&desk, &session, &[]).await;
    desk.draft_is("one").await;
    enters(&desk);
    waits(&desk, &session, &["one"]).await;

    let (desk, session) = over(vec!["left over".into(), "then this".into()]).await;
    edits_first(&desk);
    desk.draft_is("left over").await;
    clears(&desk);
    desk.until("one dropped", |_| asked(&session) == ["drop queue_2"])
        .await;
    escapes(&desk);
    unsent(&desk, &["left over"]).await;
}

/// Only what this terminal dropped is counted.
#[tokio::test(start_paused = true)]
async fn messages_that_somebody_else_was_faster_with_are_not_counted_as_dropped() {
    let (desk, session) = busy(&["one", "two"]).await;
    session.sits_on("drop queue_1");
    clears(&desk);
    desk.until("the call", |_| asked(&session) == ["drop queue_1"])
        .await;
    session.loses("queue_1");
    session.answers("drop queue_1", Ok(()));
    desk.until("a word of it", |desk| {
        said(desk) == ["1 message was dropped; Up brings it back from input history"]
    })
    .await;

    // None is left to drop when all are gone.
    let (desk, session) = busy(&["one"]).await;
    session.sits_on("drop queue_1");
    clears(&desk);
    desk.until("the call", |_| asked(&session) == ["drop queue_1"])
        .await;
    session.loses("queue_1");
    session.answers("drop queue_1", Ok(()));
    desk.until("a word of it", |desk| {
        said(desk) == ["That message is not waiting any more: it was sent or dropped"]
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_message_that_cannot_be_dropped_says_why_and_stays() {
    let (desk, session) = busy(&["one", "two"]).await;
    session.sits_on("drop queue_1");
    session.answers(
        "drop queue_1",
        Err(Error::Other("the log is full".to_owned())),
    );
    clears(&desk);
    waits(&desk, &session, &["one"]).await;
    desk.shows("the log is full").await;
    desk.shows("1 message was dropped").await;
    assert_eq!(recalls(&desk).last().map(String::as_str), Some("two"));
}

/// A line that shows and is not in the list has nothing to be taken by.
#[tokio::test(start_paused = true)]
async fn a_line_the_session_never_lists_is_said_to_be_on_its_way() {
    let (desk, session) = busy(&[]).await;
    session.sits_on("two");
    queues(&desk, "two");
    edits_last(&desk);
    desk.until("a word of it", |desk| {
        said(desk) == ["The session has not taken that message yet"]
    })
    .await;
    desk.draft_is("").await;
    // It is there to be taken once the session has it.
    session.answers("two", Ok(()));
    waits(&desk, &session, &["two"]).await;
    edits_last(&desk);
    desk.draft_is("two").await;
}

/// Another session is open by the time this one gives the message up.
#[tokio::test(start_paused = true)]
async fn a_message_that_is_taken_too_late_is_kept_to_recall() {
    let (desk, session) = over(vec!["left over".into()]).await;
    session.sits_on("take queue_1");
    edits_first(&desk);
    desk.draft_is("left over").await;
    desk.sends(" now");
    desk.until("the call", |_| asked(&session) == ["take queue_1"])
        .await;
    escapes(&desk);
    let (other, mut queue) = (FakeTree::of([]), FakeQueue::default());
    queue.left("another".into());
    *other.queue.lock().expect("not poisoned") = Some(queue);
    *desk.host.other.lock().expect("not poisoned") = Some(other);
    desk.host.open.comes_to(Ok(()));
    desk.sends("/new");
    unsent(&desk, &["another"]).await;
    // Should the surface end before the answer.
    assert!(recalls(&desk).contains(&"left over".to_owned()));
    session.answers("take queue_1", Ok(()));
    let why = "1 message was not sent because another session is open; it is in input history";
    desk.until("a word of it", |desk| said(desk) == [why]).await;
    assert_eq!(recalls(&desk), ["left over"]);
    desk.draft_is("").await;
}

/// A command that sends a turn has it go where the message was.
#[tokio::test(start_paused = true)]
async fn a_message_changed_to_a_skill_sends_it_to_the_same_place() {
    let (desk, session) = busy(&["one", "two"]).await;
    reviews(&desk);
    edits_first(&desk);
    desk.draft_is("one").await;
    erases(&desk, "one");
    desk.sends("/review it ");
    desk.until("the turn", |_| {
        session.waiting() == ["the review skill", "two"]
    })
    .await;
    desk.draft_is("").await;
}

#[tokio::test(start_paused = true)]
async fn the_keys_do_nothing_when_nothing_waits() {
    let (desk, session) = over(Vec::new()).await;
    desk.writes("first\nsecond");
    edits_first(&desk);
    edits_last(&desk);
    clears(&desk);
    settles(&desk).await;
    let app = desk.shared.app();
    assert_eq!(
        app.input.cursor(),
        app.input.text().len(),
        "no cursor moved"
    );
    drop(app);
    assert_eq!(said(&desk), [""; 0]);
    assert_eq!(asked(&session), [""; 0]);
}

/// The message has no session to go back to, so its words are the person's to recall.
#[tokio::test(start_paused = true)]
async fn a_message_that_is_open_when_the_surface_is_ended_is_kept_to_recall() {
    let (desk, _) = busy(&["one"]).await;
    let shared = Arc::clone(&desk.shared);
    desk.writes("a draft");
    edits_first(&desk);
    desk.draft_is("one").await;
    desk.writes(" more");
    desk.draft_is("one more").await;
    desk.signals.raise();
    desk.ends().await.expect("it ends");
    let app = shared.app();
    assert_eq!(
        app.history.entries().last().map(String::as_str),
        Some("one more")
    );
    assert_eq!(app.input.text(), "a draft");
}

/// It may be in the session no more, and nobody is left whom it could be opened for.
#[tokio::test(start_paused = true)]
async fn a_message_that_is_on_its_way_when_the_surface_ends_is_kept_to_recall() {
    for answered in [false, true] {
        let (desk, session) = busy(&["one", "two"]).await;
        session.sits_on("take queue_1");
        let shared = Arc::clone(&desk.shared);
        desk.writes("a draft");
        edits_first(&desk);
        desk.until("the call", |_| asked(&session) == ["take queue_1"])
            .await;
        desk.signals.raise();
        if answered {
            session.answers("take queue_1", Ok(()));
        }
        desk.ends().await.expect("it ends");
        let app = shared.app();
        let newest = app.history.entries().last();
        assert_eq!(newest.map(String::as_str), Some("one"), "{answered}");
        assert_eq!(app.input.text(), "a draft");
    }

    // What it was changed to is what the person comes back for.
    let (desk, session) = over(vec!["left over".into()]).await;
    session.sits_on("take queue_1");
    let shared = Arc::clone(&desk.shared);
    edits_first(&desk);
    desk.draft_is("left over").await;
    desk.sends(" and more");
    desk.until("the call", |_| asked(&session) == ["take queue_1"])
        .await;
    desk.signals.raise();
    desk.ends().await.expect("it ends");
    assert_eq!(
        shared.app().history.entries(),
        ["left over", "left over and more"]
    );
}

/// What the session says to every message that waits for the provider's key once it is
/// interrupted.
fn interrupted() -> Error {
    Error::Other("the message was not sent: the session was interrupted".to_owned())
}

/// A surface whose session holds `calls`, which is how it waits for the provider's key.
async fn waiting_for_the_key(calls: &[&str]) -> (Desk, Arc<FakeTree>) {
    let (desk, session) = over(Vec::new()).await;
    for call in calls {
        session.sits_on(call);
    }
    (desk, session)
}

/// The same after `first` was sent, whose own turn waits for the key. `listed` is whether the
/// session lists it meanwhile, as one in another process does.
async fn opening_a_turn(first: &str, listed: bool, calls: &[&str]) -> (Desk, Arc<FakeTree>) {
    let (desk, session) = waiting_for_the_key(calls).await;
    session.needs_a_key.store(true, Ordering::SeqCst);
    session.lists_all.store(listed, Ordering::SeqCst);
    desk.sends(first);
    // What is typed while the session is still being placed is held.
    desk.until("a turn", |desk| {
        *session.turn.borrow() && !desk.shared.app().running
    })
    .await;
    (desk, session)
}

/// Wait until the session was asked for each of `calls`, which it does not answer yet.
async fn hears(desk: &Desk, session: &FakeTree, calls: &[&str]) {
    let heard = |call: &&str| session.heard().contains(&(*call).to_owned());
    desk.until("the calls", |desk| {
        calls.iter().all(heard) && !desk.shared.app().running
    })
    .await;
}

async fn stops(desk: &Desk, session: &FakeTree) {
    escapes(desk);
    desk.until("an interrupt", |_| {
        session.heard().contains(&"interrupt".to_owned())
    })
    .await;
}

/// The first has a turn, the second is for that turn, and the third waits behind it. The
/// answers and the end of the turn come in any order.
#[tokio::test(start_paused = true)]
async fn an_interrupt_gives_back_every_line_in_the_order_it_was_typed() {
    let calls = ["steer two", "three"];
    for listed in [false, true] {
        for answers_first in [false, true] {
            let (desk, session) = opening_a_turn("one", listed, &calls).await;
            session.sits_on("interrupt");
            desk.sends("two");
            queues(&desk, "three");
            hears(&desk, &session, &calls).await;
            stops(&desk, &session).await;
            let refuses = || {
                for call in ["three", "steer two"] {
                    session.answers(call, Err(interrupted()));
                }
            };
            if answers_first {
                refuses();
                a_millisecond().await;
            }
            session.answers("interrupt", Ok(()));
            if !answers_first {
                a_millisecond().await;
                refuses();
            }
            desk.draft_is("one\ntwo\nthree").await;
            desk.until("at rest", |desk| !desk.shared.app().status.busy())
                .await;
            settles(&desk).await;
            assert_eq!(
                said(&desk),
                ["3 messages were not sent because you asked to stop; they are back in the prompt"],
                "listed {listed}, answers first {answers_first}"
            );
            assert!(desk.shared.app().queue.queued().is_empty());
        }
    }
}

/// A key that arrives in time makes it a message like any other.
#[tokio::test(start_paused = true)]
async fn a_message_that_was_read_before_the_interrupt_does_not_come_back() {
    for listed in [false, true] {
        let (desk, session) = opening_a_turn("one", listed, &[]).await;
        session.begins();
        desk.shows("◆ one").await;
        stops(&desk, &session).await;
        session.finish_turn(TurnReason::Interrupted);
        desk.until("at rest", |desk| !desk.shared.app().status.busy())
            .await;
        settles(&desk).await;
        desk.draft_is("").await;
        assert_eq!(said(&desk), [""; 0]);
    }
}

fn warns(session: &FakeTree, code: &str, message: &str) {
    session.commit(CommittedPayload::Warning {
        code: code.to_owned(),
        message: message.to_owned(),
        hint: None,
    });
}

/// The reason is on the screen by then, and what waits behind the message is read next.
#[tokio::test(start_paused = true)]
async fn a_message_that_a_hook_refuses_comes_back_by_itself() {
    let plugin = || StoppedBy::new("guard".to_owned(), "no secrets in a prompt".to_owned());
    for (stopped_by, reason) in [
        // It stops the turn.
        (
            Some(plugin()),
            "guard stopped the turn: no secrets in a prompt",
        ),
        // It blocks the message, which is a warning of its own.
        (
            None,
            "the prompt was blocked by guard: no secrets in a prompt",
        ),
    ] {
        for listed in [false, true] {
            let (desk, session) = opening_a_turn("my key is 1234", listed, &[]).await;
            queues(&desk, "behind");
            desk.writes("a draft");
            desk.draft_is("a draft").await;
            if stopped_by.is_none() {
                warns(&session, "user_message_blocked", reason);
            }
            session.ends_unread(TurnReason::Stopped, stopped_by.clone());
            desk.draft_is("my key is 1234\na draft").await;
            settles(&desk).await;
            assert_eq!(
                said(&desk),
                [
                    reason,
                    "1 message was not sent because the turn was stopped; it is back in the prompt",
                ],
                "listed {listed}"
            );
            assert_eq!(session.waiting(), ["behind"]);
        }
    }
}

/// A line that names a skill went up as it was sent. It stays there marked as failed when the
/// skill is why it was not read, and comes back when that was something else.
#[tokio::test(start_paused = true)]
async fn a_line_that_names_a_skill_is_never_in_two_places() {
    let line = "follow /review here";
    for loads in [false, true] {
        let desk = Desk::new();
        reviews(&desk);
        let session = Arc::clone(desk.host.session());
        *session.queue.lock().expect("not poisoned") = Some(FakeQueue::default());
        session.needs_a_key.store(true, Ordering::SeqCst);
        desk.host.goes_on();
        desk.ready().await;
        desk.sends(line);
        desk.until("a turn", |_| *session.turn.borrow()).await;
        if !loads {
            warns(&session, "skill_not_loaded", "the skill could not be read");
        }
        session.ends_unread(TurnReason::Stopped, None);
        desk.until("at rest", |desk| !desk.shared.app().status.busy())
            .await;
        settles(&desk).await;
        let app = desk.shared.app();
        let lines = app.blocks.iter().filter_map(|block| match block {
            Block::User { text, ran, .. } => Some((text.as_str(), *ran)),
            _ => None,
        });
        let shown: Vec<_> = lines.collect();
        match loads {
            true => assert_eq!((app.input.text(), &*shown), (line, &[][..])),
            false => assert_eq!((app.input.text(), &*shown), ("", &[(line, false)][..])),
        }
    }
}

/// Their own terminal gives it back to them.
#[tokio::test(start_paused = true)]
async fn a_message_of_another_terminal_is_not_put_into_this_prompt() {
    let (desk, session) = over(Vec::new()).await;
    session.needs_a_key.store(true, Ordering::SeqCst);
    session.lists_all.store(true, Ordering::SeqCst);
    session.accepts("theirs".into());
    waits(&desk, &session, &["theirs"]).await;
    stops(&desk, &session).await;
    desk.until("at rest", |desk| !desk.shared.app().status.busy())
        .await;
    settles(&desk).await;
    desk.draft_is("").await;
    assert_eq!(said(&desk), [""; 0]);
    assert!(session.waiting().is_empty());
}

/// Nobody here asked for it, and the session has no error to say either.
#[tokio::test(start_paused = true)]
async fn a_message_that_another_terminal_stops_comes_back_with_the_reason() {
    let (desk, session) = opening_a_turn("mine", true, &[]).await;
    session.ends_unread(TurnReason::Interrupted, None);
    desk.draft_is("mine").await;
    settles(&desk).await;
    assert_eq!(
        said(&desk),
        ["1 message was not sent because the turn was cancelled; it is back in the prompt"]
    );
}

/// A message that was put back has gone from the queue, so it is as new as one just typed.
#[tokio::test(start_paused = true)]
async fn a_message_that_was_put_back_and_stopped_comes_back() {
    let (desk, session) = busy(&["one"]).await;
    session.needs_a_key.store(true, Ordering::SeqCst);
    edits_last(&desk);
    desk.draft_is("one").await;
    session.finish_turn(TurnReason::Completed);
    desk.until("at rest", |desk| !desk.shared.app().status.busy())
        .await;
    enters(&desk);
    desk.until("a turn", |_| *session.turn.borrow()).await;
    stops(&desk, &session).await;
    desk.draft_is("one").await;
    settles(&desk).await;
    assert_eq!(
        said(&desk),
        ["1 message was not sent because you asked to stop; it is back in the prompt"]
    );
}

/// Nobody here asked for it, so the reason is said, and once.
#[tokio::test(start_paused = true)]
async fn lines_that_are_refused_come_back_with_the_reason() {
    let (desk, session) = waiting_for_the_key(&["one", "steer two"]).await;
    desk.sends("one");
    hears(&desk, &session, &["one"]).await;
    desk.sends("two");
    hears(&desk, &session, &["one", "steer two"]).await;
    desk.writes("a draft");
    desk.draft_is("a draft").await;
    for call in ["steer two", "one"] {
        session.answers(call, Err(Error::Other("no key was found".to_owned())));
    }
    desk.draft_is("one\ntwo\na draft").await;
    settles(&desk).await;
    assert_eq!(
        said(&desk),
        [
            "no key was found",
            "2 messages were not sent because of the error above; they are back in the prompt",
        ]
    );
}

/// The one that is not answered for does not keep the others.
#[tokio::test(start_paused = true)]
async fn a_line_that_was_refused_waits_only_a_moment_for_the_others() {
    let (desk, session) = waiting_for_the_key(&["one", "steer two", "steer three"]).await;
    desk.sends("one");
    hears(&desk, &session, &["one"]).await;
    desk.sends("two");
    desk.sends("three");
    hears(&desk, &session, &["one", "steer two", "steer three"]).await;
    session.answers("steer three", Ok(()));
    session.answers("steer two", Err(Error::Other("no more room".to_owned())));
    desk.draft_is("two").await;
    assert_eq!(
        said(&desk),
        [
            "no more room",
            "1 message was not sent because of the error above; it is back in the prompt",
        ]
    );
    session.answers("one", Ok(()));
    settles(&desk).await;
    desk.draft_is("two").await;
    assert_eq!(said(&desk).len(), 2);
    assert!(desk.host.took().contains(&"one".to_owned()));
}

/// The line that ran the command comes back and not the words it sent, and a line that names
/// a skill does not stand in the transcript as if it had been sent.
#[tokio::test(start_paused = true)]
async fn a_refused_line_comes_back_as_it_was_typed() {
    let (desk, session) = waiting_for_the_key(&["the review skill"]).await;
    reviews(&desk);
    desk.sends("/review it ");
    hears(&desk, &session, &["the review skill"]).await;
    stops(&desk, &session).await;
    session.answers("the review skill", Err(interrupted()));
    desk.draft_is("/review it ").await;
    assert_eq!(
        said(&desk),
        ["1 command was not run because you asked to stop; it is back in the prompt"]
    );
    let went_well = |block: &Block| matches!(block, Block::User { ran: true, .. });
    assert!(!desk.shared.app().blocks.iter().any(went_well));

    let line = "follow /review here";
    let (desk, session) = waiting_for_the_key(&[line]).await;
    reviews(&desk);
    desk.sends(line);
    hears(&desk, &session, &[line]).await;
    stops(&desk, &session).await;
    session.answers(line, Err(interrupted()));
    desk.draft_is(line).await;
    let app = desk.shared.app();
    let echoed = |block: &Block| matches!(block, Block::User { .. });
    assert!(!app.blocks.iter().any(echoed));
}

/// Its place in the dock is its own word for it.
#[tokio::test(start_paused = true)]
async fn an_unsent_message_that_is_interrupted_is_not_sent_again() {
    let (desk, session) = over(vec!["left over".into()]).await;
    session.sits_on("send queue_1");
    edits_first(&desk);
    desk.draft_is("left over").await;
    enters(&desk);
    desk.until("the call", |_| asked(&session) == ["send queue_1"])
        .await;
    unsent(&desk, &[]).await;
    stops(&desk, &session).await;
    session.answers("send queue_1", Err(interrupted()));
    unsent(&desk, &["left over"]).await;
    desk.until("at rest", |desk| !desk.shared.app().status.busy())
        .await;
    settles(&desk).await;
    assert_eq!(said(&desk), [""; 0]);
    desk.draft_is("").await;
}

/// Its first message has no turn before the key is there when the session is in another
/// process, and then there is no end of one to wait for.
#[tokio::test(start_paused = true)]
async fn a_line_that_came_back_can_be_sent_again_at_once() {
    let (desk, session) = waiting_for_the_key(&["one"]).await;
    *session.unsaid.lock().expect("not poisoned") = Some("no turn to report".to_owned());
    desk.sends("one");
    hears(&desk, &session, &["one"]).await;
    stops(&desk, &session).await;
    session.answers("one", Err(interrupted()));
    desk.draft_is("one").await;
    desk.sends(" again");
    desk.until("the message", |desk| desk.host.took() == ["one again"])
        .await;
    settles(&desk).await;
    assert_eq!(
        said(&desk),
        ["1 message was not sent because you asked to stop; it is back in the prompt"]
    );
}

/// A message `says` with one file that is in the way of nothing.
fn with_a_file(says: &str) -> Input {
    Input::new(says).with_attachments(vec![Attachment::new("plan.pdf", vec![1])])
}

/// They are no part of its words, so the field says that it holds them, and they go with what
/// is sent from it next.
#[tokio::test(start_paused = true)]
async fn a_message_that_is_refused_after_all_comes_back_with_its_files() {
    let (desk, session) = over(vec![with_a_file("read this")]).await;
    session.sits_on("read this now");
    desk.writes("a draft");
    edits_first(&desk);
    desk.draft_is("read this").await;
    desk.sends(" now");
    hears(&desk, &session, &["read this now"]).await;
    stops(&desk, &session).await;
    session.answers("read this now", Err(interrupted()));
    desk.draft_is("read this now\na draft").await;
    desk.shows("╭─ Message with 1 file ─").await;
    assert_eq!(
        said(&desk),
        ["1 message was not sent because you asked to stop; it is back in the prompt"]
    );

    desk.sends(" of mine");
    desk.until("the message", |desk| {
        desk.host.took() == ["read this now\na draft of mine"]
    })
    .await;
    assert_eq!(*session.files.lock().expect("not poisoned"), ["plan.pdf"]);
    desk.until("an empty field", |desk| !desk.screen().contains("1 file"))
        .await;
}

/// The session has them and not this terminal, which asked for the message by its name. One
/// that is gone without a word is taken for sent.
#[tokio::test(start_paused = true)]
async fn a_message_that_was_sent_by_its_name_comes_back_without_its_files() {
    let (desk, session) = over(vec![with_a_file("read this")]).await;
    session.needs_a_key.store(true, Ordering::SeqCst);
    edits_first(&desk);
    desk.draft_is("read this").await;
    enters(&desk);
    desk.until("a turn", |_| *session.turn.borrow()).await;
    stops(&desk, &session).await;
    desk.draft_is("read this").await;
    desk.shows("The files that went with a message did not come back with it")
        .await;
    assert!(!desk.screen().contains("1 file"), "{}", desk.screen());
}

/// What a refused line leaves behind it is no other line's reason.
#[tokio::test(start_paused = true)]
async fn lines_that_wait_behind_a_refused_one_come_back_with_it() {
    // Whether it is refused in the answer to its call or by the end of its turn.
    for accepted in [false, true] {
        let (desk, session) = waiting_for_the_key(&["one"]).await;
        session.needs_a_key.store(true, Ordering::SeqCst);
        // As they are when both were typed before the session was open.
        for line in ["one", "held"] {
            let line = Line::plain(line.to_owned());
            desk.shared.app().waiting.push(line);
        }
        hears(&desk, &session, &["one"]).await;
        if accepted {
            session.answers("one", Ok(()));
            desk.until("a turn", |desk| desk.host.took() == ["one"])
                .await;
        }
        stops(&desk, &session).await;
        session.answers("one", Err(interrupted()));
        desk.draft_is("one\nheld").await;
        settles(&desk).await;
        assert_eq!(
            said(&desk),
            ["2 messages were not sent because you asked to stop; they are back in the prompt"],
            "accepted {accepted}"
        );
    }
}

/// Quitting does not wait for the others, and the line is in the history for the next time.
#[tokio::test(start_paused = true)]
async fn a_refused_line_is_not_lost_when_the_surface_ends() {
    let (desk, session) = waiting_for_the_key(&["one", "steer two"]).await;
    let shared = Arc::clone(&desk.shared);
    desk.sends("one");
    hears(&desk, &session, &["one"]).await;
    desk.sends("two");
    hears(&desk, &session, &["one", "steer two"]).await;
    session.answers("steer two", Err(Error::Other("no more room".to_owned())));
    a_millisecond().await;
    assert!(desk.shared.app().input.is_empty(), "it waits for the other");
    desk.signals.raise();
    desk.ends().await.ok();
    let recalls = shared.app().history.entries().to_vec();
    assert_eq!(recalls, ["one", "two"]);
}

/// A person who stopped one message has not stopped the next.
#[tokio::test(start_paused = true)]
async fn an_interrupt_that_came_too_late_explains_nothing_after_it() {
    let (desk, session) = waiting_for_the_key(&["one", "two"]).await;
    desk.sends("one");
    hears(&desk, &session, &["one"]).await;
    stops(&desk, &session).await;
    session.answers("one", Ok(()));
    desk.until("at rest", |desk| !desk.shared.app().status.busy())
        .await;
    desk.sends("two");
    hears(&desk, &session, &["two"]).await;
    session.answers("two", Err(Error::Other("no key was found".to_owned())));
    desk.draft_is("two").await;
    assert_eq!(
        said(&desk),
        [
            "no key was found",
            "1 message was not sent because of the error above; it is back in the prompt",
        ]
    );
}

/// The answers that are still owed are not heard once another session is up.
#[tokio::test(start_paused = true)]
async fn a_refused_line_goes_along_to_another_session() {
    let mut session: Arc<dyn SessionHandle> = Taking::named("original");
    let mut attended = attended(&mut session, Signals::none());
    let shared = Arc::clone(&attended.shared);
    let refused = {
        let mut app = shared.app();
        app.sent(&"one".into());
        app.sent(&"two".into())
    };
    attended.refuse(refused, &Error::Other("no more room".to_owned()), "again");
    assert!(shared.app().input.is_empty(), "it waits for the other");
    let stream = Box::pin(futures::stream::pending());
    attended.shows(Taking::named("next"), app(), stream);
    assert_eq!(shared.app().input.text(), "two");
}
