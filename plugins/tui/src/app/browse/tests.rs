use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use servo_agent_plugin_sdk::{StreamItem, TurnReason};

use super::super::older::log::{Log, frame, opened};
use super::*;

const NONE: KeyModifiers = KeyModifiers::NONE;
const SHIFT: KeyModifiers = KeyModifiers::SHIFT;
const CONTROL: KeyModifiers = KeyModifiers::CONTROL;

/// A session on a terminal, and a person at it.
struct Reader {
    app: App,
    height: u16,
}

impl Reader {
    fn new(log: &Log, from: usize, transcript: TranscriptVerbosity) -> Self {
        let app = opened(log.from(from), transcript);
        let mut reader = Self { app, height: 24 };
        reader.rows();
        reader
    }

    fn rows(&mut self) -> Vec<String> {
        frame(&mut self.app, 80, self.height)
    }

    fn screen(&mut self) -> String {
        self.rows().join("\n")
    }

    fn press(&mut self, code: KeyCode, held: KeyModifiers) -> Action {
        let action = self.app.key(KeyEvent::new(code, held));
        self.rows();
        action
    }

    fn keys(&mut self, codes: &[KeyCode]) {
        for code in codes {
            self.press(*code, NONE);
        }
    }

    fn types(&mut self, text: &str) {
        for ch in text.chars() {
            self.press(KeyCode::Char(ch), NONE);
        }
    }

    fn browses(&mut self) {
        self.press(KeyCode::Char('o'), CONTROL);
        assert!(self.app.browses());
    }

    /// The rows the cursor is on, without its line.
    fn at(&mut self) -> Vec<String> {
        let rows = self.rows().into_iter();
        rows.filter_map(|row| row.strip_prefix('▎').map(|row| row.trim().to_owned()))
            .collect()
    }

    fn row_of(&mut self, words: &str) -> u16 {
        let rows = self.rows();
        let row = rows.iter().position(|row| row.contains(words));
        row.unwrap_or_else(|| panic!("{words} in\n{}", rows.join("\n"))) as u16
    }

    fn click(&mut self, words: &str) -> bool {
        let row = self.row_of(words);
        let action = self.app.click(&MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 30,
            row,
            modifiers: NONE,
        });
        self.rows();
        action.is_some()
    }
}

/// Two turns of a question, a command and an answer.
fn two_turns() -> Log {
    let mut log = Log::default();
    log.turn("the first question")
        .reply(None, "", &["a"])
        .call("a", 0)
        .reply(None, "The first answer.", &[])
        .turn_ends("the first question", TurnReason::Completed)
        .turn("the second question")
        .reply(None, "", &["b", "c"])
        .call("b", 0)
        .call("c", 0)
        .reply(None, "The second answer.", &[])
        .turn_ends("the second question", TurnReason::Completed);
    log
}

/// `turns` questions, each with an answer.
fn long(turns: usize) -> Log {
    let mut log = Log::default();
    for turn in 0..turns {
        let question = format!("question {turn}.");
        log.turn(&question)
            .reply(None, &format!("Answer {turn}."), &[])
            .turn_ends(&question, TurnReason::Completed);
    }
    log
}

#[test]
fn the_cursor_starts_on_the_newest_item_and_goes_from_one_to_the_next() {
    let mut reader = Reader::new(&two_turns(), 1, TranscriptVerbosity::Condensed);
    reader.browses();
    assert_eq!(reader.at(), ["● The second answer."]);
    let mut seen = Vec::new();
    for _ in 0..6 {
        reader.keys(&[KeyCode::Up]);
        seen.push(reader.at().join(" "));
    }
    assert_eq!(
        seen,
        [
            "◌ Ran 2 commands",
            "◆ the second question",
            "● The first answer.",
            "◌ Doing a",
            "◆ the first question",
            "◆ the first question",
        ],
        "the row that ends a turn is no stop"
    );
    reader.types("jk");
    assert_eq!(reader.at(), ["◆ the first question"]);
}

