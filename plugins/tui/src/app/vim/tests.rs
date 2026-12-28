use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use servo_agent_sdk::{Page, PickItem, QuestionId};
use tokio::sync::{mpsc, oneshot};

use super::*;
use crate::agents::Screen;
use crate::app::{Action, Status};
use crate::history::History;
use crate::keymap::Key;
use crate::pager::Pager;
use crate::picker::Picker;

/// A surface with vim editing on.
fn app() -> App {
    let mut app = App::new("a/model".to_owned(), History::at(None));
    app.edit_as(EditingMode::Vim);
    app
}

fn chord(app: &mut App, code: KeyCode, modifiers: KeyModifiers) -> Action {
    app.key(KeyEvent::new(code, modifiers))
}

fn press(app: &mut App, code: KeyCode) -> Action {
    chord(app, code, KeyModifiers::NONE)
}

fn ctrl(app: &mut App, ch: char) -> Action {
    chord(app, KeyCode::Char(ch), KeyModifiers::CONTROL)
}

fn keys(app: &mut App, text: &str) {
    for ch in text.chars() {
        assert_eq!(press(app, KeyCode::Char(ch)), Action::None, "{ch:?}");
    }
}

fn esc(app: &mut App) -> Action {
    press(app, KeyCode::Esc)
}

/// Put `shown` up, on screen for long enough to have been read.
fn up(app: &mut App, shown: Shown) {
    app.show_modal(shown);
    app.modal.as_mut().expect("it is up").standing.stand();
}

fn ask(app: &mut App) -> oneshot::Receiver<String> {
    let (heard, answer) = oneshot::channel();
    let aside = Box::default();
    up(app, Shown::Ask { aside, heard });
    answer
}

#[test]
fn off_a_letter_is_text_and_escape_is_what_it_was() {
    let mut app = App::new("a/model".to_owned(), History::at(None));
    app.edit_as(EditingMode::Default);
    keys(&mut app, "dd");
    chord(&mut app, KeyCode::Char('j'), KeyModifiers::ALT);
    app.status = Status::Thinking;
    assert_eq!(esc(&mut app), Action::Interrupt);
    assert_eq!(app.input.text(), "ddj");
    assert_eq!((app.editing_label(), app.caret()), (None, None));
}

#[test]
fn escape_leaves_insert_before_it_stops_a_turn() {
    let mut app = app();
    app.status = Status::Thinking;
    keys(&mut app, "abc");
    assert_eq!(app.editing_label(), Some("INSERT"));
    assert_eq!(app.caret(), Some(Caret::Bar));
    assert_eq!(esc(&mut app), Action::None);
    assert_eq!(app.editing_label(), Some("NORMAL"));
    assert_eq!(app.caret(), Some(Caret::Block));
    // An unfinished command is dropped first.
    for unfinished in ["2", "d", "g", "f", "t", "di", "2d3"] {
        keys(&mut app, unfinished);
        assert_eq!(esc(&mut app), Action::None, "{unfinished:?}");
        assert_eq!(app.input.text(), "abc");
    }
    assert_eq!(esc(&mut app), Action::Interrupt);
    // And one press of Ctrl+C is enough, from INSERT.
    app.status = Status::Thinking;
    keys(&mut app, "i");
    assert_eq!(ctrl(&mut app, 'c'), Action::Interrupt);
    assert_eq!(app.input.text(), "abc", "the line is kept");
}

#[test]
fn escape_in_normal_does_what_it_does_without_vim() {
    let mut app = app();
    app.set_background_jobs(1);
    esc(&mut app);
    assert!(!app.force_stop);
    esc(&mut app);
    assert!(app.force_stop);
    esc(&mut app);
    assert!(!app.force_stop, "the box's own Esc");
    assert_eq!(app.editing_label(), Some("NORMAL"));
}

