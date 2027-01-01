use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use servo_agent_plugin_sdk::CommittedPayload;
use servo_agent_plugin_sdk::protocol::{
    QuestionLine, QuestionLook, ShownWidget, WidgetColor, WidgetPiece, WidgetPlace, WidgetPress,
};

use crate::app::App;
use crate::app::clicking::tests::place;
use crate::app::permission::tests::{Asking, app, event, type_in};
use crate::menu::Candidate;
use crate::palette_style::PaletteStyle;
use crate::view::{View, draw};
use servo_agent_plugin_sdk::palette::Role;

/// A widget with a line of one row that says `says`.
fn line(name: &str, place: WidgetPlace, says: &str) -> ShownWidget {
    ShownWidget::new(name, place).with_line(vec![vec![WidgetPiece::text(says, None)]])
}

fn buffer(app: &App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| drop(draw(frame, &View::from(app))))
        .unwrap();
    terminal.backend().buffer().clone()
}

fn rows(app: &App, width: u16, height: u16) -> Vec<String> {
    let cells = buffer(app, width, height);
    let row = |y| {
        (0..width)
            .map(|x| cells[(x, y)].symbol())
            .collect::<String>()
    };
    (0..height).map(row).collect()
}

fn row_of(rows: &[String], words: &str) -> usize {
    usize::from(place(rows, words).1)
}

fn ink(app: &App, words: &str) -> (Color, Modifier) {
    let (x, y) = place(&rows(app, 100, 30), words);
    let cells = buffer(app, 100, 30);
    (cells[(x, y)].fg, cells[(x, y)].modifier)
}

fn hue(app: &App, role: Role) -> Color {
    app.palette.style(role).fg.unwrap()
}

#[test]
fn a_line_stands_in_each_of_the_five_places() {
    let mut app = app();
    type_in(&mut app, "typed");
    app.widgets_show(
        WidgetPlace::ALL
            .into_iter()
            .map(|place| line(place.label(), place, &format!("says {place:?}")))
            .collect(),
    );
    let rows = rows(&app, 80, 24);
    let at = |words| row_of(&rows, words);
    let field = at("typed");
    assert_eq!(at("says Top"), 0);
    assert_eq!(at("says BelowTitle"), 2);
    // Next to the frame of the field.
    assert_eq!(at("says AboveField"), field - 2);
    assert_eq!(at("says BelowField"), field + 2);
    assert_eq!(at("says Bottom"), 23);
    assert!(
        rows[0].trim_end().ends_with(WidgetPlace::Top.label()),
        "{rows:#?}"
    );
}

#[test]
fn the_name_stays_when_the_line_is_too_long() {
    let mut app = app();
    app.widgets_show(vec![line("staging", WidgetPlace::Top, &"long ".repeat(40))]);
    let rows = rows(&app, 40, 24);
    assert!(rows[0].contains("…  staging"), "{:?}", rows[0]);
}

#[test]
fn lines_go_before_the_conversation_has_fewer_than_five_rows() {
    let mut app = app();
    let all = ["one", "two", "three"];
    app.widgets_show(
        all.map(|name| line(name, WidgetPlace::Top, "says"))
            .to_vec(),
    );
    let shown = |app: &App, height| {
        let rows = rows(app, 80, height);
        all.into_iter()
            .filter(|name| rows.iter().any(|row| row.trim_end().ends_with(name)))
            .collect::<Vec<_>>()
    };
    // Without a line the screen needs twelve rows: five for the conversation and seven
    // around it.
    assert_eq!(shown(&app, 15), all);
    assert_eq!(shown(&app, 14), ["one", "two"]);
    assert_eq!(shown(&app, 12), [""; 0]);
    // What is typed takes their rows as well.
    app.paste("a\nb\nc");
    assert_eq!(shown(&app, 15), ["one"]);
}

