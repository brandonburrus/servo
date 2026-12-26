use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use servo_agent_sdk::{EditingMode, QueuedInput, TurnId, UnsentInput, Withdrawal};
use tokio::sync::oneshot;

use super::*;
use crate::app::{Block, NoteKind, Status};
use crate::history::History;
use crate::menu::Candidate;

fn app() -> App {
    App::new("a/model".to_owned(), History::at(None))
}

/// A message the session lists as `id`.
fn waits(id: &str, text: &str) -> QueuedInput {
    QueuedInput::new(QueueId::new(id), TurnId::new(id), text)
}

fn left(id: &str, text: &str) -> UnsentInput {
    UnsentInput::new(QueueId::new(id), text)
}

/// An app with a turn running, what is queued behind it, and what was never sent.
fn over(queued: &[&str], unsent: &[&str]) -> App {
    let mut app = app();
    app.status = Status::Thinking;
    let queued = queued.iter().map(|text| waits(text, text));
    let unsent = unsent.iter().map(|text| left(text, text));
    app.queue.listed(queued.collect());
    app.queue.left_unsent(unsent.collect());
    app
}

/// Open the message at `end`, as the loop does once the session gave it up.
fn opens(app: &mut App, end: End) {
    let found = app.next_to_open(end).expect("one to open");
    match found.unsent {
        true => app.open_left(found),
        false => {
            let input = Input::new(found.text.clone()).with_expand(found.expand.clone());
            app.queue.withdrawn(&found.id, Withdrawal::Taken);
            app.open_queued(&found, input, end);
        }
    }
}

