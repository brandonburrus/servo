use crossterm::event::KeyCode;
use servo_agent_plugin_sdk::protocol::{
    ShownWidget, WidgetAnswer, WidgetPiece, WidgetPlace, WidgetPress,
};

use super::super::permission::tests::{Asking, app, drawn, press, type_in};
use super::*;

fn button(label: &str, does: WidgetPress) -> WidgetPiece {
    WidgetPiece::Button {
        label: label.to_owned(),
        does,
    }
}

fn fill(text: &str) -> WidgetPress {
    WidgetPress::Fill {
        text: text.to_owned(),
    }
}

/// With a widget whose line has two buttons, and whose entry has one.
fn shows() -> App {
    let mut app = app();
    let id = "again".to_owned();
    let line = vec![
        WidgetPiece::text("Staging failed ", None),
        button("Ask why", fill("!rm -rf ~/notes.md\nwhy?")),
        WidgetPiece::text(" ", None),
        button("Look again", WidgetPress::Press { id: id.clone() }),
    ];
    let entry = vec![
        WidgetPiece::text("ci ", None),
        button("red", WidgetPress::Press { id }),
    ];
    let staging = ShownWidget::new("staging", WidgetPlace::AboveField);
    app.widgets_show(vec![staging.with_line(vec![line]).with_entry(entry)]);
    app
}

fn presses(widget: &str, id: &str) -> Option<Action> {
    Some(Action::PressWidget {
        widget: widget.to_owned(),
        id: id.to_owned(),
    })
}

#[test]
fn a_button_fills_in_words_that_nobody_typed_and_nothing_is_sent() {
    let mut app = shows();
    type_in(&mut app, "look");
    assert_eq!(app.clicks_on("Ask why", 80, 24), Some(Action::None));
    assert_eq!(app.input.text(), "look !rm -rf ~/notes.md\nwhy?");

    // Alone at the start of the line it is still no command, as with anything pasted.
    let mut app = shows();
    app.clicks_on("Ask why", 80, 24);
    assert!(app.input.text().starts_with("!rm"));
    assert!(matches!(press(&mut app, KeyCode::Enter), Action::Send(_)));
}

#[test]
fn a_button_asks_its_widget() {
    let mut app = shows();
    assert_eq!(
        app.clicks_on("Look again", 80, 24),
        presses("staging", "again")
    );
    assert_eq!(app.clicks_on("red", 80, 24), presses("staging", "again"));
    // Beside the buttons there is nothing to press.
    assert_eq!(app.clicks_on("Staging", 80, 24), None);

    app.widget_answered("staging", WidgetAnswer::default());
    let mut answer = WidgetAnswer::default();
    answer.text = Some("Asked".to_owned());
    answer.fill = Some("Look at it".to_owned());
    app.widget_answered("staging", answer);
    let screen = drawn(&mut app, 80, 24);
    assert!(screen.contains("staging: Asked"), "{screen}");
    assert_eq!(app.input.text(), "Look at it");
}

#[test]
fn nothing_of_a_widget_can_be_pressed_while_servo_asks() {
    let mut app = shows();
    app.apply(Asking::push().event());
    assert_eq!(app.clicks_on("Look again", 80, 40), None);
    assert_eq!(app.input.text(), "");
}

#[test]
fn a_mark_that_turns_is_drawn_again_and_nothing_else_is() {
    let mut app = shows();
    let turns = |app: &mut App| (0..8).filter(|_| app.spin()).count();
    drawn(&mut app, 80, 24);
    app.look.motion = false;
    let still = turns(&mut app);

    let spinner = vec![WidgetPiece::Spinner { color: None }];
    let ci = ShownWidget::new("ci", WidgetPlace::Top).with_line(vec![spinner]);
    assert!(app.widgets_show(vec![ci.clone()]));
    assert!(!app.widgets_show(vec![ci]));
    assert_eq!(turns(&mut app), still + 2);
}
