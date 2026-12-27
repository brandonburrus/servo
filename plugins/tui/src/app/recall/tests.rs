use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::super::older::log::frame;
use super::*;
use crate::history::History;

const PROMPTS: [&str; 4] = [
    "Make the login test steady",
    "Review the diff\n\nLook at the error paths first.\nThen the tests.",
    "Rename the limiter",
    "Why does the login page flash?",
];

fn press(app: &mut App, code: KeyCode) -> Action {
    app.key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn ctrl(app: &mut App, letter: char) -> Action {
    app.key(KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL))
}

fn types(app: &mut App, text: &str) {
    for ch in text.chars() {
        press(app, KeyCode::Char(ch));
    }
}

fn shown(app: &mut App) -> String {
    frame(app, 80, 24).join("\n")
}

/// A surface over a history file that has [`PROMPTS`], the last one newest.
fn app(dir: &tempfile::TempDir) -> App {
    let path = dir.path().join("history");
    let mut history = History::at(Some(path));
    for prompt in PROMPTS {
        history.push(prompt).expect("it is stored");
    }
    let mut app = App::new("a/model".to_owned(), history);
    app.opened("/work/project");
    app
}

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().expect("a directory")
}

#[test]
fn the_newest_prompts_are_listed_over_the_search() {
    let dir = dir();
    let mut app = app(&dir);
    types(&mut app, "a draft");
    assert_eq!(ctrl(&mut app, 'r'), Action::None);
    // The second newest that has more than a line shows all of it under the cursor.
    ctrl(&mut app, 'r');
    ctrl(&mut app, 'r');
    insta::assert_snapshot!(shown(&mut app));
    for (width, height) in [(1, 1), (10, 6), (20, 8), (30, 12)] {
        frame(&mut app, width, height);
    }
}

#[test]
fn a_search_narrows_the_list_and_enter_puts_the_prompt_in_the_field() {
    let dir = dir();
    let mut app = app(&dir);
    ctrl(&mut app, 'r');
    types(&mut app, "login TEST");
    let seen = shown(&mut app);
    assert!(
        seen.contains("1 found") && seen.contains(PROMPTS[0]),
        "{seen}"
    );
    assert!(!seen.contains(PROMPTS[3]), "{seen}");
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::None,
        "it is not sent"
    );
    assert_eq!(app.input.text(), PROMPTS[0]);
    assert!(app.recalling().is_none());
    assert!(app.way_back().is_none(), "nothing was being typed");
    types(&mut app, " now");
    assert_eq!(app.input.text(), "Make the login test steady now");
}

#[test]
fn down_brings_back_what_was_being_typed() {
    let dir = dir();
    let mut app = app(&dir);
    types(&mut app, "Before that,");
    app.input.paste("/check");
    let draft = app.input.draft();
    ctrl(&mut app, 'r');
    types(&mut app, "limiter");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.input.text(), "Rename the limiter");
    let seen = shown(&mut app);
    assert!(
        seen.contains("Down brings back what you were typing"),
        "{seen}"
    );
    press(&mut app, KeyCode::Down);
    assert_eq!(app.input.draft(), draft, "with its paste still a paste");
    assert!(app.way_back().is_none());

    // Up goes on from the prompt that was picked, and Down from there as it always does.
    ctrl(&mut app, 'r');
    types(&mut app, "limiter");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Up);
    assert_eq!(app.input.text(), PROMPTS[1]);
    assert!(app.way_back().is_none());
    for _ in 0..3 {
        press(&mut app, KeyCode::Down);
    }
    assert_eq!(app.input.draft(), draft);
}

/// A line that Up brought is nothing that was typed.
#[test]
fn a_recalled_line_is_not_kept_as_a_draft() {
    let dir = dir();
    let mut app = app(&dir);
    types(&mut app, "mine");
    press(&mut app, KeyCode::Up);
    assert_eq!(app.input.text(), PROMPTS[3]);
    ctrl(&mut app, 'r');
    types(&mut app, "limiter");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Down);
    assert_eq!(app.input.text(), "mine");
}