#[test]
fn escape_cancels_a_command_at_work_from_either_mode() {
    for normal in [false, true] {
        let mut app = app();
        if normal {
            esc(&mut app);
        }
        app.running = true;
        app.cancellable = true;
        assert_eq!(esc(&mut app), Action::Cancel);
        assert_eq!(app.input.normal(), Some(normal));
    }
}

#[test]
fn escape_closes_the_list_first_and_normal_has_none() {
    let mut app = app();
    app.candidates = vec![crate::menu::Candidate {
        needs_more: false,
        name: "help".to_owned(),
        summary: String::new(),
        aliases: Vec::new(),
        kind: crate::menu::Kind::Command,
        label: None,
        state: None,
    }];
    keys(&mut app, "/he");
    assert!(app.list().is_some());
    esc(&mut app);
    assert!(app.list().is_none());
    assert_eq!(app.editing_label(), Some("INSERT"));
    keys(&mut app, "l");
    assert!(app.list().is_some());
    chord(&mut app, KeyCode::Char('h'), KeyModifiers::ALT);
    assert_eq!(app.editing_label(), Some("NORMAL"));
    assert!(app.list().is_none());
    // So the keys of the list are the field's.
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.input.text(), "/hel");
}

#[test]
fn escape_and_a_letter_sent_as_one_key_are_both() {
    let mut app = app();
    app.status = Status::Thinking;
    keys(&mut app, "ab");
    assert_eq!(
        chord(&mut app, KeyCode::Char('x'), KeyModifiers::ALT),
        Action::None
    );
    assert_eq!(app.input.text(), "a");
    // In NORMAL that Esc interrupts nothing, and still drops what was unfinished.
    keys(&mut app, "d");
    assert_eq!(
        chord(
            &mut app,
            KeyCode::Char('I'),
            KeyModifiers::ALT | KeyModifiers::SHIFT
        ),
        Action::None
    );
    keys(&mut app, "c");
    assert_eq!(app.input.text(), "ca");
    // Ctrl+[ is Esc in every way.
    ctrl(&mut app, '[');
    assert_eq!(app.editing_label(), Some("NORMAL"));
    assert_eq!(ctrl(&mut app, '['), Action::Interrupt);
}

#[test]
fn a_key_a_person_bound_stays_theirs() {
    let mut app = app();
    let mut own = Keymap::default_keys();
    let key = |text| Key::parse(text).expect("a key");
    own[KeyAction::LineStart as usize] = vec![key("ctrl+r"), key("ctrl+["), key("alt+j")];
    own[KeyAction::SearchPrompts as usize] = Vec::new();
    app.keymap = Arc::new(Keymap::from_keys(own));
    keys(&mut app, "ab");
    ctrl(&mut app, '[');
    chord(&mut app, KeyCode::Char('j'), KeyModifiers::ALT);
    assert_eq!(app.editing_label(), Some("INSERT"));
    assert_eq!((app.input.text(), app.input.cursor()), ("ab", 0));
    esc(&mut app);
    keys(&mut app, "$xu");
    ctrl(&mut app, 'r');
    assert_eq!((app.input.text(), app.input.cursor()), ("ab", 0), "no redo");
}

#[test]
fn redo_is_ctrl_r_in_normal_only() {
    let mut app = app();
    keys(&mut app, "abc");
    ctrl(&mut app, 'r');
    assert_eq!(app.input.text(), "abc");
    assert!(app.recalling().is_some(), "it lists the earlier prompts");
    esc(&mut app);
    assert_eq!(app.editing_label(), Some("INSERT"));
    esc(&mut app);
    keys(&mut app, "xxuu2");
    ctrl(&mut app, 'r');
    assert_eq!(app.input.text(), "a");
}