fn types(app: &mut App, text: &str) {
    for c in text.chars() {
        app.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
}

fn enters(app: &mut App) -> Action {
    app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
}

/// A command asks for a line.
fn asks(app: &mut App) -> oneshot::Receiver<String> {
    let (heard, answer) = oneshot::channel();
    let aside = Box::default();
    app.show_modal(Shown::Ask { aside, heard });
    app.modal.as_mut().expect("it asks").standing.stand();
    answer
}

fn next(app: &App, end: End) -> Option<String> {
    app.next_to_open(end).map(|found| found.text)
}

fn feedback(app: &App) -> Vec<String> {
    let blocks = app.blocks.iter().filter_map(|block| match block {
        Block::Note {
            kind: NoteKind::Feedback,
            text,
        } => Some(text.clone()),
        _ => None,
    });
    blocks.collect()
}

fn warnings(app: &App) -> Vec<String> {
    let blocks = app.blocks.iter().filter_map(|block| match block {
        Block::Warning { message, .. } => Some(message.clone()),
        _ => None,
    });
    blocks.collect()
}

/// A message says where its names are, and nothing else in it was typed as one.
#[test]
fn only_the_names_of_a_message_are_read_as_typed() {
    let found = |text: &str, expand: Vec<std::ops::Range<usize>>| Found {
        id: QueueId::new("queue_1"),
        text: text.to_owned(),
        expand,
        line: None,
        files: 0,
        unsent: false,
    };
    let name = 5..10;
    let draft = found("read @a.rs and @b", vec![name.clone()]).typed();
    assert_eq!(draft.pasted, [0..5, 10..17]);
    assert_eq!(mention::names(&draft, &[]), std::slice::from_ref(&name));

    let draft = found("/usr/bin is a path", Vec::new()).typed();
    assert!(
        !Line {
            draft,
            alternate: false
        }
        .is_command()
    );
    let whole = 0..5;
    let draft = found("@a.rs", vec![whole]).typed();
    assert!(draft.pasted.is_empty());

    let ran = Found {
        line: Some("/review the parser".to_owned()),
        ..found("a long text", Vec::new())
    };
    let draft = ran.typed();
    assert_eq!(draft.text, "/review the parser");
    assert!(
        Line {
            draft,
            alternate: false
        }
        .is_command()
    );
}

/// The list would take the `Enter`, and nobody is writing the name it is over.
#[test]
fn no_list_opens_over_a_message_that_ends_in_a_name() {
    let mut app = app();
    app.status = Status::Thinking;
    app.candidates = vec![Candidate {
        name: "review-all".to_owned(),
        ..Candidate::default()
    }];
    let words = "<skill name=\"review\">\nRead every line.\n</skill>";
    app.queue.listed(vec![waits("queue_1", words)]);
    opens(&mut app, End::First);
    assert_eq!(app.input.text(), "/review");
    assert!(app.list().is_none());
    // It opens again for what is typed.
    types(&mut app, "-");
    assert!(app.list().is_some());
}

#[test]
fn the_unsent_messages_are_before_the_queued_ones() {
    let mut app = over(&["one", "two"], &["old", "older"]);
    assert_eq!(next(&app, End::First).as_deref(), Some("old"));
    assert_eq!(next(&app, End::Last).as_deref(), Some("two"));
    opens(&mut app, End::First);
    assert_eq!(next(&app, End::First), None, "it is the one that is open");

    // From a queued one that is open the first key goes on to the unsent ones.
    let mut app = over(&["one"], &["old"]);
    opens(&mut app, End::Last);
    assert_eq!(next(&app, End::Last), None);
    assert_eq!(next(&app, End::First).as_deref(), Some("old"));

    let app = over(&[], &["old", "older"]);
    assert_eq!(next(&app, End::Last).as_deref(), Some("older"));
    let app = over(&[], &[]);
    assert_eq!(
        (next(&app, End::First), next(&app, End::Last)),
        (None, None)
    );
}

/// What was typed over a message goes on in its place, whatever kind of line it is.
#[test]
fn a_message_changed_to_a_command_runs_it_where_the_message_was() {
    let mut app = over(&["one", "two"], &[]);
    opens(&mut app, End::First);
    app.input.clear();
    types(&mut app, "/review it ");
    let action = enters(&mut app);
    assert_eq!(action, Action::Slash("/review it ".to_owned()));
    assert!(app.front && app.open_message().is_none());
    assert!(app.input.is_empty());
    assert_eq!(
        app.history.entries().last().map(String::as_str),
        Some("one")
    );

    // The next line has no place of its own.
    types(&mut app, "then this");
    enters(&mut app);
    assert!(!app.front);

    let mut app = over(&["one", "two"], &[]);
    opens(&mut app, End::Last);
    app.input.clear();
    types(&mut app, "/review it ");
    enters(&mut app);
    assert!(!app.front, "the last one is behind the rest already");
}

#[test]
fn a_command_that_cannot_run_yet_leaves_the_message_open() {
    let mut app = over(&["one"], &[]);
    types(&mut app, "a draft");
    opens(&mut app, End::First);
    app.input.clear();
    types(&mut app, "!make");
    assert_eq!(enters(&mut app), Action::None);
    assert_eq!(warnings(&app), ["A turn is running"]);
    assert!(app.open_message().is_some());
    assert_eq!(app.input.text(), "!make");
    assert!(matches!(
        app.leave_edit(),
        Action::Queue(Ask::PutBack { .. })
    ));
    assert_eq!(app.input.text(), "a draft");
}

/// What runs is what was read, as it is for a new line.
#[test]
fn a_pasted_block_in_a_changed_message_is_shown_before_it_runs() {
    let mut app = over(&["one"], &[]);
    opens(&mut app, End::First);
    app.status = Status::Idle;
    app.input.clear();
    types(&mut app, "!wc ");
    app.paste(&"line\n".repeat(20));
    assert_eq!(enters(&mut app), Action::None);
    assert!(app.open_message().is_some());
    assert!(app.input.held().is_empty());
    assert!(matches!(enters(&mut app), Action::Shell(_)));
}

/// It could put another session up, which has no place for the message.
#[test]
fn no_message_is_opened_or_sent_while_a_command_runs() {
    let mut app = over(&["one", "two"], &["old"]);
    opens(&mut app, End::Last);
    app.running = true;
    for ask in [Ask::Edit(End::First), Ask::Edit(End::Last)] {
        assert_eq!(app.ask_queue(ask), Action::None);
    }
    assert_eq!(enters(&mut app), Action::None);
    assert_eq!(warnings(&app), ["A command is running"; 3]);
    assert_eq!(app.input.text(), "two");
    // Dropping them is always done, and so is putting back what is open.
    assert_eq!(app.ask_queue(Ask::Clear), Action::Queue(Ask::Clear));
    assert!(matches!(
        app.leave_edit(),
        Action::Queue(Ask::PutBack { .. })
    ));
}

/// A line that comes back is no part of the message that is open.
#[test]
fn what_comes_back_to_the_prompt_goes_to_the_draft() {
    let mut app = over(&["one"], &[]);
    opens(&mut app, End::First);
    types(&mut app, " more");
    app.waiting.push(Line::plain("held".to_owned()));
    app.give_back_because(None, "the turn failed");
    assert_eq!(app.input.text(), "one more");
    assert!(app.open_message().is_some());
    app.leave_edit();
    assert_eq!(app.input.text(), "held");
}

/// An answer is written in the field too, and the keys are then its own.
#[test]
fn a_command_that_asks_has_the_field_to_itself() {
    let mut app = over(&["one", "two"], &[]);
    types(&mut app, "a draft");
    opens(&mut app, End::First);
    let mut heard = asks(&mut app);
    assert_eq!(app.open_message(), None);
    assert_eq!(app.ask_queue(Ask::Edit(End::Last)), Action::None);
    types(&mut app, "8080");
    enters(&mut app);
    assert_eq!(heard.try_recv().expect("an answer"), "8080");
    assert_eq!(app.input.text(), "one");
    assert!(app.open_message().is_some());

    // One that comes meanwhile opens beneath it.
    let mut app = over(&["one"], &[]);
    let _heard = asks(&mut app);
    types(&mut app, "80");
    opens(&mut app, End::First);
    assert_eq!(app.input.text(), "80");
}

#[test]
fn a_message_that_is_open_when_another_session_opens_is_kept_to_recall() {
    let mut from = over(&["one"], &[]);
    types(&mut from, "a draft");
    opens(&mut from, End::First);
    types(&mut from, " more");
    let mut app = app();
    app.take_over(&mut from);
    assert_eq!(app.input.text(), "a draft");
    assert_eq!(
        app.history.entries().last().map(String::as_str),
        Some("one more")
    );
    assert_eq!(
        feedback(&app),
        ["1 message was not sent because another session is open; it is in input history"]
    );

    // One that was never sent is still in the session it was opened from.
    let mut from = over(&[], &["old"]);
    opens(&mut from, End::First);
    let mut app = self::app();
    app.take_over(&mut from);
    assert!(app.input.is_empty() && feedback(&app).is_empty());
}

/// The person took it to send it, and then changed their mind before the session answered.
#[test]
fn a_message_that_was_let_go_while_it_was_taken_is_kept_to_recall() {
    let mut app = over(&[], &["old"]);
    assert!(!app.taken_to_send("old".into()));
    assert_eq!(app.history.entries(), ["old"]);
    assert_eq!(
        feedback(&app),
        ["1 message was not sent; it is in input history"]
    );
}

/// There are no words to bring back of one that was only files.
#[test]
fn dropping_says_where_the_words_went() {
    let mut app = app();
    app.dropped(&["one".to_owned(), "two".to_owned()]);
    app.dropped(&[String::new()]);
    types(&mut app, "x");
    app.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    app.dropped(&["three".to_owned()]);
    assert_eq!(
        feedback(&app),
        [
            "2 messages were dropped; Up brings them back from input history",
            "1 message was dropped",
            "1 message was dropped; it is in input history",
        ]
    );
}

/// The keys are the ones the person has.
#[test]
fn the_offer_to_drop_names_the_keys_that_do_it() {
    let mut app = over(&[], &["old"]);
    let mut keys = crate::keymap::Keymap::default_keys();
    keys[KeyAction::Submit as usize] = vec![crate::keymap::Key::parse("ctrl+s").expect("a key")];
    app.keymap = std::sync::Arc::new(crate::keymap::Keymap::from_keys(keys));
    let hint = |app: &App| match app.blocks.last() {
        Some(Block::Failure { hint, .. }) => hint.clone(),
        _ => panic!("nothing was reported"),
    };
    let found = app.next_to_open(End::First).expect("one to open");
    app.offer_to_drop(found.clone(), "its file is gone".to_owned());
    assert_eq!(hint(&app), "Ctrl+S drops the message, Esc keeps it");
    assert!(app.open_message().is_some_and(|open| open.emptied));
    app.leave_edit();

    let mut keys = crate::keymap::Keymap::default_keys();
    keys[KeyAction::Submit as usize] = Vec::new();
    app.keymap = std::sync::Arc::new(crate::keymap::Keymap::from_keys(keys));
    app.offer_to_drop(found, "its file is gone".to_owned());
    assert_eq!(hint(&app), "send the prompt empty to drop the message");
}

fn presses(app: &mut App, code: KeyCode) -> Action {
    app.key(KeyEvent::new(code, KeyModifiers::NONE))
}

/// [`over`], with vim editing on.
fn over_vim(queued: &[&str]) -> App {
    let mut app = over(queued, &[]);
    app.edit_as(EditingMode::Vim);
    app
}

fn png() -> Attachment {
    Attachment::new("shot.png", b"\x89PNG\r\n\x1a\n1".to_vec())
}

/// `Esc` leaves INSERT, and only then the message, also while a command runs: that is not
/// what the key stops then.
#[test]
fn escape_leaves_insert_before_it_leaves_the_message() {
    for running in [false, true] {
        let mut app = over_vim(&["one two"]);
        types(&mut app, "a draft");
        presses(&mut app, KeyCode::Esc);
        assert_eq!(app.editing_label(), Some("NORMAL"));
        opens(&mut app, End::Last);
        app.running = running;
        assert_eq!(
            app.editing_label(),
            Some("INSERT"),
            "it is typed in at once"
        );
        assert_eq!(presses(&mut app, KeyCode::Esc), Action::None);
        assert_eq!(app.editing_label(), Some("NORMAL"));
        types(&mut app, "db");
        assert_eq!(app.input.text(), "one o");
        types(&mut app, "u");
        assert_eq!(app.input.text(), "one two");

        let Action::Queue(Ask::PutBack { input, .. }) = presses(&mut app, KeyCode::Esc) else {
            panic!("it goes back");
        };
        assert_eq!(input.text, "one two");
        assert_eq!(
            (app.input.text(), app.editing_label()),
            ("a draft", Some("INSERT"))
        );
    }
}

/// Where the names are is read from the line that is sent, so what undo puts back is named
/// again and a paste is still a paste.
#[test]
fn a_line_that_undo_brought_back_names_what_was_typed_in_it() {
    let mut app = over_vim(&[]);
    types(&mut app, "read @a.md ");
    app.input.paste("@b.md");
    presses(&mut app, KeyCode::Esc);
    types(&mut app, "ddu");
    assert_eq!(app.input.text(), "read @a.md @b.md");
    let Action::Steer(line) = enters(&mut app) else {
        panic!("a message");
    };
    let named = std::iter::once(5..10).collect::<Vec<std::ops::Range<usize>>>();
    assert_eq!(app.wire(&line).expand, named);
}

/// Vim editing cuts a file's label from the draft and puts it into the message, which the
/// file then goes with, once.
#[test]
fn a_label_that_is_put_into_a_message_brings_its_file() {
    let mut app = over_vim(&[]);
    let names = std::iter::once(8..12).collect();
    app.queue
        .listed(vec![waits("1", "look at /okf").with_expand(names)]);
    app.candidates = vec![Candidate {
        name: "okf".to_owned(),
        kind: crate::menu::Kind::Skill,
        ..Candidate::default()
    }];
    app.input.attach(png());
    presses(&mut app, KeyCode::Esc);
    types(&mut app, "dd");
    assert!(app.input.is_empty());
    opens(&mut app, End::Last);
    presses(&mut app, KeyCode::Esc);
    types(&mut app, "P");
    assert!(app.input.text().starts_with("[Image: shot.png]"));

    let Action::Queue(Ask::PutBack { input, line }) = enters(&mut app) else {
        panic!("it goes back");
    };
    assert!(!input.text.contains("shot.png"), "{:?}", input.text);
    assert_eq!(input.attachments, [png()]);
    let named: Vec<&str> = input
        .expand
        .iter()
        .map(|name| &input.text[name.clone()])
        .collect();
    assert_eq!(named, ["/okf"]);
    let ticket = app.sent_again(line, &input);
    let back = app.queue.taken_back(ticket).expect("it was sent");
    assert_eq!(back.line.draft.attachments(), [png()]);
    assert!(back.line.draft.files.is_empty(), "it has its label");
}

/// A command takes no file in a message either, whichever way it is on it.
#[test]
fn a_message_with_a_file_is_not_changed_to_a_command() {
    for labelled in [true, false] {
        let mut app = over(&["fix it"], &[]);
        opens(&mut app, End::Last);
        app.input.replace("/help ");
        match (labelled, &mut app.editing) {
            (true, _) => app.input.attach(png()),
            (false, Some(editing)) => {
                let Message::Queued { input, .. } = &mut editing.message else {
                    panic!("it was queued");
                };
                input.attachments.push(png());
            }
            (false, None) => panic!("it is open"),
        }
        assert_eq!(enters(&mut app), Action::None);
        assert_eq!(warnings(&app), ["A command line cannot carry a file"]);
        assert!(app.open_message().is_some(), "with the file still on it");
    }
}

/// The words of a recording stay in the draft it was made in, and none of the rest are
/// written into the message.
#[test]
fn a_recording_ends_with_the_draft_a_message_is_opened_over() {
    let mut app = over(&["one"], &[]);
    app.begin_dictation(None);
    app.input.dictate_partial("said so far");
    opens(&mut app, End::Last);
    app.input.dictate_settled("and then more");
    assert_eq!(app.input.text(), "one");
    assert!(!app.input.dictating());
    app.leave_edit();
    assert_eq!(app.input.text(), "said so far");
    assert_eq!(app.input.unsettled(), None);

    // One that is made in the message goes back with it, as it was typed.
    app.queue.listed(vec![waits("again", "one")]);
    opens(&mut app, End::Last);
    app.input.insert(" ");
    app.begin_dictation(None);
    app.input.dictate_settled("and @a.md");
    app.dictated(None);
    let Action::Queue(Ask::PutBack { input, .. }) = enters(&mut app) else {
        panic!("it goes back");
    };
    assert_eq!(input.text, "one and @a.md");
    assert_eq!(input.expand.len(), 1);
}