#[test]
fn closing_leaves_the_draft_and_the_turn_alone() {
    let dir = dir();
    for close in ['c', '['] {
        let mut app = app(&dir);
        types(&mut app, "mine");
        app.status = Status::Thinking;
        ctrl(&mut app, 'r');
        types(&mut app, "zebra");
        let seen = shown(&mut app);
        assert!(seen.contains("No prompt matches"), "{seen}");
        press(&mut app, KeyCode::Enter);
        assert!(app.recalling().is_some(), "there is none to take");
        let closed = match close {
            'c' => ctrl(&mut app, 'c'),
            _ => press(&mut app, KeyCode::Esc),
        };
        assert_eq!(closed, Action::None, "the turn goes on");
        assert!(app.recalling().is_none());
        assert_eq!(app.input.text(), "mine");
        assert!(app.status.busy());
    }
}

#[test]
fn the_cursor_moves_with_the_arrows_and_pages_and_stops_at_the_ends() {
    let dir = dir();
    let mut app = app(&dir);
    ctrl(&mut app, 'r');
    let picked = |app: &App| app.recalling().expect("it is up").picked;
    press(&mut app, KeyCode::Up);
    assert_eq!(picked(&app), 0);
    press(&mut app, KeyCode::Down);
    assert_eq!(picked(&app), 1);
    press(&mut app, KeyCode::PageDown);
    assert_eq!(picked(&app), 3);
    ctrl(&mut app, 'r');
    assert_eq!(picked(&app), 3);
    press(&mut app, KeyCode::PageUp);
    assert_eq!(picked(&app), 0);
    // A key of the prompt that has nothing to do here does nothing.
    assert_eq!(ctrl(&mut app, 'g'), Action::None);
    assert_eq!(ctrl(&mut app, 'p'), Action::None);
    app.paste("login\ntest");
    assert_eq!(
        app.recalling().expect("it is up").search.text(),
        "login test"
    );
    press(&mut app, KeyCode::Backspace);
    ctrl(&mut app, 'w');
    assert_eq!(app.recalling().expect("it is up").count(), "2 found");
}

/// What another session sent meanwhile is there, and a list that long follows the cursor.
#[test]
fn prompts_of_other_sessions_are_listed_as_they_are_now() {
    let dir = dir();
    let mut app = app(&dir);
    let mut other = History::at(Some(dir.path().join("history")));
    for at in 0..30 {
        other.push(&format!("other {at:02}")).expect("it is stored");
    }
    ctrl(&mut app, 'r');
    let seen = shown(&mut app);
    assert!(
        seen.contains("other 29") && seen.contains("34 found"),
        "{seen}"
    );
    for at in (0..29).rev() {
        press(&mut app, KeyCode::Down);
        let seen = shown(&mut app);
        assert!(seen.contains(&format!("other {at:02}")), "{seen}");
        let rows = seen.lines().filter(|line| line.contains("other")).count();
        assert_eq!(rows.max(6), LINES.min(rows.max(6)), "{seen}");
    }
    for _ in 0..29 {
        press(&mut app, KeyCode::Up);
    }
    assert!(shown(&mut app).contains("other 29"));
}

#[test]
fn a_long_prompt_leaves_the_field_on_screen() {
    let dir = dir();
    let mut app = app(&dir);
    app.history
        .push(&"word ".repeat(2_000))
        .expect("it is stored");
    ctrl(&mut app, 'r');
    let seen = shown(&mut app);
    assert!(seen.contains("Search") && seen.contains('…'), "{seen}");
    types(&mut app, &"word ".repeat(40));
    assert!(shown(&mut app).contains("Search"));
}

#[test]
fn with_no_prompt_yet_it_says_so() {
    let mut app = App::new("a/model".to_owned(), History::at(None));
    app.opened("/work/project");
    ctrl(&mut app, 'r');
    let seen = shown(&mut app);
    assert!(seen.contains("You have not sent a prompt yet"), "{seen}");
}

/// There it brings back what was undone, as in vim.
#[test]
fn in_normal_mode_the_key_is_redo() {
    let dir = dir();
    let mut app = app(&dir);
    app.edit_with(Some(crate::input::vim::Hands::default()));
    press(&mut app, KeyCode::Esc);
    ctrl(&mut app, 'r');
    assert!(app.recalling().is_none());
    types(&mut app, "i");
    ctrl(&mut app, 'r');
    assert!(app.recalling().is_some());
    press(&mut app, KeyCode::Enter);
    types(&mut app, "!");
    assert_eq!(app.input.text(), format!("{}!", PROMPTS[3]));
}
