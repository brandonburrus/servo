//! Where the main view puts things, and what each of its lines says when.

use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_plugin_sdk::protocol::{ContextUse, MsgId, Routed, TransientPayload, TurnReason};
use servo_agent_plugin_sdk::{
    CommittedPayload, ContentPart, Event, ModelNames, Presentation, ReqId, Row, RowEntry,
    RowTemplate, Rows, StreamItem, ThinkingVerbosity, TurnId,
};

use super::{Settled, View, draw};
use crate::app::{App, Block, TurnEnd, TurnRouted};
use crate::figures::Lines;
use crate::history::History;
use crate::menu::Candidate;

fn surface(presentation: &Presentation) -> App {
    let mut app = App::new("a/model".to_owned(), History::at(None));
    app.present(presentation);
    app.cwd = "~/src/servo".to_owned();
    app.branch = None;
    app
}

fn plain() -> App {
    surface(&Presentation::default())
}

/// The rows of one frame, which the app is told of as the loop does.
fn frame(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a buffer");
    let mut settled = Settled::default();
    terminal
        .draw(|frame| settled = draw(frame, &View::from(&*app)))
        .expect("the frame renders");
    app.settle(settled);
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            let row: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
            row.trim_end().to_owned()
        })
        .collect()
}

fn item(event: Event) -> StreamItem {
    StreamItem::Event {
        event: Box::new(event),
        queued_at_unix_us: None,
    }
}

fn send(app: &mut App, second: u32, payload: CommittedPayload) {
    let at = format!("1970-01-01T00:{:02}:{:02}.000Z", second / 60, second % 60);
    app.apply(item(Event::committed(1, at, payload)));
}

fn begins(app: &mut App, second: u32, id: &str, asks: &str) {
    let turn_id = TurnId::from(id.to_owned());
    send(app, second, CommittedPayload::TurnStarted { turn_id });
    app.apply(asked(asks));
}

/// A message, with nothing said of its turn.
fn asked(text: &str) -> StreamItem {
    item(Event::committed(
        1,
        "1970-01-01T00:00:00.000Z",
        CommittedPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from(text.to_owned()),
            content: vec![ContentPart::Text {
                text: text.to_owned(),
            }],
            steered: false,
            queue_id: None,
        },
    ))
}

fn ends(app: &mut App, second: u32, id: &str, reason: TurnReason) {
    let finished = CommittedPayload::TurnFinished {
        turn_id: TurnId::from(id.to_owned()),
        reason,
        stopped_by: None,
    };
    send(app, second, finished);
}

fn thinks(app: &mut App, words: &str) {
    app.apply(item(Event::transient(TransientPayload::ModelDelta {
        req_id: ReqId::from("r".to_owned()),
        block: None,
        reasoning: Some(words.to_owned()),
        text: None,
        tool_call_delta: None,
        opaque: None,
    })));
}

fn row_with<'a>(rows: &'a [String], words: &str) -> &'a str {
    rows.iter()
        .find(|row| row.contains(words))
        .unwrap_or_else(|| panic!("never {words}: {rows:#?}"))
}

fn templates(sources: &[&str]) -> Vec<RowEntry> {
    sources
        .iter()
        .map(|source| RowEntry::Template(RowTemplate::parse(source).expect("a template")))
        .collect()
}

/// The conversation has a margin and at most 120 columns, in the middle of the rest.
#[test]
fn a_wide_terminal_leaves_room_beside_the_conversation() {
    let mut app = plain();
    app.apply(asked("a question"));
    let field = |rows: &[String]| {
        let edge = row_with(rows, "╭").to_owned();
        let from = edge.chars().take_while(|cell| *cell == ' ').count();
        (from, edge.chars().count())
    };
    assert_eq!(field(&frame(&mut app, 160, 20)), (21, 139));
    assert_eq!(field(&frame(&mut app, 120, 20)), (1, 119));
    assert_eq!(field(&frame(&mut app, 80, 20)), (1, 79));
    let rows = frame(&mut app, 160, 20);
    assert!(
        rows[0].starts_with(&format!("{}~/src", " ".repeat(21))),
        "{}",
        rows[0]
    );
    assert!(row_with(&rows, "◆").starts_with(&format!("{}◆", " ".repeat(21))));

    app.look.max_width = None;
    assert_eq!(field(&frame(&mut app, 160, 20)), (1, 159));
}

