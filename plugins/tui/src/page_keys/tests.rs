use super::*;
use crate::history::History;

fn app() -> App {
    App::new("a/model".to_owned(), History::at(None))
}

fn on_cost() -> App {
    let mut app = app();
    app.cost = Some(crate::cost::Screen::new(Default::default()));
    app
}

fn on_diff() -> App {
    let mut app = app();
    app.diff = Some(crate::diff::Screen::new(&mut app, None));
    app
}

/// What is on screen, which it has been from then on.
fn frame(app: &mut App, width: u16, height: u16) -> String {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a terminal");
    let mut settled = crate::view::Settled::default();
    terminal
        .draw(|frame| {
            settled = crate::view::draw(frame, &crate::view::View::from(&*app));
        })
        .expect("a frame");
    app.settle(settled);
    terminal.backend().to_string()
}

fn press(app: &mut App, ch: char) {
    app.key(KeyEvent::from(KeyCode::Char(ch)));
}

fn listed(app: &App) -> Vec<Listed> {
    app.listed_keys(Vec::new).expect("they are listed")
}

fn does(rows: &[Listed], what: &str) -> Option<String> {
    let row = rows.iter().find(|(_, does)| does == what);
    row.map(|(keys, _)| keys.clone())
}

#[test]
fn q_leaves_a_page_and_is_text_in_the_prompt() {
    let mut app = on_cost();
    press(&mut app, 'q');
    assert!(app.cost.is_none());
    press(&mut app, 'q');
    press(&mut app, '?');
    assert_eq!(app.input.text(), "q?");
    assert!(!app.keys_shown);
}

#[test]
fn a_letter_is_text_where_something_is_looked_for() {
    let mut app = on_diff();
    press(&mut app, '/');
    press(&mut app, 'q');
    press(&mut app, '?');
    assert!(!app.keys_shown);
    assert!(app.diff.is_some());
}

#[test]
fn the_list_has_the_keys_as_the_person_has_them() {
    let (keymap, _) = crate::keymap_file::from_text(r#"{ "diff": { "send": "w" } }"#);
    let mut app = on_diff();
    app.keymap = std::sync::Arc::new(keymap);
    press(&mut app, '?');
    let rows = listed(&app);
    let sends = does(&rows, "Put the comments in the prompt");
    assert_eq!(sends.as_deref(), Some("w"));
    assert_eq!(rows.last().unwrap().1, "Go back");
    assert_eq!(does(&rows, "Close"), None, "it is told once");
}

#[test]
fn a_key_that_has_an_action_keeps_it() {
    let (keymap, _) = crate::keymap_file::from_text(r#"{ "cost": { "next": "q" } }"#);
    let mut app = on_cost();
    app.keymap = std::sync::Arc::new(keymap);
    press(&mut app, 'q');
    assert!(app.cost.is_some());
}

#[test]
fn the_box_is_in_the_middle_and_keeps_the_way_back() {
    let mut app = on_cost();
    press(&mut app, '?');
    for (width, height) in [(80, 24), (40, 12)] {
        let drawn = frame(&mut app, width, height);
        assert!(drawn.contains("Keys"), "{drawn}");
        assert!(drawn.contains("Go back"), "{drawn}");
    }
}