#[test]
fn the_keymap_has_the_other_keys_in_normal_too() {
    let mut app = app();
    keys(&mut app, "one two");
    esc(&mut app);
    // Each of these is a step, and leaves the cursor on a character.
    ctrl(&mut app, 'w');
    assert_eq!(app.input.text(), "one o");
    press(&mut app, KeyCode::Backspace);
    assert_eq!(app.input.text(), "oneo");
    keys(&mut app, "u");
    assert_eq!(app.input.text(), "one o");
    keys(&mut app, "u");
    assert_eq!(app.input.text(), "one two");
    press(&mut app, KeyCode::End);
    assert_eq!(app.input.cursor(), 6);
    press(&mut app, KeyCode::Home);
    assert_eq!(app.input.cursor(), 0);
    chord(&mut app, KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(app.input.text(), "\none two");
    // The arrows still cross from line to line.
    press(&mut app, KeyCode::Left);
    assert_eq!(app.input.cursor(), 0);
    keys(&mut app, "ia");
    esc(&mut app);
    press(&mut app, KeyCode::Right);
    assert_eq!(app.input.cursor(), 2);
    // One of them drops a command that waits.
    keys(&mut app, "d");
    press(&mut app, KeyCode::Right);
    keys(&mut app, "w");
    assert_eq!(app.input.text(), "a\none two");
}

#[test]
fn enter_sends_from_normal_and_the_next_line_starts_in_insert() {
    let mut app = app();
    keys(&mut app, "first");
    esc(&mut app);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::Send("first".to_owned())
    );
    assert_eq!(app.editing_label(), Some("INSERT"));
    app.sent(&"first".into());
    app.status = Status::Thinking;
    keys(&mut app, "second");
    esc(&mut app);
    assert_eq!(
        press(&mut app, KeyCode::Enter),
        Action::Steer("second".to_owned())
    );
    // An empty line sends nothing and changes nothing.
    esc(&mut app);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.editing_label(), Some("NORMAL"));
    // Clearing and giving back go to INSERT.
    let refused = app.handing("second");
    let refused = app.queue.taken_back(refused).into_iter().collect();
    app.come_back_together(refused, "it was refused");
    assert_eq!(app.editing_label(), Some("INSERT"));
    app.status = Status::Idle;
    esc(&mut app);
    ctrl(&mut app, 'c');
    assert_eq!(
        (app.input.text(), app.editing_label()),
        ("", Some("INSERT"))
    );
}

#[test]
fn j_and_k_walk_the_history_from_the_ends_and_keep_the_mode() {
    let mut app = app();
    for line in ["one", "two\nlines", "three"] {
        app.history.push(line).ok();
    }
    keys(&mut app, "draft");
    esc(&mut app);
    keys(&mut app, "k");
    assert_eq!(app.input.text(), "three");
    assert_eq!(app.editing_label(), Some("NORMAL"));
    keys(&mut app, "k");
    assert_eq!(app.input.text(), "two\nlines");
    keys(&mut app, "k");
    assert_eq!(app.input.text(), "two\nlines", "the line above first");
    keys(&mut app, "k");
    assert_eq!(app.input.text(), "one");
    keys(&mut app, "9j");
    assert_eq!(app.input.text(), "draft");
    // An operator never walks, and what the walk replaced is not undone.
    keys(&mut app, "dku");
    assert_eq!(app.input.text(), "draft");
}

#[test]
fn a_box_over_the_prompt_has_escape_and_the_line_beneath_its_letters() {
    let mut app = app();
    app.history.push("old").ok();
    keys(&mut app, "ab cd");
    esc(&mut app);
    let (heard, _taken) = mpsc::unbounded_channel();
    let rows = vec![PickItem::new("a row")];
    let picker = Picker::new("Pick", rows, 5).under_typing();
    up(&mut app, Shown::List { picker, heard });
    keys(&mut app, "0dwk");
    assert_eq!(app.input.text(), "cd", "and `k` walks nowhere");
    keys(&mut app, "ix");
    esc(&mut app);
    assert!(app.shown().is_none());
    assert_eq!(app.editing_label(), Some("INSERT"), "Esc was the list's");
}