/// A line that config arranges gives up what is in the middle first, then the right from
/// its start, then the left from its end.
#[test]
fn a_line_with_too_little_room_keeps_its_ends() {
    let rows = Rows::default().with_titleline(Row::Parts {
        left: templates(&["left one", "left two"]),
        center: templates(&["center"]),
        right: templates(&["right one", "right two"]),
    });
    let mut app = surface(&Presentation::default().with_rows(rows));
    let mut title = |width| frame(&mut app, width, 12)[0].trim().to_owned();
    let all = title(80);
    for piece in ["left one  left two", "center", "right one  right two"] {
        assert!(all.contains(piece), "{all}");
    }
    let without_center = title(44);
    assert!(!without_center.contains("center"), "{without_center}");
    assert!(without_center.contains("right one"), "{without_center}");
    let less = title(34);
    assert!(
        !less.contains("right one") && less.contains("right two"),
        "{less}"
    );
    assert_eq!(title(20), "left one  left two");
    assert_eq!(title(14), "left one");
}

/// The folder of an agent's worktree says its branch again, and the two together are as wide
/// as the line gets. They give way to the figures, which nothing else on the screen says.
#[test]
fn a_long_folder_and_branch_leave_room_for_the_figures() {
    let mut app = plain();
    app.cwd = "~/.servo/worktrees/servo/agents/f166-local-server-in-sandboxes".to_owned();
    app.branch = Some("agents/f166-local-server-in-sandboxes".to_owned());
    app.context = Some(
        ContextUse::default()
            .with_used(Some(226_255))
            .with_window(Some(1_000_000)),
    );
    app.figures.cost = Some(1_840_000_000_000);
    let mut title = |width| frame(&mut app, width, 12)[0].trim().to_owned();
    let whole = "~/.servo/worktrees/servo/agents/f166-local-server-in-sandboxes \
                 ⤷ agents/f166-local-server-in-sand…  22% context  $1.84";
    assert_eq!(title(120), whole);
    assert_eq!(title(200), whole, "a wide terminal has no wider line");
    assert_eq!(
        title(80),
        "~/.servo/worktrees/servo/agents/f166-local-server-in-sand…  22% context  $1.84"
    );
    // The least that it is cut to, and then the figures go as they did.
    assert_eq!(
        title(62),
        "~/.servo/worktrees/servo/agents/f166-lo…  22% context  $1.84"
    );
    assert_eq!(
        title(61),
        "~/.servo/worktrees/servo/agents/f166-local-server-i…  $1.84"
    );
    assert_eq!(title(42), "~/.servo/worktrees/servo/agents/f166-lo…");
}

fn over(reason: TurnReason) -> TurnEnd {
    TurnEnd {
        id: TurnId::from("t".to_owned()),
        reason,
        took: Some(Duration::from_secs(72)),
        at: None,
        cost: None,
        messages: Vec::new(),
        lines: None,
        routed: None,
    }
}

