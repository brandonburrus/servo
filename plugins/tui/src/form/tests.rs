use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(character: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(character), KeyModifiers::CONTROL)
}

fn form(path: &[&str]) -> Form {
    Form::new(Arc::new(Keymap::default()), path)
}

fn typed(form: &mut Form, text: &str) {
    for character in text.chars() {
        assert_eq!(form.key(&press(KeyCode::Char(character))), None);
    }
}

fn drawn(form: &Form, width: u16, height: u16) -> (String, Option<(u16, u16)>) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a terminal");
    let mut caret = None;
    terminal
        .draw(|frame| caret = draw(frame, frame.area(), form, &Palette::default()))
        .expect("it draws");
    (terminal.backend().to_string(), caret)
}

fn providers() -> Form {
    form(&["Add a provider"])
        .say("Which one do you use?")
        .field(Field::Search, "")
        .rows(vec![
            Choice::new("Anthropic")
                .note("ANTHROPIC_API_KEY is set")
                .good(),
            Choice::new("OpenAI"),
            Choice::new("Acme AI").note("From models.dev").searched(),
            Choice::new("Another address"),
        ])
        .verb("Choose")
}

#[test]
fn a_step_shows_where_it_is_what_it_asks_and_its_rows() {
    let (screen, caret) = drawn(&providers().at(1), 60, 9);
    insta::assert_snapshot!(screen);
    assert_eq!(caret, None, "the list has the keyboard");
}

#[test]
fn a_search_finds_what_is_only_there_when_it_is_searched_for() {
    let mut form = providers();
    assert_eq!(form.shown(), [0, 1, 3]);
    typed(&mut form, "/ai a");
    assert_eq!(drawn(&form, 60, 9).1, Some((6, 3)));
    assert_eq!(form.shown(), [1, 2]);
    form.key(&press(KeyCode::Down));
    assert_eq!(form.key(&press(KeyCode::Enter)), Some(Answer::Row(2)));

    assert_eq!(form.key(&press(KeyCode::Esc)), None, "it ends the search");
    assert_eq!(form.shown(), [0, 1, 2, 3], "what was found stays");
    assert_eq!(form.key(&press(KeyCode::Enter)), Some(Answer::Row(2)));
    assert_eq!(form.key(&press(KeyCode::Esc)), Some(Answer::Back));

    typed(&mut form, "/nobody");
    assert_eq!(form.key(&press(KeyCode::Enter)), None);
    assert!(drawn(&form, 60, 9).0.contains("Nothing matches"));
}

/// The list has the keyboard until a search is started, and a letter is text only in one.
#[test]
fn letters_move_in_a_list_until_a_search_starts() {
    let mut form = providers();
    typed(&mut form, "jjk");
    form.key(&press(KeyCode::Backspace));
    form.write("pasted");
    assert_eq!((form.window.picked, form.text.as_str()), (1, ""));
    typed(&mut form, "/");
    assert_eq!(form.window.picked, 1, "nothing is searched for yet");
    assert_eq!(form.key(&press(KeyCode::Esc)), None);
    assert_eq!(form.key(&press(KeyCode::Enter)), Some(Answer::Row(1)));
    typed(&mut form, "/j/k");
    assert_eq!(form.text, "j/k");
}

/// A key is never on screen, and never in what a log prints of the answer.
#[test]
fn a_secret_is_only_counted() {
    let mut form = form(&["Add a provider", "OpenAI", "Key"])
        .field(Field::Secret("Key"), "")
        .rows(vec![Choice::new("Use $OPENAI_API_KEY")]);
    let (empty, _) = drawn(&form, 60, 8);
    assert!(empty.contains("Paste it here"), "{empty}");
    form.write("sk-very\n-secret ");
    let (screen, _) = drawn(&form, 60, 8);
    assert!(!screen.contains("very"), "{screen}");
    assert!(screen.contains("14 characters"), "{screen}");
    let answer = form.key(&press(KeyCode::Enter)).expect("it answers");
    assert_eq!(answer, Answer::Typed("sk-very-secret".to_owned()));
    assert_eq!(format!("{answer:?}"), "Typed(..)");
}

#[test]
fn a_field_with_text_answers_before_the_row_does() {
    let mut form = form(&["Add a provider", "Name"])
        .field(Field::Text("Name"), "acme")
        .rows(vec![Choice::new("None")]);
    form.key(&press(KeyCode::Backspace));
    let answer = form.key(&press(KeyCode::Enter));
    assert_eq!(answer, Some(Answer::Typed("acm".to_owned())));
    form.key(&ctrl('u'));
    assert_eq!(form.key(&press(KeyCode::Enter)), Some(Answer::Row(0)));
    assert_eq!(form.key(&ctrl('c')), Some(Answer::Leave));
}

