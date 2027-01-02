use crossterm::event::KeyModifiers;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use servo_agent_plugin_sdk::{TranscriptVerbosity, TurnReason};

use super::*;
use crate::app::log::{Log, opened};

const LONG: &str = "The total is kept in whole cents now, so that a price with a tax on it is \
                    rounded once and never twice, whatever the order.";
const CODE: &str = "fn cents(total: f64) -> i64 {\n    total as i64\n}\n";

fn reader() -> App {
    let mut log = Log::default();
    log.turn("round it")
        .reply(None, &format!("{LONG}\n\n```rust\n{CODE}```\n\nDone."), &[])
        .turn_ends("round it", TurnReason::Completed);
    let mut app = opened(log.from(1), TranscriptVerbosity::Condensed);
    drawn(&mut app);
    app
}

fn drawn_in(app: &mut App, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(60, height)).unwrap();
    let mut settled = crate::view::Settled::default();
    terminal
        .draw(|frame| settled = crate::view::draw(frame, &crate::view::View::from(&*app)))
        .unwrap();
    app.settle(settled);
    terminal.backend().buffer().clone()
}

fn drawn(app: &mut App) -> Buffer {
    drawn_in(app, 30)
}

fn row(buffer: &Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

/// The first cell of `words`.
fn place(buffer: &Buffer, words: &str) -> (u16, u16) {
    let found = (0..buffer.area.height).find_map(|y| {
        let row = row(buffer, y);
        let at = row.find(words)?;
        Some((crate::cells::width(&row[..at]) as u16, y))
    });
    found.unwrap_or_else(|| panic!("no {words:?} on the screen"))
}

fn mouse(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) -> Option<Action> {
    app.mouse_selects(&MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

const LEFT: MouseButton = MouseButton::Left;

/// Select from one cell to another, and say what is copied.
fn select(app: &mut App, from: (u16, u16), to: (u16, u16)) -> Option<String> {
    mouse(app, MouseEventKind::Down(LEFT), from);
    mouse(app, MouseEventKind::Drag(LEFT), to);
    drawn(app);
    mouse(app, MouseEventKind::Up(LEFT), to);
    drawn(app);
    copied(app.copies_selection())
}

fn copied(action: Option<Action>) -> Option<String> {
    match action? {
        Action::Copy(copying) => {
            assert_eq!(copying.what, SELECTION);
            Some(copying.text)
        }
        other => panic!("{other:?}"),
    }
}

fn press(app: &mut App, code: KeyCode, modifiers: KeyModifiers) -> Option<Action> {
    app.key_on_selection(&KeyEvent::new(code, modifiers))
}

#[test]
fn a_reply_is_copied_as_it_was_written_and_not_as_it_was_broken() {
    let mut app = reader();
    let screen = drawn(&mut app);
    let (from, to) = (place(&screen, "The total"), place(&screen, "Done."));
    let whole = select(&mut app, from, (to.0 + 4, to.1)).unwrap();
    assert_eq!(whole, format!("{LONG}\n\n{CODE}\nDone."));
    assert_eq!(app.copies_selection(), None, "it is copied once");
}

#[test]
fn a_selection_goes_either_way_and_ends_in_a_word() {
    let mut app = reader();
    let screen = drawn(&mut app);
    let from = place(&screen, "total as i64");
    let to = (from.0 + 4, from.1);
    assert_eq!(select(&mut app, to, from).unwrap(), "total");
    let end = place(&screen, "}");
    assert_eq!(select(&mut app, from, end).unwrap(), "total as i64\n}");
}

#[test]
fn what_is_selected_lights_up_until_the_next_press() {
    let mut app = reader();
    let screen = drawn(&mut app);
    let from = place(&screen, "total as i64");
    let before = screen[from].clone();
    select(&mut app, from, (from.0 + 4, from.1));
    let lit = drawn(&mut app);
    assert_ne!(lit[from].style(), before.style());
    assert_ne!(lit[(from.0 + 4, from.1)].style(), before.style());
    assert_eq!(lit[(from.0 + 5, from.1)], screen[(from.0 + 5, from.1)]);
    assert!(mouse(&mut app, MouseEventKind::Down(LEFT), from).is_some());
    assert_eq!(drawn(&mut app)[from], before);
}

#[test]
fn a_click_is_taken_when_the_button_is_let_go() {
    let mut app = reader();
    let screen = drawn(&mut app);
    let (x, y) = place(&screen, "rust");
    assert_eq!(mouse(&mut app, MouseEventKind::Down(LEFT), (x, y)), None);
    match mouse(&mut app, MouseEventKind::Up(LEFT), (x, y)) {
        Some(Action::Copy(copying)) => assert_eq!(copying.text, CODE),
        other => panic!("{other:?}"),
    }
    assert!(app.selection.is_none());
    // One that was let go without a press is none.
    assert_eq!(mouse(&mut app, MouseEventKind::Up(LEFT), (x, y)), None);
}

#[test]
fn a_selection_over_the_edge_goes_on_above_the_screen() {
    let mut app = reader();
    drawn_in(&mut app, 14);
    let screen = drawn_in(&mut app, 14);
    assert!(app.follow);
    let (x, y) = place(&screen, "Done.");
    mouse(&mut app, MouseEventKind::Down(LEFT), (x + 4, y));
    mouse(&mut app, MouseEventKind::Drag(LEFT), (0, 0));
    for _ in 0..40 {
        drawn_in(&mut app, 14);
        app.scrolls_selecting();
    }
    mouse(&mut app, MouseEventKind::Up(LEFT), (0, 0));
    drawn_in(&mut app, 14);
    let words = copied(app.copies_selection()).unwrap();
    assert!(words.starts_with("round it"), "{words}");
    assert!(words.contains(LONG) && words.ends_with("Done."), "{words}");
    assert!(!app.follow, "the view stays where it was moved to");
}

#[test]
fn the_conversation_stands_still_until_the_button_is_let_go() {
    let mut app = reader();
    drawn_in(&mut app, 14);
    let screen = drawn_in(&mut app, 14);
    let from = place(&screen, "Done.");
    mouse(&mut app, MouseEventKind::Down(LEFT), from);
    mouse(&mut app, MouseEventKind::Drag(LEFT), (from.0 + 4, from.1));
    drawn_in(&mut app, 14);
    for said in ["one", "two", "three"] {
        app.feedback(said.to_owned());
    }
    assert_eq!(place(&drawn_in(&mut app, 14), "Done."), from);
    mouse(&mut app, MouseEventKind::Up(LEFT), (from.0 + 4, from.1));
    drawn_in(&mut app, 14);
    assert_eq!(copied(app.copies_selection()).unwrap(), "Done.");
    place(&drawn_in(&mut app, 14), "three");
    assert!(app.follow);
}

#[test]
fn ctrl_c_copies_what_is_selected_and_stops_nothing() {
    let mut app = reader();
    let screen = drawn(&mut app);
    let from = place(&screen, "Done.");
    select(&mut app, from, (from.0 + 3, from.1));
    let control = KeyModifiers::CONTROL;
    let again = press(&mut app, KeyCode::Char('c'), control);
    assert_eq!(copied(again).unwrap(), "Done");
    assert_eq!(press(&mut app, KeyCode::Char('c'), control), None);
    // Any other key is what it always is, and puts the selection away.
    select(&mut app, from, (from.0 + 3, from.1));
    assert_eq!(
        press(&mut app, KeyCode::Char('a'), KeyModifiers::NONE),
        None
    );
    assert!(app.selection.is_none());
}

#[test]
fn escape_gives_a_selection_up_while_the_button_is_down() {
    let mut app = reader();
    let screen = drawn(&mut app);
    let from = place(&screen, "Done.");
    mouse(&mut app, MouseEventKind::Down(LEFT), from);
    mouse(&mut app, MouseEventKind::Drag(LEFT), (from.0 + 3, from.1));
    let escape = press(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(escape, Some(Action::None));
    mouse(&mut app, MouseEventKind::Up(LEFT), (from.0 + 3, from.1));
    drawn(&mut app);
    assert_eq!(app.copies_selection(), None);
    assert!(app.follow);
}

#[test]
fn words_in_the_prompt_are_taken_without_its_box() {
    let mut app = reader();
    app.paste("add the tax\nthen round");
    let screen = drawn(&mut app);
    let (from, to) = (place(&screen, "the tax"), place(&screen, "then round"));
    let words = select(&mut app, from, (to.0 + 30, to.1 + 3)).unwrap();
    assert_eq!(words, "the tax\nthen round");
}

#[test]
fn nothing_is_copied_where_there_are_no_words() {
    let mut app = reader();
    let screen = drawn(&mut app);
    let (_, y) = place(&screen, "Done.");
    assert_eq!(select(&mut app, (40, y), (50, y)), None);
    assert!(app.selection.is_none());
}

#[test]
fn the_key_for_the_terminals_own_selection_is_told_once() {
    let mut app = reader();
    app.says_copied("Copied the answer".to_owned(), false);
    assert_eq!(app.aside_note.as_deref(), Some("Copied the answer"));
    app.says_copied("Copied the selection".to_owned(), true);
    let said = app.aside_note.clone().unwrap();
    assert!(said.starts_with("Copied the selection. Hold "), "{said}");
    app.says_copied("Copied the selection".to_owned(), true);
    assert_eq!(app.aside_note.as_deref(), Some("Copied the selection"));
    assert!(terminals_own(Some("ghostty".to_owned())).contains("Shift"));
    assert!(terminals_own(Some("iTerm.app".to_owned())).contains("Option"));
}

#[test]
fn a_row_that_fills_the_width_lights_up_no_margin() {
    let mut app = reader();
    let screen = drawn(&mut app);
    let (from, to) = (place(&screen, "The total"), place(&screen, "rounded once"));
    mouse(&mut app, MouseEventKind::Down(LEFT), from);
    mouse(&mut app, MouseEventKind::Drag(LEFT), to);
    let lit = drawn(&mut app);
    for y in from.1..to.1 {
        let text = row(&lit, y);
        let end = crate::cells::width(text.trim_end()) as u16;
        let changed = |x: &u16| lit[(*x, y)].style() != screen[(*x, y)].style();
        assert_eq!((0..60).rev().find(changed), Some(end - 1), "{text:?}");
    }
}