#[test]
fn a_turn_says_how_it_ended_what_it_cost_and_what_it_changed() {
    let mut app = plain();
    let said = |app: &mut App, ended: TurnEnd| {
        app.push_block(Block::Turn(ended));
        let rows = frame(app, 80, 40);
        let last = rows
            .iter()
            .rfind(|row| [" ✓", " ■", " ✗"].iter().any(|mark| row.starts_with(mark)));
        last.expect("a line for the turn").trim().to_owned()
    };
    let full = TurnEnd {
        cost: Some(40_000_000_000),
        lines: Some(Lines {
            added: 18,
            removed: 4,
            files: 2,
        }),
        ..over(TurnReason::Completed)
    };
    assert_eq!(
        said(&mut app, full),
        "✓ Completed in 1m 12s   $0.04   +18 −4"
    );
    assert_eq!(
        said(&mut app, over(TurnReason::Completed)),
        "✓ Completed in 1m 12s"
    );
    assert_eq!(
        said(&mut app, over(TurnReason::Interrupted)),
        "■ Stopped after 1m 12s"
    );
    assert_eq!(
        said(&mut app, over(TurnReason::Error)),
        "✗ Failed after 1m 12s"
    );
    let mut routed = TurnRouted::default();
    routed.add(
        "copilot",
        Routed::new("Fusion", vec!["small".to_owned(), "opus".to_owned()]),
    );
    routed.say(&ModelNames::default().with_model("copilot/opus", "Opus 5.6", true));
    let chosen = TurnEnd {
        cost: Some(40_000_000_000),
        routed: Some(routed),
        ..over(TurnReason::Completed)
    };
    assert_eq!(
        said(&mut app, chosen),
        "✓ Completed in 1m 12s   $0.04   Fusion used small and Opus 5.6"
    );
    let unknown = TurnEnd {
        took: None,
        ..over(TurnReason::Completed)
    };
    assert_eq!(said(&mut app, unknown), "✓ Completed");
}

/// The next message stands apart from the turn before it.
#[test]
fn a_turn_that_ended_leaves_two_empty_rows() {
    let mut app = plain();
    begins(&mut app, 0, "one", "first");
    ends(&mut app, 21, "one", TurnReason::Completed);
    begins(&mut app, 30, "two", "second");
    let rows = frame(&mut app, 80, 24);
    let at = rows.iter().position(|row| row.contains("Completed in 21s"));
    let at = at.expect("the first turn ended");
    assert_eq!(rows[at + 1..=at + 3], ["", "", " ◆ second"], "{rows:#?}");
}

/// Only the start of the newest line is shown, so the row stands still while a line goes on.
#[test]
fn a_thought_is_one_row_by_default() {
    let mut app = plain();
    begins(&mut app, 0, "one", "why?");
    thinks(
        &mut app,
        "First I read the parser.\n\nThen the **tests**, which say ",
    );
    let rows = frame(&mut app, 60, 24);
    let row = row_with(&rows, "Thinking…").to_owned();
    assert_eq!(row, " ◌ Thinking… Then the tests, which say");
    thinks(
        &mut app,
        &"that much more is wrong with it than I thought ".repeat(3),
    );
    let rows = frame(&mut app, 60, 24);
    let row = row_with(&rows, "Thinking…");
    assert!(
        row.starts_with(" ◌ Thinking… Then the tests, which say that"),
        "{row}"
    );
    assert!((50..=59).contains(&row.chars().count()), "{row}");
    assert!(!rows.iter().any(|row| row.contains("read the parser")));

    app.look.thinking = ThinkingVerbosity::Block;
    let rows = frame(&mut app, 60, 24);
    assert_eq!(
        row_with(&rows, "Thinking…").trim_end_matches("0ms").trim(),
        "◌ Thinking…"
    );
    row_with(&rows, "is wrong with it");
}

fn wheel(app: &mut App, kind: MouseEventKind) {
    app.wheel(&MouseEvent {
        kind,
        column: 5,
        row: 5,
        modifiers: KeyModifiers::NONE,
    });
}

/// The rows of the conversation in a frame, without the title and what is under it.
fn conversation(rows: &[String]) -> Vec<&str> {
    let end = rows
        .iter()
        .position(|row| row.contains('╭'))
        .expect("a field");
    rows[1..end - 1].iter().map(String::as_str).collect()
}

