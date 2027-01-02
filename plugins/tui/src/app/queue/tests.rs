use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use servo_agent_plugin_sdk::{
    Attachment, CommittedPayload, ContentPart, Delivery, Event, Input, QueueId, QueuedInput,
    StreamItem, TranscriptVerbosity, TransientPayload, TurnId, TurnReason, Withdrawal,
};

use crate::app::older::log::{Log, opened};
use crate::app::permission::tests::{app, event};
use crate::app::{Action, App, Block, Status};
use crate::held::{Ahead, Line};
use crate::input::Draft;
use crate::view::{Docked, View};

fn waits(id: &str, reads: &str, text: &str) -> QueuedInput {
    QueuedInput::new(QueueId::new(id), TurnId::new(reads), text)
}

/// The session says what waits in it.
fn lists(app: &mut App, queue: &[QueuedInput]) {
    app.apply(StreamItem::Event {
        event: Box::new(Event::transient(TransientPayload::QueueChanged {
            queue: queue.to_vec(),
            unsent: Vec::new(),
        })),
        queued_at_unix_us: None,
    });
}

fn withdraws(app: &mut App, id: &str, why: Withdrawal) {
    app.apply(event(CommittedPayload::MessageWithdrawn {
        queue_id: QueueId::new(id),
        why,
    }));
}

fn begins(app: &mut App, id: &str) {
    app.apply(event(CommittedPayload::TurnStarted {
        turn_id: TurnId::new(id),
    }));
}

fn ends(app: &mut App, id: &str) {
    app.apply(event(CommittedPayload::TurnFinished {
        turn_id: TurnId::new(id),
        reason: TurnReason::Completed,
        stopped_by: None,
    }));
}

/// What the dock shows under each heading.
fn docked(app: &App) -> (Vec<String>, Vec<String>) {
    let view = View::from(app);
    let said = |lines: &[Docked<'_>]| lines.iter().map(|line| line.text().to_owned()).collect();
    (said(&view.steering), said(&view.queued))
}

#[test]
fn the_dock_shows_what_every_terminal_has_waiting() {
    let mut app = app();
    begins(&mut app, "t1");
    app.sent(&"mine".into());
    lists(
        &mut app,
        &[
            waits("queue_3", "t1", "use tabs").with_steering(true),
            waits("queue_1", "t2", "theirs"),
            waits("queue_2", "t3", "mine"),
        ],
    );
    assert_eq!(
        docked(&app),
        (
            vec!["use tabs".to_owned()],
            vec!["theirs".to_owned(), "mine".to_owned()]
        )
    );

    // Lines that the session does not have yet stay behind the ones that it has.
    app.waiting.bar(Ahead::Answer(None));
    app.waiting.push(Line::plain("held".to_owned()));
    lists(&mut app, &[waits("queue_2", "t3", "mine")]);
    assert_eq!(docked(&app).1, ["mine", "held"]);
}

#[test]
fn a_turn_that_ends_with_messages_waiting_leaves_the_surface_busy() {
    let mut app = app();
    begins(&mut app, "t1");
    lists(&mut app, &[waits("queue_1", "t2", "theirs")]);
    ends(&mut app, "t1");
    assert_eq!(app.status, Status::Working);

    // It is dropped before its turn begins, and then nothing is owed.
    withdraws(&mut app, "queue_1", Withdrawal::Dropped);
    assert_eq!(app.status, Status::Idle);
    lists(&mut app, &[]);
    assert_eq!(app.status, Status::Idle);
    assert_eq!(docked(&app).1, [""; 0]);
}

/// A message that waits for the provider's key has no turn yet, and an interrupt has to
/// reach it.
#[test]
fn a_message_that_another_terminal_sent_makes_the_surface_busy() {
    let mut app = app();
    lists(&mut app, &[waits("queue_1", "t1", "theirs")]);
    assert_eq!(app.status, Status::Working);
    lists(&mut app, &[]);
    begins(&mut app, "t1");
    assert_eq!(app.status, Status::Working);
}

/// What is taken off the queue while a turn or a command runs ends neither.
#[test]
fn a_message_that_is_withdrawn_leaves_what_runs_alone() {
    let mut app = app();
    begins(&mut app, "t1");
    lists(&mut app, &[waits("queue_1", "t2", "theirs")]);
    withdraws(&mut app, "queue_1", Withdrawal::Taken);
    lists(&mut app, &[]);
    assert_eq!(app.status, Status::Working);

    // Nor does it stand for the line that this terminal has just sent.
    ends(&mut app, "t1");
    let sent = app.sent(&"mine".into());
    lists(&mut app, &[waits("queue_2", "t3", "theirs")]);
    withdraws(&mut app, "queue_2", Withdrawal::Dropped);
    lists(&mut app, &[]);
    assert_eq!(docked(&app).1, ["mine"]);
    assert_eq!(app.status, Status::Working);
    app.answered(sent, &Delivery::Queued(TurnId::new("t4")));
    assert_eq!(docked(&app).1, ["mine"]);
}

/// The turn reads what another terminal steered into it while the line from here is still
/// on its way into the list.
#[test]
fn a_steered_message_of_another_terminal_does_not_take_the_line_from_here_with_it() {
    let mut app = app();
    begins(&mut app, "t1");
    lists(
        &mut app,
        &[waits("queue_1", "t1", "theirs").with_steering(true)],
    );
    let sent = app.handing("mine");
    app.delivered(sent, &Delivery::Steered(TurnId::new("t1")));
    lists(&mut app, &[]);
    app.apply(event(CommittedPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: "m1".into(),
        content: vec![ContentPart::Text {
            text: "theirs".to_owned(),
        }],
        steered: true,
        queue_id: Some(QueueId::new("queue_1")),
    }));
    assert_eq!(docked(&app).0, ["mine"]);
}