#[test]
fn a_busy_step_can_only_be_left() {
    let mut form = form(&["Add a provider", "OpenAI", "Check"])
        .say("Asking…")
        .busy();
    assert_eq!(form.key(&press(KeyCode::Enter)), None);
    form.write("lost");
    assert_eq!(form.text, "");
    assert_eq!(form.hints(), [(&["Esc"][..], "Back".into())]);
    assert!(
        form.follows(),
        "what was typed was typed at the step before"
    );
    assert_eq!(form.key(&press(KeyCode::Esc)), Some(Answer::Back));
}

#[test]
fn a_long_list_scrolls_by_every_key_that_scrolls() {
    let rows = (0..40)
        .map(|row| Choice::new(format!("Row {row}")))
        .collect();
    let mut form = form(&["Add a provider"]).rows(rows);
    let picked = |form: &mut Form, code: KeyCode| {
        form.key(&press(code));
        form.window.picked
    };
    assert_eq!(picked(&mut form, KeyCode::PageDown), 10);
    assert_eq!(picked(&mut form, KeyCode::PageUp), 0);
    assert_eq!(picked(&mut form, KeyCode::End), 39);
    assert_eq!(picked(&mut form, KeyCode::Home), 0);
    form.wheel(true);
    form.wheel(true);
    form.wheel(false);
    assert_eq!(form.window.picked, 1);
    form.key(&press(KeyCode::End));
    let (screen, _) = drawn(&form, 40, 8);
    assert!(screen.contains("Row 39"), "{screen}");
    assert!(screen.contains("35–40 of 40"), "{screen}");
}

/// What is asked gives way to where it is answered.
#[test]
fn a_small_terminal_keeps_the_field_and_a_row() {
    let form = providers().hint("Long enough to take a second and a third row of the box here");
    let (screen, _) = drawn(&form, 30, 5);
    assert!(screen.contains("/ to search"), "{screen}");
    assert!(screen.contains("Anthropic"), "{screen}");
    let (nothing, caret) = drawn(&form, 30, 2);
    assert!(!nothing.contains("Anthropic"));
    assert_eq!(caret, None);
}

#[test]
fn text_breaks_between_words_and_inside_one_that_is_too_long() {
    assert_eq!(wrap("one two three", 7), ["one two", "three"]);
    assert_eq!(
        wrap("see https://example.com now", 8),
        ["see", "https://", "example.", "com", "now"]
    );
}

#[test]
fn a_click_selects_a_row_then_takes_it() {
    let mut form = providers();
    let clicks = |form: &mut Form, words: &str| {
        let screen = drawn(form, 60, 12).0;
        let rows: Vec<String> = screen.lines().map(|row| row.replace('"', "")).collect();
        let (x, y) = crate::app::clicking::tests::place(&rows, words);
        form.click(x, y)
    };
    assert_eq!(clicks(&mut form, "OpenAI"), Clicked::Moved);
    assert_eq!(clicks(&mut form, "OpenAI"), Clicked::code(KeyCode::Enter));
    assert_eq!(
        clicks(&mut form, "/ to search"),
        Clicked::code(KeyCode::Char('/'))
    );
    assert_eq!(clicks(&mut form, "Which one"), Clicked::Missed);
}

fn ticks() -> Form {
    form(&["Import"])
        .rows(vec![
            Choice::new("One")
                .under("First")
                .tick(Tick::On)
                .one_of(Some("x".to_owned())),
            Choice::new("Two")
                .tick(Tick::Off)
                .one_of(Some("x".to_owned())),
            Choice::new("Three").under("Second").tick(Tick::Done),
            Choice::new("Four").tick(Tick::Never).reads("Read all"),
        ])
        .verb("Bring")
}

#[test]
fn a_tick_is_one_of_those_that_share_a_name_and_enter_gives_them_all() {
    let mut form = ticks();
    let warns: Warns = Arc::new(|rows| Some(format!("{rows:?} are ticked")));
    form = form.warns(warns);
    assert!(drawn(&form, 60, 14).0.contains("[0] are ticked"));
    form.key(&press(KeyCode::Down));
    assert_eq!(form.key(&press(KeyCode::Char(' '))), None);
    assert!(drawn(&form, 60, 14).0.contains("[1] are ticked"));
    let enter = form.key(&press(KeyCode::Enter));
    assert_eq!(enter, Some(Answer::Ticked(vec![1])));
}

#[test]
fn a_row_that_cannot_be_ticked_keeps_its_mark_and_can_be_read() {
    let mut form = ticks().at(2);
    form.key(&press(KeyCode::Char(' ')));
    assert_eq!(
        form.key(&press(KeyCode::Char('v'))),
        None,
        "it has no more to read"
    );
    form.key(&press(KeyCode::Down));
    form.key(&press(KeyCode::Char(' ')));
    let read = form.key(&press(KeyCode::Char('v')));
    assert_eq!(read, Some(Answer::Read(3, vec![0])));
}