/// Scrolling down goes on past the end until one row is left, and what arrives fills the
/// room under it.
#[test]
fn a_person_can_scroll_past_the_end() {
    let mut app = plain();
    for line in 0..40 {
        app.apply(asked(&format!("message {line}")));
    }
    let end = frame(&mut app, 80, 24);
    for _ in 0..60 {
        wheel(&mut app, MouseEventKind::ScrollDown);
        frame(&mut app, 80, 24);
    }
    let rows = frame(&mut app, 80, 24);
    let left: Vec<_> = conversation(&rows)
        .into_iter()
        .filter(|row| !row.is_empty() && !row.contains('↑') && !row.contains('⋯'))
        .collect();
    assert_eq!(left, [" ◆ message 39"], "{rows:#?}");
    assert!(app.follow, "nothing here is behind");

    app.apply(asked("one more"));
    let rows = frame(&mut app, 80, 24);
    row_with(&rows, "message 39");
    row_with(&rows, "one more");
    assert!(
        !rows.iter().any(|row| row.contains("message 38")),
        "{rows:#?}"
    );

    wheel(&mut app, MouseEventKind::ScrollUp);
    frame(&mut app, 80, 24);
    assert!(app.follow, "still at the end");
    app.key(KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL));
    let rows = frame(&mut app, 80, 24);
    assert!(
        rows.iter().any(|row| row.contains("message 38")),
        "{rows:#?}"
    );
    assert_eq!(
        conversation(&rows)
            .iter()
            .filter(|row| row.contains("message"))
            .count(),
        conversation(&end)
            .iter()
            .filter(|row| row.contains("message"))
            .count()
            - 1,
        "the last rows fill it again"
    );
}

/// Sending a message keeps the room that the person scrolled up for it.
#[test]
fn the_room_past_the_end_stays_when_a_message_is_sent() {
    let mut app = plain();
    for line in 0..40 {
        app.apply(asked(&format!("message {line}")));
    }
    frame(&mut app, 80, 24);
    for _ in 0..60 {
        wheel(&mut app, MouseEventKind::ScrollDown);
        frame(&mut app, 80, 24);
    }
    let first = |rows: &[String]| {
        let row = conversation(rows).into_iter().find(|row| row.contains('◆'));
        row.map(str::to_owned)
    };
    assert_eq!(
        first(&frame(&mut app, 80, 24)).as_deref(),
        Some(" ◆ message 39")
    );
    // The field grows by two rows and shrinks again, and the queue comes and goes.
    let words = "one\ntwo\nthree";
    app.paste(words);
    let mut seen = vec![first(&frame(&mut app, 80, 24))];
    app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    seen.push(first(&frame(&mut app, 80, 24)));
    app.sent(&servo_agent_plugin_sdk::Input::new(words));
    seen.push(first(&frame(&mut app, 80, 24)));
    app.apply(asked(words));
    seen.push(first(&frame(&mut app, 80, 24)));
    for row in seen {
        assert_eq!(row.as_deref(), Some(" ◆ message 39"));
    }

    // Once what arrives has filled the room, the view goes on with the newest row.
    for line in 0..40 {
        app.apply(asked(&format!("later {line}")));
        frame(&mut app, 80, 24);
    }
    assert!(!app.past_end);
    row_with(&frame(&mut app, 80, 24), "later 39");
}

/// A conversation shorter than the screen moves up the same way.
#[test]
fn a_short_conversation_scrolls_up_too() {
    let mut app = plain();
    app.apply(asked("alone"));
    app.apply(asked("and another"));
    frame(&mut app, 80, 24);
    for _ in 0..9 {
        wheel(&mut app, MouseEventKind::ScrollDown);
        frame(&mut app, 80, 24);
    }
    let rows = frame(&mut app, 80, 24);
    assert!(rows[2].contains("and another"), "{rows:#?}");
}

#[test]
fn what_needs_the_person_is_said_over_the_status_line() {
    let mut app = plain();
    let above = |app: &mut App| frame(app, 100, 20)[18].trim().to_owned();
    assert_eq!(above(&mut app), "");
    app.sessions_waiting = 1;
    assert!(above(&mut app).starts_with("1 session needs you  "));
    app.sessions_waiting = 2;
    assert!(above(&mut app).starts_with("2 sessions need you  "));
}