/// The line that was typed is marked as the one that failed, whichever way the session's
/// words arrive.
#[test]
fn a_message_whose_skill_does_not_load_marks_the_line_that_was_typed() {
    let mut app = app();
    begins(&mut app, "t1");
    for line in ["run /fix with sk-1234", "run /okf"] {
        app.echoed(&line.into());
        app.sent_by_command(line, &line.into());
    }
    lists(
        &mut app,
        &[
            waits("queue_1", "t2", "run /fix with [redacted]"),
            waits("queue_2", "t3", "run /okf"),
        ],
    );
    ends(&mut app, "t1");
    lists(&mut app, &[waits("queue_2", "t3", "run /okf")]);
    withdraws(&mut app, "queue_1", Withdrawal::Refused);
    app.apply(event(CommittedPayload::Warning {
        code: "skill_not_loaded".to_owned(),
        message: "the skill fix could not be loaded".to_owned(),
        hint: None,
    }));
    let marked: Vec<(&str, bool)> = app
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::User { text, ran, .. } => Some((text.as_str(), *ran)),
            _ => None,
        })
        .collect();
    assert_eq!(
        marked,
        [("run /fix with sk-1234", false), ("run /okf", true)]
    );
    assert_eq!(docked(&app).1, ["run /okf"]);
}