#[test]
fn a_row_has_its_colors_a_bar_and_the_commands_it_names() {
    let mut app = app();
    app.candidates = vec![Candidate {
        name: "usage".to_owned(),
        ..Candidate::default()
    }];
    let row = vec![
        WidgetPiece::text("Limit ", Some(WidgetColor::Amber)),
        WidgetPiece::Bar {
            permille: 250,
            width: 8,
            color: Some(WidgetColor::Green),
        },
        WidgetPiece::text(" see /usage or /nothing and a/usage", None),
        WidgetPiece::Button {
            label: "Press".to_owned(),
            does: WidgetPress::Press { id: "a".to_owned() },
        },
    ];
    app.widgets_show(vec![
        ShownWidget::new("limits", WidgetPlace::Top).with_line(vec![row]),
    ]);
    let said = rows(&app, 100, 30);
    assert!(
        said[0].contains("Limit ██░░░░░░ see /usage or /nothing"),
        "{:?}",
        said[0]
    );
    assert_eq!(ink(&app, "Limit").0, hue(&app, Role::Warn));
    assert_eq!(ink(&app, "██").0, hue(&app, Role::User));
    assert_eq!(ink(&app, "/usage").0, hue(&app, Role::Accent));
    assert_eq!(ink(&app, "/nothing").0, hue(&app, Role::Prose));
    assert_eq!(ink(&app, "usagePress").0, hue(&app, Role::Prose));
    assert!(ink(&app, "Press").1.contains(Modifier::UNDERLINED));

    // While Servo asks, all of it is as quiet as its name.
    app.apply(Asking::push().event());
    for words in ["Limit", "██", "/usage", "Press"] {
        assert_eq!(
            ink(&app, words),
            (hue(&app, Role::Dim), Modifier::empty()),
            "{words}"
        );
    }
}

#[test]
fn an_entry_stands_beside_the_model_and_goes_first() {
    let mut app = app();
    let entry = vec![WidgetPiece::text("$3.10 today", None)];
    app.widgets_show(vec![
        ShownWidget::new("costs", WidgetPlace::Top).with_entry(entry),
    ]);
    let status = |app: &App, width| rows(app, width, 24)[23].clone();
    let wide = status(&app, 100);
    assert!(
        wide.find("model").unwrap() < wide.find("$3.10 today").unwrap(),
        "{wide}"
    );
    let narrow = status(&app, 24);
    assert!(
        narrow.contains("model") && !narrow.contains("$3.10"),
        "{narrow}"
    );
}

/// Asked whether staging may be on, with what it draws first.
fn asked() -> App {
    let preview = QuestionLine::Row {
        row: vec![
            WidgetPiece::text("●", Some(WidgetColor::Green)),
            WidgetPiece::text(" Staging is up", None),
        ],
        widget: Some("staging".to_owned()),
    };
    let field = |name: &str, value: &str, warns| QuestionLine::Field {
        name: name.to_owned(),
        value: value.to_owned(),
        warns,
    };
    let lines = vec![
        preview,
        QuestionLine::text(""),
        field("Shows", "A line above the message field", false),
        field("Reaches", "api.example.com", true),
        QuestionLine::text(""),
        QuestionLine::Note {
            text: "It can't answer permission questions.".to_owned(),
        },
    ];
    let mut look = QuestionLook::default();
    look.only_choices = true;
    look.lines = lines;
    let mut app = app();
    app.apply(event(CommittedPayload::QuestionRequested {
        question_id: "q1".to_owned().into(),
        call_id: "call_q".into(),
        question: "Turn on staging?".to_owned(),
        title: Some("Turn on staging?".to_owned()),
        choices: vec!["Turn it on".to_owned(), "No".to_owned()],
        multiple: false,
        allow_blank: false,
        own_words: false,
        look,
        page: None,
        agent: None,
        steps: Vec::new(),
        later: false,
    }));
    app
}

#[test]
fn the_question_shows_the_line_and_what_the_widget_may_do() {
    let app = asked();
    let rows = rows(&app, 100, 30);
    let from = row_of(&rows, "Turn on staging?");
    let said: Vec<&str> = rows[from..]
        .iter()
        .map(|row| row.trim_matches([' ', '│']))
        .collect();
    assert!(said[0].starts_with("╭─ Turn on staging? ─"), "{said:#?}");
    assert!(
        said[1].starts_with("● Staging is up") && said[1].ends_with("staging"),
        "{said:#?}"
    );
    assert_eq!(
        said[2..10],
        [
            "",
            "Shows    A line above the message field",
            "Reaches  api.example.com",
            "",
            "It can't answer permission questions.",
            "",
            "Turn it on",
            "No",
        ]
    );
    assert_eq!(ink(&app, "● Staging").0, hue(&app, Role::User));
    assert_eq!(ink(&app, "Reaches").0, hue(&app, Role::Dim));
    assert_eq!(ink(&app, "api.example.com").0, hue(&app, Role::Warn));
}

#[test]
fn a_question_that_does_not_fit_says_so() {
    let rows = rows(&asked(), 100, 13);
    let said = rows.join("\n");
    assert!(
        said.contains("Turn it on") && said.contains("No  "),
        "{said}"
    );
    assert!(said.contains("Lines 1-3 of 6"), "{said}");
}
