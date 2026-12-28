use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_sdk::palette::Theme;
use servo_agent_sdk::protocol::QuestionSection;

use super::*;

const WIDTH: u16 = 70;

fn field(name: &str, value: &str, warns: bool) -> QuestionLine {
    QuestionLine::Field {
        name: name.to_owned(),
        value: value.to_owned(),
        warns,
    }
}

fn text(text: &str) -> QuestionLine {
    QuestionLine::Text {
        text: text.to_owned(),
    }
}

/// A page of `lines` lines of a task, with an end to look for.
fn page(lines: usize) -> ReadFirst {
    let task: Vec<_> = (1..=lines).map(|n| format!("step {n}")).collect();
    let sections = vec![
        QuestionSection::new("Task", vec![text(&task.join("\n"))]),
        QuestionSection::new(
            "What it may do",
            vec![
                field("Folder", "~/servo", false),
                field("Commands", "Runs every command", true),
            ],
        ),
    ];
    asking(sections)
}

fn asking(sections: Vec<QuestionSection>) -> ReadFirst {
    let path = vec!["Proposed automation".to_owned(), "triage".to_owned()];
    let choices = ["Save and turn on", "Save", "No"].map(str::to_owned);
    let page = QuestionPage::new(path, "Say what needs me", sections);
    ReadFirst::of(page, choices.to_vec())
}

fn screen(reading: &ReadFirst, width: u16, height: u16) -> Vec<String> {
    let palette = Palette::new(Theme::dark(), true, false);
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a terminal");
    let drawn = terminal
        .draw(|frame| draw(frame, frame.area(), reading, true, &palette))
        .expect("drawn");
    let rows = drawn.buffer.content().chunks(width as usize);
    rows.map(|row| row.iter().map(ratatui::buffer::Cell::symbol).collect())
        .collect()
}

fn press(reading: &ReadFirst, code: KeyCode) {
    let key = KeyEvent::new(code, KeyModifiers::NONE);
    reading.key(&Keymap::default(), &key);
}

/// Where `label` is on `rows`, as a cell of the screen.
fn spot(rows: &[String], label: &str) -> (u16, u16) {
    let found = rows.iter().enumerate().find_map(|(y, row)| {
        let at = row.find(label)?;
        Some((row[..at].chars().count() as u16, y as u16))
    });
    found.unwrap_or_else(|| panic!("no {label:?} in\n{}", rows.join("\n")))
}

#[test]
fn a_short_page_is_read_as_soon_as_it_is_drawn() {
    let reading = page(2);
    assert!(!reading.is_read(), "nobody has seen it yet");
    let rows = screen(&reading, WIDTH, 24).join("\n");
    assert!(reading.is_read());
    for said in [
        "Proposed automation",
        "Say what needs me",
        "step 2",
        "~/servo",
    ] {
        assert!(rows.contains(said), "{said}:\n{rows}");
    }
    assert!(!rows.contains(FIRST) && !rows.contains(" of "), "{rows}");
}

/// Nothing but the last choice can be reached before the end was on screen, by key or click.
#[test]
fn a_long_page_holds_its_choices_back_until_its_end_was_on_screen() {
    let reading = page(40);
    let rows = screen(&reading, WIDTH, 16);
    assert!(rows.join("\n").contains(FIRST), "{}", rows.join("\n"));
    assert_eq!(reading.pick(), 2);
    press(&reading, KeyCode::Left);
    assert_eq!(reading.pick(), 2, "nothing else can be taken yet");
    let (x, y) = spot(&rows, "Save and turn on");
    assert!(!reading.click(x, y));
    assert_eq!(reading.pick(), 2);

    press(&reading, KeyCode::End);
    let rows = screen(&reading, WIDTH, 16);
    assert!(reading.is_read());
    assert!(!rows.join("\n").contains(FIRST));
    for at in [1, 0, 0] {
        press(&reading, KeyCode::Left);
        assert_eq!(reading.pick(), at);
    }
    press(&reading, KeyCode::Tab);
    assert_eq!(reading.pick(), 1);

    // Going back up does not take it away again.
    press(&reading, KeyCode::Home);
    screen(&reading, WIDTH, 16);
    assert!(reading.is_read());
}

#[test]
fn a_click_selects_and_the_next_one_answers() {
    let reading = page(1);
    let rows = screen(&reading, WIDTH, 24);
    let (x, y) = spot(&rows, "Save and turn on");
    assert!(!reading.click(x, y), "the first one only selects");
    assert_eq!(reading.pick(), 0);
    assert!(reading.click(x, y));
    assert!(!reading.click(0, 0), "nothing is there");
}

#[test]
fn the_page_moves_by_lines_and_pages_and_stops_at_its_ends() {
    let reading = page(60);
    screen(&reading, WIDTH, 16);
    let at = || reading.scroll.get();
    let steps = [
        (KeyCode::Up, 0),
        (KeyCode::Down, 1),
        (KeyCode::Char('j'), 2),
        (KeyCode::Char('k'), 1),
        (KeyCode::Char(' '), 10),
        (KeyCode::Home, 0),
        (KeyCode::PageDown, 9),
        (KeyCode::Char('x'), 9),
    ];
    for (code, place) in steps {
        press(&reading, code);
        assert_eq!(at(), place, "after {code:?}");
    }
    let held = KeyEvent::new(KeyCode::Down, KeyModifiers::ALT);
    reading.key(&Keymap::default(), &held);
    assert_eq!(at(), 9, "a key that is held with another is not a step");
    press(&reading, KeyCode::End);
    assert_eq!(at(), reading.furthest.get());
    assert!(!reading.scroll_by(true, 1));
    assert!(reading.scroll_by(false, 3));
}

/// A window that shows nothing of it does not count as having shown it.
#[test]
fn a_window_too_small_for_it_reads_nothing() {
    for (width, height) in [(WIDTH, 6), (11, 24)] {
        let reading = page(1);
        let rows = screen(&reading, width, height).join("\n");
        assert!(rows.contains("Make the"), "{rows}");
        assert!(!reading.is_read());
    }
}

#[test]
fn a_change_shows_its_lines_with_their_signs() {
    let removed = QuestionLine::Removed {
        text: "on: every day".to_owned(),
    };
    let added = QuestionLine::Added {
        text: "on: every hour".to_owned(),
    };
    let note = QuestionLine::Note {
        text: "The old one runs until then.".to_owned(),
    };
    let reading = asking(vec![
        QuestionSection::new("What is different", vec![removed, added, note]),
        QuestionSection::new("Task", vec![text("Look")]),
    ]);
    let rows = screen(&reading, WIDTH, 24);
    let (_, removed) = spot(&rows, "- on: every day");
    let (_, added) = spot(&rows, "+ on: every hour");
    let (_, note) = spot(&rows, "The old one");
    assert_eq!((added, note), (removed + 1, removed + 2));
}

/// What would hide from the reader, or act on the terminal, stands as its escape. What this
/// version does not know is said to be missing.
#[test]
fn nothing_on_the_page_can_hide() {
    let reading = asking(vec![QuestionSection::new(
        "Task",
        vec![text("one\u{1b}[2K\ntwo\u{202e}"), QuestionLine::Unknown],
    )]);
    let rows = screen(&reading, WIDTH, 24).join("\n");
    assert!(rows.contains("one\\u{1b}[2K"), "{rows}");
    assert!(rows.contains("two\\u{202e}"), "{rows}");
    assert!(rows.contains("Not shown"), "{rows}");
}
