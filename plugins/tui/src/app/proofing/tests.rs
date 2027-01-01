use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use super::super::log::frame;
use super::super::{Action, App};
use crate::history::History;

const LINE: &str = "I recieve it, then seperate it";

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

fn started(home: &tempfile::TempDir) -> App {
    let history = History::at(Some(home.path().join("history")));
    let mut app = App::new("a/model".to_owned(), history);
    app.look.spelling = true;
    app
}

/// A surface with [`LINE`] in its field, which has read the dictionary.
fn written(home: &tempfile::TempDir) -> App {
    let mut app = started(home);
    types(&mut app, LINE);
    shown(&mut app);
    let until = Instant::now() + Duration::from_secs(20);
    while !app.proof.came() {
        assert!(Instant::now() < until, "the dictionary never came");
        std::thread::sleep(Duration::from_millis(5));
    }
    app
}

fn home() -> tempfile::TempDir {
    tempfile::tempdir().expect("a home")
}

#[test]
fn the_key_offers_what_the_word_before_the_cursor_may_be() {
    let home = home();
    let mut app = written(&home);
    assert!(shown(&mut app).contains("Spelling"), "the key is taught");
    ctrl(&mut app, 's');
    let screen = shown(&mut app);
    assert!(screen.contains("─ seperate ─"), "{screen}");
    assert!(screen.contains("Add to my words") && screen.contains("Replace"));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.input.text(), "I recieve it, then separate it");
    assert_eq!(
        app.input.cursor(),
        app.input.text().len(),
        "it stays at the end"
    );
    // The other one is further back.
    ctrl(&mut app, 's');
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.input.text(), "I receive it, then separate it");
    ctrl(&mut app, 's');
    assert!(shown(&mut app).contains("No misspelled words"));
}

#[test]
fn the_key_goes_on_to_the_other_words_and_esc_closes_the_list() {
    let home = home();
    let mut app = written(&home);
    let up = |app: &App| app.spells().and_then(|menu| menu.word().map(str::to_owned));
    for word in ["seperate", "recieve", "seperate"] {
        ctrl(&mut app, 's');
        assert_eq!(up(&app).as_deref(), Some(word));
    }
    press(&mut app, KeyCode::Esc);
    assert_eq!(up(&app), None);
    assert_eq!(app.input.text(), LINE);
    ctrl(&mut app, 's');
    assert!(up(&app).is_some(), "it opens again");
    types(&mut app, "!");
    assert_eq!(up(&app), None, "the person writes on");
}

#[test]
fn a_word_that_is_added_is_not_marked_again() {
    let home = home();
    let mut app = written(&home);
    ctrl(&mut app, 's');
    press(&mut app, KeyCode::Up);
    for _ in 0..super::ROWS {
        press(&mut app, KeyCode::Down);
    }
    assert!(shown(&mut app).contains("Add "));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.input.text(), LINE);
    assert_eq!(app.misspelled().len(), 1);
    assert!(shown(&mut app).contains("Added seperate to your words"));
    let kept = std::fs::read_to_string(home.path().join(super::ADDED));
    assert_eq!(kept.expect("it is kept"), "seperate\n");
}

#[test]
fn a_click_on_a_misspelled_word_opens_its_list() {
    let home = home();
    let mut app = written(&home);
    let rows = frame(&mut app, 80, 24);
    let (row, column) = (rows.iter().enumerate())
        .find_map(|(y, row)| Some((y, row[..row.find("recieve")?].chars().count())))
        .expect("the word is drawn");
    app.mouse(&MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: column as u16 + 2,
        row: row as u16,
        modifiers: KeyModifiers::NONE,
    });
    let word = app.spells().and_then(|menu| menu.word().map(str::to_owned));
    assert_eq!(word.as_deref(), Some("recieve"));
}

#[test]
fn nothing_is_read_when_it_is_turned_off() {
    let home = home();
    let mut app = started(&home);
    app.look.spelling = false;
    types(&mut app, LINE);
    shown(&mut app);
    ctrl(&mut app, 's');
    assert!(shown(&mut app).contains("Spelling is turned off"));
    assert!(app.misspelled().is_empty());
}

#[test]
fn the_list_works_with_vim_keys_too() {
    let home = home();
    let mut app = written(&home);
    app.edit_as(servo_agent_plugin_sdk::EditingMode::Vim);
    press(&mut app, KeyCode::Esc);
    ctrl(&mut app, 's');
    assert!(app.spells().is_some());
    press(&mut app, KeyCode::Enter);
    assert!(
        app.input.text().contains("separate"),
        "{}",
        app.input.text()
    );
}