/// A line that names skills goes up as it is sent, so it comes down when it is not read, and
/// goes up again when it is put back.
#[test]
fn a_line_that_is_taken_back_leaves_the_transcript() {
    let said = |app: &App| {
        let lines = app.blocks.iter().filter_map(|block| match block {
            Block::User { text, .. } => Some(text.clone()),
            _ => None,
        });
        lines.collect::<Vec<_>>()
    };
    let line = "follow /okf here";
    let skill = 7..11;
    let input = Input::new(line).with_expand(vec![skill]);
    for why in [Withdrawal::Taken, Withdrawal::Dropped] {
        let mut app = app();
        begins(&mut app, "t1");
        // The turn before this one read the same words.
        app.echoed(&input);
        begins(&mut app, "t2");
        app.echoed(&input);
        app.sent(&input);
        lists(&mut app, &[waits("queue_1", "t3", line)]);
        withdraws(&mut app, "queue_1", why);
        assert_eq!(said(&app), [line], "{why:?}");
        app.sent_again(Line::plain(line.to_owned()), &input);
        assert_eq!(said(&app), [line, line]);

        // What another terminal sent was never shown here.
        lists(
            &mut app,
            &[waits("queue_2", "t4", line), waits("queue_3", "t5", line)],
        );
        withdraws(&mut app, "queue_3", why);
        assert_eq!(said(&app), [line, line]);
        // Nor is a line that is on its way another message.
        withdraws(&mut app, "queue_9", why);
        assert_eq!(said(&app), [line, line]);
    }
}

/// The answers come in any order, and a command that sent several turns is one line.
#[test]
fn lines_that_come_back_together_are_in_the_order_they_were_sent() {
    let mut app = app();
    let review = "/review";
    let sent = [
        app.sent(&"one".into()),
        app.sent_by_command(review, &"the review skill".into()),
        app.sent_by_command(review, &"and the notes".into()),
        app.sent(&"two".into()),
    ];
    let answered = sent.iter().rev();
    let returned = answered.filter_map(|ticket| app.queue.taken_back(*ticket));
    let returned: Vec<_> = returned.collect();
    app.come_back_together(returned, "you asked to stop");
    assert_eq!(app.input.text(), "one\ntwo");
    assert_eq!(app.queue.queued(), [""; 0]);
    // It does not run again because of what is ahead of it.
    let notes = app.blocks.iter().filter_map(|block| match block {
        Block::Note { text, .. } => Some(text.as_str()),
        _ => None,
    });
    assert_eq!(
        notes.collect::<Vec<_>>(),
        [
            "2 messages were not sent because you asked to stop; they are back in the prompt",
            "1 command was not run because you asked to stop; it is in input history",
        ]
    );
}

/// A session of which only the newest turn is loaded, with one that runs.
fn with_older_messages() -> App {
    let mut log = Log::default();
    log.turn("first").reply(None, "The first answer.", &[]);
    log.turn_ends("first", TurnReason::Completed);
    let cut = log.next();
    log.turn("second").reply(None, "The second answer.", &[]);
    log.turn_ends("second", TurnReason::Completed);
    let mut app = opened(log.from(cut), TranscriptVerbosity::Full);
    assert!(app.older.is_some(), "there is more to load");
    begins(&mut app, "t1");
    app
}

fn said(app: &App) -> Vec<(&str, bool)> {
    let lines = app.blocks.iter().filter_map(|block| match block {
        Block::User { text, ran, .. } => Some((text.as_str(), *ran)),
        _ => None,
    });
    lines.collect()
}

/// The transcript has numbers of its own while older messages are left to load.
#[test]
fn a_line_is_taken_back_from_a_session_with_older_messages() {
    let mut app = with_older_messages();
    let line = "follow /okf here";
    let skill = 7..11;
    let input = Input::new(line).with_expand(vec![skill]);
    app.echoed(&input);
    app.sent(&input);
    lists(&mut app, &[waits("queue_1", "t2", line)]);
    withdraws(&mut app, "queue_1", Withdrawal::Taken);
    assert_eq!(said(&app), [("second", true)]);
}

#[test]
fn a_command_that_did_not_run_is_marked_in_a_session_with_older_messages() {
    let mut app = with_older_messages();
    app.echoed(&"/review".into());
    let ticket = app.sent_by_command("/review", &"the review skill".into());
    let returned = app.queue.taken_back(ticket).expect("it was not read");
    app.come_back_together(vec![returned], "you asked to stop");
    assert_eq!(said(&app), [("second", true), ("/review", false)]);
}