#[test]
fn an_ask_has_vim_editing_and_a_mode_of_its_own() {
    let mut app = app();
    keys(&mut app, "draft");
    esc(&mut app);
    keys(&mut app, "yiw");
    let mut answer = ask(&mut app);
    assert_eq!(app.editing_label(), Some("INSERT"));
    keys(&mut app, "ab");
    // The command that asks is at work, and Esc is the field's all the same.
    app.running = true;
    esc(&mut app);
    keys(&mut app, "xp");
    assert_eq!(app.input.text(), "ab");
    keys(&mut app, "d");
    esc(&mut app);
    assert!(app.shown().is_some());
    press(&mut app, KeyCode::Enter);
    assert_eq!(answer.try_recv().as_deref(), Ok("ab"));
    assert_eq!(app.input.text(), "draft");
    assert_eq!(app.editing_label(), Some("INSERT"));

    let mut answer = ask(&mut app);
    esc(&mut app);
    assert!(app.shown().is_some());
    esc(&mut app);
    assert!(app.shown().is_none() && answer.try_recv().is_err());
}

#[test]
fn an_owner_question_is_edited_as_it_was() {
    let mut app = app();
    esc(&mut app);
    app.question = Some(super::super::Question::new(
        QuestionId::from("q"),
        "Which?".to_owned(),
        None,
        Vec::new(),
        false,
        false,
        servo_agent_sdk::QuestionLook::default(),
    ));
    app.question.as_mut().expect("it is up").standing.stand();
    keys(&mut app, "dd");
    assert_eq!(app.question.as_ref().expect("it is up").answer.text(), "dd");
    assert_eq!(app.caret(), Some(Caret::Own));
}

#[test]
fn another_session_keeps_the_register_and_says_whether_vim_is_on() {
    let mut first = app();
    keys(&mut first, "word");
    esc(&mut first);
    keys(&mut first, "yy");
    let mut second = app();
    second.take_over(&mut first);
    keys(&mut second, "p");
    assert_eq!(second.input.text(), "word\nword", "in the mode it was in");
    let mut plain = App::new("a/model".to_owned(), History::at(None));
    plain.take_over(&mut second);
    keys(&mut plain, "p");
    assert_eq!(plain.editing_label(), None);
    let mut third = app();
    third.take_over(&mut plain);
    assert_eq!(third.editing_label(), Some("INSERT"));
}

#[test]
fn the_agents_list_has_no_mode_of_its_own() {
    let mut app = app();
    keys(&mut app, "dd");
    app.agents = Some(Screen::new(&app, Vec::new()));
    assert_eq!(app.editing_label(), Some("INSERT"));
    esc(&mut app);
    assert!(app.agents.is_none(), "Esc is the list's");
    assert_eq!(app.input.text(), "dd");
}

#[test]
fn the_keys_that_scroll_the_transcript_scroll_a_list() {
    let mut app = app();
    let (heard, mut marked) = mpsc::unbounded_channel();
    let rows = (0..40).map(|n| PickItem::new(format!("row {n}"))).collect();
    let picker = Picker::new("Pick", rows, 10);
    up(&mut app, Shown::List { picker, heard });
    let at = |app: &App| match app.shown() {
        Some(Shown::List { picker, .. }) => picker.window.picked,
        _ => panic!("the list is up"),
    };
    let line = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
    for (code, modifiers, row) in [
        (KeyCode::Char('d'), KeyModifiers::CONTROL, 5),
        (KeyCode::Down, KeyModifiers::SHIFT, 10),
        (KeyCode::Char('f'), KeyModifiers::CONTROL, 20),
        (KeyCode::PageDown, KeyModifiers::NONE, 30),
        (KeyCode::Char('f'), KeyModifiers::CONTROL, 39),
        (KeyCode::Down, line, 39),
        (KeyCode::Up, line, 38),
        (KeyCode::Char('u'), KeyModifiers::CONTROL, 33),
        (KeyCode::Char('b'), KeyModifiers::CONTROL, 23),
        (KeyCode::Home, KeyModifiers::CONTROL, 0),
        (KeyCode::Up, line, 0),
        (KeyCode::End, KeyModifiers::CONTROL, 39),
    ] {
        chord(&mut app, code, modifiers);
        assert_eq!(at(&app), row, "{code:?} {modifiers:?}");
        assert_eq!(
            marked.try_recv(),
            Ok(super::super::modal::Row::Marked(row)),
            "the command hears of it"
        );
    }
}