#[test]
fn the_cursor_goes_between_the_messages_of_the_person() {
    let mut reader = Reader::new(&two_turns(), 1, TranscriptVerbosity::Full);
    reader.browses();
    reader.press(KeyCode::Up, SHIFT);
    assert_eq!(reader.at(), ["◆ the second question"]);
    reader.press(KeyCode::Up, SHIFT);
    assert_eq!(reader.at(), ["◆ the first question"]);
    reader.press(KeyCode::Down, SHIFT);
    assert_eq!(reader.at(), ["◆ the second question"]);
    reader.press(KeyCode::Down, SHIFT);
    assert_eq!(
        reader.at(),
        ["● The second answer."],
        "the end is after them"
    );
}

#[test]
fn a_folded_line_opens_and_what_is_in_it_opens_too() {
    let mut reader = Reader::new(&two_turns(), 1, TranscriptVerbosity::Condensed);
    reader.browses();
    reader.keys(&[KeyCode::Up, KeyCode::Right]);
    assert!(reader.screen().contains("do b"), "{}", reader.screen());
    assert_eq!(reader.at(), ["◌ Ran 2 commands"]);
    reader.keys(&[KeyCode::Right]);
    assert!(reader.at()[0].contains("Doing b"), "{:?}", reader.at());
    reader.keys(&[KeyCode::Enter, KeyCode::Down, KeyCode::Enter]);
    assert!(reader.at()[0].contains("Doing c"));
    let open = tools_open(&reader.app);
    assert_eq!(open, 2, "several are open at once");

    reader.keys(&[KeyCode::Left]);
    assert_eq!(tools_open(&reader.app), 1);
    reader.keys(&[KeyCode::Left]);
    assert_eq!(reader.at(), ["◌ Ran 2 commands"], "it goes out of it");
    reader.keys(&[KeyCode::Left]);
    assert!(!reader.screen().contains("do b"), "and closes that");
}

fn tools_open(app: &App) -> usize {
    app.blocks
        .iter()
        .filter(|block| matches!(block, Block::Tool(tool) if tool.expanded))
        .count()
}

#[test]
fn the_view_holds_still_and_the_way_back_is_where_it_was() {
    let mut reader = Reader::new(&long(30), 1, TranscriptVerbosity::Condensed);
    reader.app.input.insert("a draft");
    reader.press(KeyCode::PageUp, NONE);
    reader.press(KeyCode::PageUp, NONE);
    let before = reader.rows();
    reader.browses();
    for _ in 0..12 {
        reader.keys(&[KeyCode::Up]);
    }
    assert_ne!(reader.rows()[2..12], before[2..12]);
    reader.keys(&[KeyCode::Esc]);
    assert_eq!(reader.rows(), before, "the draft and the place are back");

    // At the newest row it holds still too, and what arrives is counted.
    reader.press(KeyCode::End, CONTROL);
    let following = reader.rows();
    reader.browses();
    for event in long(31).events.split_off(long(30).events.len()) {
        reader.app.apply(StreamItem::Event {
            event: Box::new(event),
            queued_at_unix_us: None,
        });
    }
    assert!(!reader.screen().contains("question 30."));
    assert!(reader.app.unseen > 0);
    reader.keys(&[KeyCode::Esc]);
    assert!(reader.app.follow);
    assert!(reader.screen().contains("question 30."));
    assert_ne!(reader.rows(), following);
}

#[test]
fn a_tall_item_scrolls_under_its_heading_before_the_cursor_leaves_it() {
    let mut log = Log::default();
    let lines: Vec<String> = (0..60).map(|line| format!("- point {line}.")).collect();
    log.turn("asked")
        .reply(None, &format!("The list:\n\n{}", lines.join("\n")), &[])
        .turn("again")
        .reply(None, "Short.", &[]);
    let mut reader = Reader::new(&log, 1, TranscriptVerbosity::Full);
    reader.browses();
    reader.press(KeyCode::Up, SHIFT);
    reader.press(KeyCode::Up, SHIFT);
    reader.keys(&[KeyCode::Down]);
    assert!(reader.at()[0].contains("The list:"), "{:?}", reader.at());
    for _ in 0..3 {
        reader.keys(&[KeyCode::Down]);
        let at = reader.at();
        assert!(at[0].contains("The list:"), "the heading stays: {at:?}");
    }
    let mut steps = 0;
    while !reader.at()[0].contains("again") {
        reader.keys(&[KeyCode::Down]);
        steps += 1;
        assert!(steps < 12, "{}", reader.screen());
    }
    // Upwards it begins with the last rows.
    reader.keys(&[KeyCode::Up]);
    assert!(reader.screen().contains("point 59."), "{}", reader.screen());
}