/// An app whose field holds what came back with one file: `text`.
fn holding(text: &str) -> App {
    let mut app = app();
    app.input.restore(Draft {
        text: text.to_owned(),
        files: vec![Attachment::new("plan.pdf", vec![1])],
        ..Draft::default()
    });
    app
}

fn enter(app: &mut App) -> Action {
    app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
}

/// The files that go to the session with `line`.
fn sends_files(app: &mut App, line: &str) -> Vec<String> {
    let files = app.wire(line).0.attachments;
    files.iter().map(|file| file.name().to_owned()).collect()
}

#[test]
fn the_files_in_the_field_go_with_the_message_that_is_sent_from_it() {
    let mut app = holding("read this");
    assert_eq!(enter(&mut app), Action::Send("read this".to_owned()));
    assert_eq!(sends_files(&mut app, "read this"), ["plan.pdf"]);
    assert_eq!(app.input.files, []);
    // They were for that one.
    app.input.insert("and this");
    assert_eq!(enter(&mut app), Action::Send("and this".to_owned()));
    assert_eq!(sends_files(&mut app, "and this"), [""; 0]);

    // A message that was only files is one too, and so is a line that a turn reads next.
    let mut app = holding("");
    app.status = Status::Working;
    assert_eq!(enter(&mut app), Action::Steer(String::new()));
    assert_eq!(sends_files(&mut app, ""), ["plan.pdf"]);
}

/// A command takes none, so they wait for the words that are sent after it.
#[test]
fn the_files_in_the_field_are_not_lost_to_a_command() {
    let mut app = holding("/help");
    assert_eq!(enter(&mut app), Action::Slash("/help".to_owned()));
    assert_eq!(app.input.text(), "");
    assert_eq!(app.input.files.len(), 1);
    app.input.insert("read this");
    assert_eq!(enter(&mut app), Action::Send("read this".to_owned()));
    assert_eq!(sends_files(&mut app, "read this"), ["plan.pdf"]);

    // Nor to a command that is given back to the field.
    let mut app = holding("!ls");
    app.status = Status::Working;
    assert_eq!(enter(&mut app), Action::None);
    assert_eq!(app.input.text(), "!ls");
    assert_eq!(app.input.files.len(), 1);
}

#[test]
fn a_line_that_is_held_keeps_its_files() {
    let mut app = holding("read this");
    app.waiting.bar(Ahead::Answer(None));
    assert_eq!(enter(&mut app), Action::None);
    assert_eq!(app.input.files, []);
    app.give_back_because(None, "you asked to stop");
    assert_eq!(app.input.text(), "read this");
    assert_eq!(app.input.files.len(), 1);

    enter(&mut app);
    app.waiting.unbar();
    let action = app.release(true);
    assert_eq!(action, Some(Action::Send("read this".to_owned())));
    assert_eq!(sends_files(&mut app, "read this"), ["plan.pdf"]);
}

/// `Ctrl+C` clears the field before it leaves, and files are something to clear.
#[test]
fn clearing_the_field_drops_its_files() {
    let mut app = holding("");
    let interrupt = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(app.key(interrupt), Action::None);
    assert_eq!(app.input.files, []);
    assert_eq!(app.key(interrupt), Action::None);
    assert_eq!(app.key(interrupt), Action::Quit);
}

/// What was dropped may say that the message was read, and then it would be sent twice.
#[test]
fn a_line_is_not_given_back_after_events_were_dropped() {
    for dropped in [false, true] {
        let mut app = app();
        let ticket = app.sent(&"mine".into());
        app.answered(ticket, &Delivery::Queued(TurnId::new("t1")));
        if dropped {
            app.apply(StreamItem::Lagged { dropped: 3 });
        }
        begins(&mut app, "t1");
        ends(&mut app, "t1");
        assert_eq!(app.queue.unread().is_empty(), dropped);
    }
}
