use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_plugin_sdk::Completion;

use super::*;

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn typed(fill: &mut Fill, text: &str) -> Outcome {
    let mut last = Outcome::Stay;
    for character in text.chars() {
        last = fill.key(&press(KeyCode::Char(character)));
    }
    last
}

fn choice(choices: &[&str]) -> InputTakes {
    InputTakes::Choice {
        choices: choices.iter().map(|&it| it.to_owned()).collect(),
    }
}

fn improve() -> InputForm {
    let focus = choice(&["speed", "size", "clarity"]);
    let inputs = vec![
        FormInput::new("file", "The file to work on", InputTakes::File),
        FormInput::new("focus", "What to make better", focus).or(Some("speed".to_owned())),
        FormInput::new("rounds", "How often to try", InputTakes::Number),
        FormInput::new("notes", "What to keep in mind", InputTakes::Several).or(None),
    ];
    InputForm::new("Workflows", "Improve", inputs)
}

fn open(form: InputForm) -> Fill {
    Fill::open(Arc::new(Keymap::default()), form)
}

fn files(paths: &[&str]) -> Completions {
    Completions::new(
        paths
            .iter()
            .map(|&path| Completion::new(path, ""))
            .collect(),
    )
}

fn drawn(fill: &Fill, width: u16, height: u16) -> (String, Option<(u16, u16)>) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a terminal");
    let mut caret = None;
    terminal
        .draw(|frame| caret = draw(frame, frame.area(), fill, &Palette::default()))
        .expect("it draws");
    (terminal.backend().to_string(), caret)
}

fn values(outcome: &Outcome, name: &str) -> Vec<String> {
    match outcome {
        Outcome::Done(filled) => filled.values.get(name).cloned().unwrap_or_default(),
        other => panic!("not done: {other:?}"),
    }
}

#[test]
fn the_open_input_shows_what_it_is_for_and_the_files_that_match() {
    let mut fill = open(improve());
    assert_eq!(fill.wanted().as_deref(), Some(""));
    assert!(drawn(&fill, 60, 9).0.contains("Looking for files"));
    assert_eq!(typed(&mut fill, "ca"), Outcome::Files("ca".to_owned()));
    fill.offer("c", files(&["stale.rs"]));
    fill.offer("ca", files(&["src/cart.rs", "src/cache.rs"]));
    let (screen, caret) = drawn(&fill, 60, fill.height(60) as u16 + 2);
    insta::assert_snapshot!(screen);
    assert_eq!(caret, Some((12, 1)), "after the letters");
}

#[test]
fn enter_goes_to_the_next_that_is_needed_and_the_last_one_sends() {
    let mut fill = open(improve());
    typed(&mut fill, "@ca");
    fill.offer("ca", files(&["src/cart.rs", "src/cache.rs"]));
    fill.key(&press(KeyCode::Down));
    assert_eq!(fill.key(&press(KeyCode::Enter)), Outcome::Stay);
    let screen = drawn(&fill, 60, 9).0;
    assert!(screen.contains("@src/cache.rs"), "{screen}");
    assert!(
        screen.contains("How often to try"),
        "the optional one is passed: {screen}"
    );
    assert_eq!(fill.hints()[0].1, "Start");

    typed(&mut fill, "many");
    fill.key(&press(KeyCode::Enter));
    assert!(drawn(&fill, 60, 9).0.contains("many is not a number"));
    fill.key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    fill.key(&press(KeyCode::Enter));
    assert!(drawn(&fill, 60, 9).0.contains("rounds is needed"));
    typed(&mut fill, "3");
    let done = fill.key(&press(KeyCode::Enter));
    assert!(matches!(&done, Outcome::Done(filled) if filled.sent));
    assert_eq!(values(&done, "file"), ["src/cache.rs"]);
    assert_eq!(values(&done, "rounds"), ["3"]);
    assert!(
        values(&done, "focus").is_empty(),
        "its default is not a value"
    );
}

#[test]
fn a_folder_is_gone_into_and_a_path_can_be_typed_in_full() {
    let mut fill = open(improve());
    typed(&mut fill, "s");
    fill.offer("s", files(&["src/"]));
    assert_eq!(
        fill.key(&press(KeyCode::Enter)),
        Outcome::Files("src/".to_owned())
    );
    fill.offer("src/", files(&[]));
    assert!(drawn(&fill, 60, 9).0.contains("No file matches"));
    typed(&mut fill, "new.rs");
    fill.key(&press(KeyCode::Enter));
    assert_eq!(
        values(&fill.key(&press(KeyCode::Esc)), "file"),
        ["src/new.rs"]
    );
}

#[test]
fn tab_goes_round_the_inputs_and_a_choice_is_made_with_enter_only() {
    let mut fill = open(improve());
    fill.key(&press(KeyCode::Tab));
    let (screen, caret) = drawn(&fill, 60, fill.height(60) as u16 + 2);
    insta::assert_snapshot!(screen);
    assert_eq!(caret, None, "nothing is typed for a choice");
    fill.key(&press(KeyCode::Down));
    fill.key(&press(KeyCode::Tab));
    fill.key(&press(KeyCode::BackTab));
    fill.key(&press(KeyCode::Down));
    fill.key(&press(KeyCode::Enter));
    let left = fill.key(&press(KeyCode::Esc));
    assert_eq!(values(&left, "focus"), ["size"]);
    assert!(matches!(&left, Outcome::Done(filled) if !filled.sent));

    // From a file to a file, the files are looked for again.
    let two = ["from", "to"].map(|name| FormInput::new(name, "", InputTakes::File));
    let mut fill = open(InputForm::new("Workflows", "Two", two.into()));
    assert_eq!(
        fill.key(&press(KeyCode::Tab)),
        Outcome::Files(String::new())
    );
}