#[test]
fn who_waits_for_whom_is_said_above_the_prompt() {
    let mut app = plain();
    let mut said = |on: &[(&str, bool)], by: &[&str]| {
        let on = on
            .iter()
            .map(|(title, needs)| ((*title).to_owned(), *needs));
        let by = by.iter().map(|title| (*title).to_owned());
        app.waits = servo_agent_plugin_sdk::SessionWaits::new(on.collect(), by.collect());
        let rows = frame(&mut app, 100, 20);
        let row = rows.iter().find(|row| row.contains('&'));
        row.map(|row| row.trim().to_owned()).unwrap_or_default()
    };
    assert_eq!(said(&[], &[]), "");
    assert_eq!(said(&[("Limiter", false)], &[]), "& Waiting for Limiter");
    assert_eq!(
        said(&[("Limiter", false), ("Docs", false)], &[]),
        "& Waiting for Limiter and 1 more"
    );
    let needs = said(&[("Docs", false), ("Limiter", true)], &[]);
    assert!(
        needs.starts_with("& Waiting for Limiter, which needs you  "),
        "{needs}"
    );
    assert_eq!(
        said(&[], &["Billing export"]),
        "& Billing export waits for this"
    );
    assert_eq!(
        said(&[], &["Billing export", "Docs", "Site"]),
        "& Billing export and 2 more wait for this"
    );
}

#[test]
fn a_recording_is_shown_on_the_edge_of_the_prompt() {
    let mut app = plain();
    app.begin_dictation(None);
    let rows = frame(&mut app, 80, 20);
    let edge = row_with(&rows, "╭");
    assert!(edge.ends_with(" ─╮"), "{edge}");
    assert!(edge.contains("Recording"), "{edge}");
}

#[test]
fn a_completion_list_shows_as_many_as_config_says() {
    let mut app = plain();
    app.candidates = (0..40)
        .map(|at| Candidate {
            name: format!("command-{at:02}"),
            ..Candidate::default()
        })
        .collect();
    app.input.insert("/");
    let offered = |app: &mut App, height| {
        // How tall the terminal is comes with the frame before.
        frame(app, 80, height);
        let rows = frame(app, 80, height);
        rows.iter().filter(|row| row.contains("/command-")).count()
    };
    assert_eq!(offered(&mut app, 40), 8);
    app.look.max_completions = 20;
    assert_eq!(offered(&mut app, 40), 20);
    assert_eq!(offered(&mut app, 16), 7, "the field and one row stay");
    app.look.max_completions = 0;
    assert_eq!(offered(&mut app, 40), 0);
    assert!(
        app.list().is_none(),
        "Tab and the arrows are not taken either"
    );
}

/// The mode is off the lines by default, so the key that changes it answers in words.
#[test]
fn a_changed_permission_mode_is_said_once() {
    let mut app = plain();
    for mode in [
        servo_agent_plugin_sdk::PermissionMode::Manual,
        servo_agent_plugin_sdk::PermissionMode::Auto,
    ] {
        app.mode = mode;
        app.say_mode();
    }
    let rows = frame(&mut app, 80, 20);
    let said: Vec<_> = rows
        .iter()
        .filter(|row| row.contains("Permission mode"))
        .collect();
    assert_eq!(said, [" ✦ Permission mode: auto"]);
}

#[test]
fn an_empty_conversation_shows_a_tip_that_leaves_with_the_first_message() {
    let mut app = plain();
    app.candidates = vec![Candidate {
        name: "help".to_owned(),
        ..Candidate::default()
    }];
    app.choose_tip();
    row_with(&frame(&mut app, 80, 20), "  ⟡ Tip: ");
    app.apply(asked("a question"));
    let rows = frame(&mut app, 80, 20);
    assert!(!rows.iter().any(|row| row.contains("Tip:")), "{rows:#?}");
}

fn says(app: &mut App, words: &str) {
    app.apply(item(Event::transient(TransientPayload::ModelDelta {
        req_id: ReqId::from("r".to_owned()),
        block: None,
        reasoning: None,
        text: Some(words.to_owned()),
        tool_call_delta: None,
        opaque: None,
    })));
}