#[test]
fn copying_takes_all_of_what_the_cursor_is_on() {
    let mut reader = Reader::new(&two_turns(), 1, TranscriptVerbosity::Full);
    reader.browses();
    let copied = |reader: &mut Reader| match reader.press(KeyCode::Char('c'), NONE) {
        Action::Copy(copying) => (copying.what, copying.text),
        other => panic!("it copies: {other:?}"),
    };
    let reply = ("the reply", "The second answer.".to_owned());
    assert_eq!(copied(&mut reader), reply);
    reader.keys(&[KeyCode::Up]);
    let (what, output) = copied(&mut reader);
    assert!(what == "the output" && output.contains("c printed"));
    reader.press(KeyCode::Up, SHIFT);
    let message = ("the message", "the second question".to_owned());
    assert_eq!(copied(&mut reader), message);
}

/// Typing at the transcript is no way to write a prompt, and nothing there stops the turn.
#[test]
fn letters_stay_out_of_the_prompt_and_escape_never_stops_the_turn() {
    let mut log = two_turns();
    log.turn("a third").reply(None, "", &["d"]).call_starts("d");
    let mut reader = Reader::new(&log, 1, TranscriptVerbosity::Condensed);
    assert!(reader.app.status.busy());
    reader.browses();
    reader.types("xyz");
    assert_eq!(reader.app.input.text(), "");
    assert!(matches!(reader.press(KeyCode::Esc, NONE), Action::None));
    assert!(!reader.app.browses());
    assert!(reader.app.status.busy());
}

#[test]
fn a_search_goes_to_the_newest_match_and_round() {
    let mut reader = Reader::new(&long(30), 1, TranscriptVerbosity::Condensed);
    reader.browses();
    reader.types("/ANSWER 1");
    assert_eq!(reader.at(), ["● Answer 19."]);
    let said = reader.screen();
    assert!(said.contains("11 of 11"), "{said}");
    reader.keys(&[KeyCode::Enter]);
    reader.types("N");
    assert_eq!(reader.at(), ["● Answer 18."]);
    reader.types("nn");
    assert_eq!(reader.at(), ["● Answer 1."], "it goes round");
    assert!(reader.screen().contains("1 of 11"));
    reader.keys(&[KeyCode::Esc]);
    assert!(reader.app.browses(), "the search ends first");
    assert!(!reader.screen().contains("1 of 11"));
    reader.keys(&[KeyCode::Esc]);
    assert!(!reader.app.browses());
}

#[test]
fn a_search_opens_what_holds_the_match_and_closes_it_after() {
    let mut reader = Reader::new(&two_turns(), 1, TranscriptVerbosity::Condensed);
    reader.browses();
    reader.types("/do b");
    assert!(reader.at()[0].contains("Doing b"), "{:?}", reader.at());
    reader.press(KeyCode::Char('u'), CONTROL);
    reader.types("first answer");
    assert_eq!(reader.at(), ["● The first answer."]);
    assert_eq!(tools_open(&reader.app), 0, "it opened that itself");
    reader.press(KeyCode::Char('u'), CONTROL);
    reader.types("nowhere to be found");
    let said = reader.screen();
    assert!(said.contains("Nothing found"), "{said}");
    reader.keys(&[KeyCode::Enter]);
    assert!(reader.app.browses());
}

#[test]
fn a_search_goes_on_in_the_pages_that_come() {
    let log = long(60);
    let cut = log.next() / 2;
    let mut reader = Reader::new(&log, cut, TranscriptVerbosity::Condensed);
    reader.browses();
    reader.types("/answer 3.");
    assert!(!reader.screen().contains("Answer 3."));
    let (end, _) = reader.app.older_wanted().expect("it looks further");
    let page = log.between(1, usize::try_from(end).expect("a number"));
    reader.app.older_asked(end);
    reader.app.older_came(end, Some(page));
    reader.rows();
    assert_eq!(reader.at(), ["● Answer 3."]);
    assert!(reader.app.older_wanted().is_none());
}

