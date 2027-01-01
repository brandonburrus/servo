use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Modifier;
use servo_agent_plugin_sdk::TurnReason;

use super::super::older::log::{BOTH, Dice, Log, frame, opened};
use super::*;

/// Forty turns, each with a question, a command, and an answer.
fn long() -> Log {
    let mut log = Log::default();
    for turn in 0..40 {
        let words = format!("question {turn}");
        let call = format!("call {turn}");
        log.turn(&words)
            .reply(Some(2_000), "", &[&call])
            .call(&call, 0)
            .reply(None, &format!("Answer {turn}."), &[])
            .turn_ends(&words, TurnReason::Completed);
    }
    log
}

/// A surface that has the newest 50 events of `log`.
fn in_part(log: &Log, transcript: TranscriptVerbosity) -> App {
    let mut app = opened(log.from(log.next() - 50), transcript);
    frame(&mut app, 80, 24);
    app
}

/// Bring every page that is wanted, and say how many came.
fn pages_come(app: &mut App, log: &Log) -> usize {
    let mut came = 0;
    while let Some((before, _)) = app.older_wanted() {
        let end = usize::try_from(before).expect("a number of an event");
        app.older_asked(before);
        app.older_came(
            before,
            Some(log.between(end.saturating_sub(60).max(1), end)),
        );
        came += 1;
    }
    came
}

/// The number of the event that says `text`, of the kind that `is` picks.
fn seq_of(log: &Log, is: &str, text: &str) -> u64 {
    let said = |event: &&Event| {
        event.payload.event_type() == is
            && serde_json::to_string(event).is_ok_and(|json| json.contains(text))
    };
    log.events
        .iter()
        .find(said)
        .and_then(Event::seq)
        .expect("it is logged")
}

/// What is on screen once the view went to `seq`.
fn goes_to(app: &mut App, log: &Log, seq: u64, words: &str) -> String {
    app.aim_at(seq, Words::parse(words));
    pages_come(app, log);
    frame(app, 80, 24);
    frame(app, 80, 24).join("\n")
}

#[test]
fn the_view_goes_to_what_was_said_in_a_page_that_is_not_loaded() {
    let log = long();
    for transcript in BOTH {
        for (is, text) in [
            ("user.message", "question 7\""),
            ("model.response", "Answer 7."),
            ("tool.started", "do call 7\""),
        ] {
            let mut app = in_part(&log, transcript);
            let seen = goes_to(&mut app, &log, seq_of(&log, is, text), text);
            assert!(seen.contains(text.trim_end_matches('"')), "{is}:\n{seen}");
            assert!(!app.follow);
        }
    }
}

/// What it goes to is not brought back once the person moved on.
#[test]
fn the_view_goes_there_once() {
    let log = long();
    let mut app = in_part(&log, TranscriptVerbosity::Full);
    let seq = seq_of(&log, "user.message", "question 7\"");
    goes_to(&mut app, &log, seq, "question");
    app.key(KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL));
    let seen = frame(&mut app, 80, 24).join("\n");
    assert!(seen.contains("Answer 39."), "{seen}");
}

/// Whoever scrolls while the pages load is not taken away from there.
#[test]
fn moving_the_view_ends_the_way_there() {
    let log = long();
    let mut app = in_part(&log, TranscriptVerbosity::Full);
    app.aim_at(
        seq_of(&log, "user.message", "question 2\""),
        Words::parse("question"),
    );
    assert!(app.aimed().is_none(), "it is not loaded yet");
    app.key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    pages_come(&mut app, &log);
    let seen = frame(&mut app, 80, 24).join("\n");
    assert!(!seen.contains("question 2 "), "{seen}");
    assert!(app.aim.is_none());
}

#[test]
fn only_the_words_that_were_found_are_marked_and_only_where_they_were() {
    let log = long();
    let mut app = in_part(&log, TranscriptVerbosity::Full);
    let seq = seq_of(&log, "model.response", "Answer 7.");
    goes_to(&mut app, &log, seq, "answer");
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("a buffer");
    terminal
        .draw(|frame| {
            crate::view::draw(frame, &crate::view::View::from(&app));
        })
        .expect("it draws");
    let buffer = terminal.backend().buffer();
    let marked: Vec<String> = (0..24)
        .map(|y| {
            let cells = (0..80).map(|x| &buffer[(x, y)]);
            let bold = cells.filter(|cell| cell.modifier.contains(Modifier::BOLD));
            (y, bold.map(|cell| cell.symbol()).collect::<String>())
        })
        .filter(|(y, _)| {
            let row: String = (0..80).map(|x| buffer[(x, *y)].symbol()).collect();
            row.contains("Answer")
        })
        .map(|(_, bold)| bold)
        .collect();
    assert_eq!(marked.iter().filter(|bold| *bold == "Answer").count(), 1);
    assert!(
        marked
            .iter()
            .all(|bold| bold.is_empty() || bold == "Answer")
    );
}

/// Pages in front and blocks that went do not make an event point to another block.
#[test]
fn an_event_keeps_its_block_when_pages_come() {
    for seed in 0..4 {
        let mut dice = Dice::new(77 + seed);
        let log = Log::random_alone(&mut dice, 25);
        for transcript in BOTH {
            let whole = opened(log.from(1), transcript);
            let mut paged = opened(log.from(log.next() / 2), transcript);
            while let Some(before) = paged.older {
                let end = usize::try_from(before).expect("a number of an event");
                paged.put_in_front(log.between(end.saturating_sub(17).max(1), end));
            }
            let blocks = |app: &App| -> Vec<(u64, String)> {
                let kind = |at: usize| match &app.blocks[at] {
                    Block::User { text, .. } | Block::Reply { text, .. } => text.clone(),
                    Block::Tool(tool) => tool.command.clone(),
                    _ => String::new(),
                };
                app.said
                    .0
                    .iter()
                    .map(|&(seq, at)| (seq, kind(at)))
                    .collect()
            };
            assert_eq!(blocks(&paged), blocks(&whole), "seed {seed}");
        }
    }
}