/// The number of the first `message` that a frame shows, and the row it is on.
fn first_message(app: &mut App) -> (usize, usize) {
    let rows = frame(app, 80, 24);
    let found = conversation(&rows)
        .iter()
        .enumerate()
        .find_map(|(at, row)| {
            // The one over the transcript's first row names a message above the window.
            let words = row
                .split("message ")
                .nth(1)
                .filter(|_| !row.contains('↑'))?;
            Some((words.trim().parse().ok()?, at))
        });
    found.unwrap_or_else(|| panic!("no message: {rows:#?}"))
}

/// Steering leaves the transcript where it is: a reader who scrolled stays on their row,
/// and the rows of a view that follows never come back down.
#[test]
fn steering_does_not_scroll_the_transcript() {
    use servo_agent_plugin_sdk::Delivery;

    for (up, notches) in [(true, 0), (true, 1), (true, 3), (true, 12), (false, 1)] {
        for draft in ["short", "one\ntwo\nthree\nfour"] {
            for thinking in [true, false] {
                let case = format!("up {up}, {notches} notches, thinking {thinking}, {draft:?}");
                let mut app = plain();
                for line in 0..40 {
                    app.apply(asked(&format!("message {line}")));
                }
                begins(&mut app, 1, "t1", "go");
                match thinking {
                    true => thinks(&mut app, "First the parser."),
                    false => says(&mut app, "A reply"),
                }
                frame(&mut app, 80, 24);
                app.paste(draft);
                frame(&mut app, 80, 24);
                for _ in 0..notches {
                    wheel(
                        &mut app,
                        match up {
                            true => MouseEventKind::ScrollUp,
                            false => MouseEventKind::ScrollDown,
                        },
                    );
                    frame(&mut app, 80, 24);
                }
                let mut seen = vec![first_message(&mut app)];
                app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                seen.push(first_message(&mut app));
                let ticket = app.handing(draft);
                seen.push(first_message(&mut app));
                app.delivered(ticket, &Delivery::Steered(TurnId::from("t1".to_owned())));
                seen.push(first_message(&mut app));
                let read = CommittedPayload::UserMessage {
                    keyed: Vec::new(),
                    typed: None,
                    drafted: false,
                    msg_id: MsgId::from("steered".to_owned()),
                    content: vec![ContentPart::Text {
                        text: draft.to_owned(),
                    }],
                    steered: true,
                    queue_id: None,
                };
                send(&mut app, 2, read);
                seen.push(first_message(&mut app));
                says(&mut app, "Now this");
                seen.push(first_message(&mut app));

                let scrolled = up && notches > 0;
                assert_eq!(app.follow, !scrolled, "{case}");
                match scrolled {
                    true => assert!(seen.iter().all(|at| *at == seen[0]), "{case}: {seen:?}"),
                    false => assert!(seen.iter().map(|at| at.0).is_sorted(), "{case}: {seen:?}"),
                }
            }
        }
    }
}

/// What a draft or a list pushed up comes back down once it is gone, and no further than
/// where the rows stood.
#[test]
fn a_draft_that_is_dropped_gives_the_rows_back() {
    let mut app = plain();
    for line in 0..40 {
        app.apply(asked(&format!("message {line}")));
    }
    let before = first_message(&mut app);
    app.paste("one\ntwo\nthree\nfour");
    assert!(first_message(&mut app).0 > before.0);
    app.input.clear();
    assert_eq!(first_message(&mut app), before);
}

/// A line of a thought stays for a moment, and then the newest one takes its place.
#[test]
fn a_line_of_a_thought_stays_long_enough_to_be_read() {
    let mut stream = super::ThoughtStream::default();
    let first = "Look at the parser";
    let both = "Look at the parser\nThen the tests\n";
    assert_eq!(stream.line(first, true).0, first);
    assert_eq!(stream.line(both, true).0, first, "it only just came");
    assert_eq!(stream.line(both, false).0, "Then the tests");

    let mut stream = super::ThoughtStream::default();
    stream.line(first, true);
    let long_ago = std::time::Instant::now().checked_sub(super::LINE_HOLD);
    stream.line = Some((0, long_ago.expect("a clock that ran for a second")));
    assert_eq!(stream.line(both, true).0, "Then the tests");
}