#[test]
fn several_values_are_added_one_at_a_time() {
    let notes = FormInput::new("notes", "What to keep in mind", InputTakes::Several);
    let mut fill = open(InputForm::new("Workflows", "Improve", vec![notes]));
    typed(&mut fill, "one");
    assert_eq!(fill.hints()[0], (&["Enter"][..], "Add"));
    fill.key(&press(KeyCode::Enter));
    fill.write("two\nlines");
    fill.key(&press(KeyCode::Enter));
    typed(&mut fill, "x");
    fill.key(&press(KeyCode::Enter));
    fill.key(&press(KeyCode::Backspace));
    insta::assert_snapshot!(drawn(&fill, 60, 5).0);
    let done = fill.key(&press(KeyCode::Enter));
    assert_eq!(values(&done, "notes"), ["one", "two lines"]);
}

/// What was wrong is said where it was given, and stays until it is changed.
#[test]
fn a_wrong_value_opens_the_form_at_it() {
    let rounds = FormInput::new("rounds", "How often to try", InputTakes::Number)
        .with_values(vec!["many".to_owned()])
        .with_wrong(Some("rounds has to be a number".to_owned()));
    let mut form = improve();
    form.inputs[0].values = vec!["a.rs".to_owned()];
    form.inputs[2] = rounds;
    let mut fill = open(form);
    let screen = drawn(&fill, 60, 9).0;
    assert!(screen.contains("rounds has to be a number"), "{screen}");
    fill.key(&press(KeyCode::Backspace));
    assert!(drawn(&fill, 60, 9).0.contains("How often to try"));
    let left = fill.key(&press(KeyCode::Esc));
    assert!(
        values(&left, "rounds").is_empty(),
        "what is wrong is not kept"
    );
}

#[test]
fn a_short_terminal_keeps_the_open_input() {
    let mut fill = open(improve());
    fill.key(&press(KeyCode::Tab));
    fill.key(&press(KeyCode::BackTab));
    let screen = drawn(&fill, 30, 4).0;
    assert!(screen.contains("The file to work"), "{screen}");
    assert_eq!(drawn(&fill, 8, 4).1, None);
}

/// Click on the first place that says `words`.
fn click(fill: &mut Fill, words: &str) -> (Clicked, Outcome) {
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).expect("a terminal");
    let shown = terminal.draw(|frame| {
        draw(frame, frame.area(), fill, &Palette::default());
    });
    let cells = &shown.expect("it draws").buffer.content;
    let rows = cells.chunks(60).map(|row| {
        let row = row.iter().map(|cell| cell.symbol());
        row.collect::<String>()
    });
    let mut rows = rows.enumerate();
    let row = rows.find_map(|(at, row)| row.contains(words).then_some(at));
    fill.click(20, row.unwrap_or_else(|| panic!("no {words:?}")) as u16)
}

#[test]
fn a_click_goes_to_an_input_and_picks_what_is_offered() {
    let mut fill = open(improve());
    typed(&mut fill, "ca");
    fill.offer("ca", files(&["src/cart.rs", "src/cache.rs"]));
    let moved = (Clicked::Moved, Outcome::Stay);
    assert_eq!(click(&mut fill, "src/cache.rs"), moved);
    assert_eq!(click(&mut fill, "The file to").0, Clicked::Missed);
    let enter = Clicked::code(KeyCode::Enter);
    assert_eq!(click(&mut fill, "src/cache.rs").0, enter);

    assert_eq!(click(&mut fill, "focus"), moved);
    assert_eq!(click(&mut fill, "       clarity"), moved);
    assert_eq!(click(&mut fill, "       clarity").0, enter);
    fill.key(&press(KeyCode::Enter));
    assert_eq!(fill.input().expect("one").name, "rounds");

    // What is wrong keeps the keyboard where it is.
    typed(&mut fill, "many");
    assert_eq!(click(&mut fill, "notes"), moved);
    assert_eq!(fill.input().expect("one").name, "rounds");
    fill.key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    typed(&mut fill, "3");
    let files = Outcome::Files("src/cache.rs".to_owned());
    assert_eq!(click(&mut fill, "file"), (Clicked::Moved, files));
}

#[test]
fn a_click_on_how_many_more_there_are_picks_nothing() {
    let mut fill = open(improve());
    typed(&mut fill, "a");
    let many = ["a1", "a2", "a3", "a4", "a5", "a6", "a7"];
    fill.offer("a", files(&many));
    assert_eq!(click(&mut fill, "2 more").0, Clicked::Missed);
    assert_eq!(click(&mut fill, "a5").0, Clicked::Moved);
    assert_eq!(fill.picked, Some(4));
}

#[test]
fn a_terminal_of_a_few_columns_draws_what_is_typed() {
    let mut fill = open(improve());
    typed(&mut fill, "src/cart.rs");
    fill.key(&press(KeyCode::Left));
    for width in 1..12 {
        drawn(&fill, width, fill.height(usize::from(width)) as u16 + 2);
    }
}