#[test]
fn a_click_opens_an_item_from_the_prompt_and_closes_it() {
    let mut reader = Reader::new(&two_turns(), 1, TranscriptVerbosity::Condensed);
    assert!(reader.click("Ran 2 commands"));
    assert!(!reader.app.browses(), "the keyboard stays with the prompt");
    assert!(reader.screen().contains("do b"));
    assert!(reader.click("Ran 2 commands"));
    assert!(!reader.screen().contains("do b"));
    assert!(!reader.click("Completed"), "that is no item");

    reader.browses();
    assert!(reader.click("the first question"));
    assert_eq!(
        reader.at(),
        ["◆ the first question"],
        "the cursor goes along"
    );
}

/// Only the thought over a reply opens, so its words take no click.
#[test]
fn a_click_opens_the_thought_of_a_reply_and_not_its_words() {
    let mut log = Log::default();
    log.turn("the question")
        .reply(Some(3_000), "The answer.\n\nIts end.", &[])
        .turn_ends("the question", TurnReason::Completed);
    let mut reader = Reader::new(&log, 1, TranscriptVerbosity::Full);
    assert!(!reader.click("The answer."));
    assert!(!reader.click("Its end."));
    assert!(!reader.screen().contains("weighing it"));

    assert!(reader.click("Thought for"));
    assert!(reader.screen().contains("weighing it"));
    assert!(!reader.click("Its end."));
    assert!(reader.screen().contains("weighing it"));
    assert!(reader.click("weighing it"));
    assert!(!reader.screen().contains("weighing it"));

    reader.browses();
    reader.keys(&[KeyCode::Up]);
    assert!(reader.click("Its end."), "the cursor goes there");
    let at = reader.at().join(" ");
    assert!(
        at.contains("Thought for") && at.contains("Its end."),
        "the cursor is on all of it: {at}"
    );
    assert!(!reader.screen().contains("weighing it"));
}

#[test]
fn a_click_on_the_first_row_goes_to_the_message_it_names() {
    let mut log = Log::default();
    log.turn("asked long ago")
        .reply(None, &"A paragraph.\n\n".repeat(40), &[]);
    let mut reader = Reader::new(&log, 1, TranscriptVerbosity::Condensed);
    let first = reader.rows()[1].clone();
    assert!(
        first.contains("asked long ago") && first.contains('↑'),
        "{first}"
    );
    assert!(reader.click("asked long ago"));
    assert!(!reader.app.follow);
    let first = reader.rows()[1].clone();
    assert!(!first.contains('↑'), "{first}");
}

/// The row for more above is no news when only a blank row is there.
#[test]
fn the_first_item_is_shown_with_nothing_above_it() {
    let mut reader = Reader::new(&long(30), 1, TranscriptVerbosity::Condensed);
    reader.browses();
    for _ in 0..70 {
        reader.keys(&[KeyCode::Up]);
    }
    assert_eq!(reader.at(), ["◆ question 0."]);
    let rows = reader.rows();
    assert!(!rows[1].contains('⋯'), "{}", rows.join("\n"));
}

/// A space of more than one byte ends a word as any other does.
#[test]
fn a_word_of_the_search_goes_whatever_space_is_before_it() {
    for space in ['\u{3000}', '\u{a0}', ' '] {
        let mut log = Log::default();
        log.turn("asked").reply(None, "An answer.", &[]);
        let mut reader = Reader::new(&log, 1, TranscriptVerbosity::Full);
        reader.browses();
        reader.types("/");
        reader.types(&format!("one{space}two"));
        reader.press(KeyCode::Char('w'), CONTROL);
        let find = reader.app.find().expect("a search");
        assert_eq!(find.text.text(), format!("one{space}"), "{space:?}");
        reader.press(KeyCode::Char('u'), CONTROL);
        assert_eq!(reader.app.find().expect("a search").text.text(), "");
    }
}

/// The key that recalls a line moves the cursor of the transcript there.
#[test]
fn a_line_given_back_while_reading_names_no_key() {
    let mut log = Log::default();
    log.turn("asked").reply(None, "An answer.", &[]);
    let mut reader = Reader::new(&log, 1, TranscriptVerbosity::Full);
    assert!(reader.app.recall_key().is_some() || reader.app.up_key().is_none());
    reader.browses();
    assert_eq!(reader.app.recall_key(), None);
}