#[test]
fn the_keys_that_scroll_the_transcript_scroll_a_page() {
    let mut app = app();
    let text = (0..99).map(|n| format!("line {n}\n")).collect::<String>();
    let pager = Box::new(Pager::new(Page::text("Page", text), 24));
    let (heard, _read) = mpsc::unbounded_channel();
    let id = super::super::modal::PageId::next();
    up(&mut app, Shown::Page { id, pager, heard });
    let first = |app: &mut App| {
        let frame = drawn(app);
        let row = frame
            .lines()
            .find(|row| row.contains("line "))
            .expect("text");
        let number = row.split("line ").nth(1).expect("a number");
        let digits: String = number.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<usize>().expect("a number")
    };
    assert_eq!(first(&mut app), 0);
    ctrl(&mut app, 'd');
    let half = first(&mut app);
    ctrl(&mut app, 'u');
    assert_eq!(first(&mut app), 0);
    ctrl(&mut app, 'f');
    let page = first(&mut app);
    assert!(
        half >= 8 && page > half && page <= half * 2,
        "{half} {page}"
    );
    let line = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
    chord(&mut app, KeyCode::Down, line);
    assert_eq!(first(&mut app), page + 1);
    chord(&mut app, KeyCode::Up, line);
    ctrl(&mut app, 'b');
    assert_eq!(first(&mut app), 0);
}

#[test]
fn the_transcript_scrolls_behind_a_question() {
    let mut app = app();
    app.said(&"a line\n\n".repeat(60));
    app.question = Some(super::super::Question::new(
        QuestionId::from("q"),
        "Which?".to_owned(),
        None,
        vec!["one".to_owned(), "two".to_owned()],
        false,
        false,
        servo_agent_sdk::QuestionLook::default(),
    ));
    drawn(&mut app);
    app.question.as_mut().expect("it is up").standing.stand();
    assert!(app.follow);
    let end = app.scroll;
    ctrl(&mut app, 'u');
    drawn(&mut app);
    assert!(!app.follow && app.scroll < end);
    chord(&mut app, KeyCode::Down, KeyModifiers::SHIFT);
    drawn(&mut app);
    assert!(app.follow);
    assert_eq!(app.question.as_ref().expect("it is up").pick, 0);
}

fn drawn(app: &mut App) -> String {
    use ratatui::{Terminal, backend::TestBackend};
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("a buffer");
    let mut settled = None;
    let frame = terminal
        .draw(|frame| settled = Some(crate::view::draw(frame, &crate::view::View::from(&*app))))
        .expect("it draws");
    let cells = frame.buffer.content().chunks(80);
    let text = cells
        .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    app.settle(settled.expect("it drew"));
    text
}

#[test]
fn the_status_row_names_the_mode_first() {
    let mut app = app();
    app.effort = Some("high".to_owned());
    let last = |app: &mut App| drawn(app).lines().last().unwrap_or_default().to_owned();
    assert!(last(&mut app).starts_with(" INSERT  a/model  High"));
    esc(&mut app);
    assert!(last(&mut app).starts_with(" NORMAL  a/model  High"));
    app.edit_as(EditingMode::Default);
    assert!(!last(&mut app).contains("NORMAL"));
}

#[test]
fn an_answer_from_the_editor_can_be_undone_in_the_same_mode() {
    let mut app = app();
    keys(&mut app, "ab");
    esc(&mut app);
    assert_eq!(ctrl(&mut app, 'e'), Action::Edit);
    app.edited("ab and more".to_owned());
    assert_eq!(app.editing_label(), Some("NORMAL"));
    keys(&mut app, "u");
    assert_eq!(app.input.text(), "ab");
}
