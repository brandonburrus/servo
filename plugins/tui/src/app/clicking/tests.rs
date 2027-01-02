use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use servo_agent_plugin_sdk::protocol::{QuestionLook, QuestionPage};
use servo_agent_plugin_sdk::{
    AskingAgent, CommittedPayload, GrantId, GrantRequest, PermissionAnswer, QuestionId, StreamItem,
};

use super::super::older::log::frame;
use super::super::permission::tests::{Asking, app, drawn, event, press, standing, type_in};
use super::*;
use crate::app::QuestionReply;
use crate::history::History;
use crate::leaving::{Going, Leaving};

impl App {
    /// Click on the first place where a terminal of this size shows `words`.
    pub(crate) fn clicks_on(&mut self, words: &str, width: u16, height: u16) -> Option<Action> {
        let rows = frame(self, width, height);
        let (column, row) = place(&rows, words);
        self.click(&left(column, row))
    }
}

/// The cell where `rows` first say `words`.
pub(crate) fn place(rows: &[String], words: &str) -> (u16, u16) {
    let place = rows.iter().enumerate().find_map(|(y, row)| {
        let before = &row[..row.find(words)?];
        Some((crate::list::cells(before) as u16, y as u16))
    });
    place.unwrap_or_else(|| panic!("no {words:?} in\n{}", rows.join("\n")))
}

pub(crate) fn left(column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

fn clicks(app: &mut App, words: &str) -> Option<Action> {
    app.clicks_on(words, 80, 24)
}

fn asks(choices: &[&str], multiple: bool) -> App {
    asks_with(choices, multiple, QuestionLook::default(), None)
}

fn asks_with(
    choices: &[&str],
    multiple: bool,
    look: QuestionLook,
    page: Option<Box<QuestionPage>>,
) -> App {
    let mut app = app();
    app.apply(event(CommittedPayload::QuestionRequested {
        question_id: QuestionId::from("q1".to_owned()),
        call_id: "call_q".into(),
        question: "Which one?".to_owned(),
        title: None,
        choices: choices.iter().map(|choice| (*choice).to_owned()).collect(),
        multiple,
        allow_blank: false,
        look,
        page,
        own_words: false,
        agent: None,
        steps: Vec::new(),
        later: false,
    }));
    drawn(&mut app, 80, 24);
    app
}

/// Whatever is clicked, however often, a command is let through by a key alone.
#[test]
fn a_click_marks_the_answer_to_a_permission_question_and_never_gives_one() {
    let mut app = standing(Asking::push());
    for _ in 0..3 {
        assert_eq!(clicks(&mut app, "Once"), Some(Action::None));
        assert_eq!(app.permissions.front().expect("it stands").pick, 1);
    }
    assert_eq!(clicks(&mut app, "Choose"), None, "nor does the hint");
    let screen = drawn(&mut app, 80, 24);
    for (row, line) in screen.lines().enumerate() {
        for column in 0..line.chars().count() as u16 {
            let done = app.click(&left(column, row as u16));
            assert!(
                !matches!(
                    &done,
                    Some(Action::ResolvePermission(_, answer))
                        if *answer != PermissionAnswer::deny(None)
                ),
                "{column} on {line}"
            );
            if app.permissions.is_empty() {
                app = standing(Asking::push());
            }
        }
    }
    clicks(&mut app, "Once");
    assert!(matches!(
        press(&mut app, KeyCode::Enter),
        Action::ResolvePermission(_, PermissionAnswer::Once)
    ));
}

/// An answer that no key takes yet cannot be marked with a click either.
#[test]
fn a_question_that_just_came_up_is_not_marked() {
    let mut app = app();
    app.apply(Asking::push().event());
    frame(&mut app, 80, 24);
    assert_eq!(app.permissions.front().expect("it stands").pick, 0);
    clicks(&mut app, "Once");
    assert_eq!(app.permissions.front().expect("it stands").pick, 0);
}

#[test]
fn a_click_marks_a_grant_and_never_gives_it() {
    let mut app = app();
    app.apply(event(CommittedPayload::GrantRequested {
        grant_id: GrantId::from("grant_1"),
        call_id: None,
        request: GrantRequest::listen(vec![5173], "npm run dev"),
        agent: None::<AskingAgent>,
    }));
    drawn(&mut app, 80, 24);
    for _ in 0..2 {
        assert_eq!(clicks(&mut app, "Yes, once"), Some(Action::None));
        assert_eq!(app.grants.front().expect("it stands").pick, 1);
    }
    assert_eq!(clicks(&mut app, "Choose"), None);
}

#[test]
fn a_click_marks_how_to_leave_and_leaves_that_to_the_key() {
    let mut app = app();
    app.leaving = Some(Leaving::new(Going {
        turns: 1,
        ..Going::default()
    }));
    drawn(&mut app, 80, 24);
    app.leaving.as_mut().expect("the question").stand();
    for _ in 0..2 {
        clicks(&mut app, "Cancel");
        assert!(app.leaving.is_some() && !app.quit);
    }
    press(&mut app, KeyCode::Enter);
    assert!(app.leaving.is_none() && !app.quit, "it marked the second");
}

#[test]
fn a_click_on_the_marked_choice_answers_what_the_model_asks() {
    let mut app = asks(&["alpha", "beta"], false);
    assert_eq!(clicks(&mut app, "beta"), Some(Action::None));
    assert_eq!(app.question.as_ref().expect("it stands").pick, 1);
    assert!(app.read_the_box());
    let done = clicks(&mut app, "beta");
    assert!(
        matches!(
            &done,
            Some(Action::ResolveQuestion(_, QuestionReply::AnsweredChoices { choices, .. })) if *choices == ["beta"]
        ),
        "{done:?}"
    );
}

/// Two clicks that come as soon as the question does are no answer: it is `Enter` that they
/// come to, and that waits.
#[test]
fn a_double_click_on_a_question_that_just_came_up_answers_nothing() {
    let mut app = asks(&["alpha", "beta"], false);
    clicks(&mut app, "alpha");
    assert_eq!(clicks(&mut app, "alpha"), Some(Action::None));
    assert!(app.question.is_some());
}

/// What Servo asks before it goes on, such as whether to push, is answered by a key alone.
#[test]
fn a_click_only_marks_the_answer_to_what_lets_something_through() {
    let mut look = QuestionLook::default();
    look.only_choices = true;
    let page = QuestionPage::new(vec!["Proposed".to_owned()], "What it does", Vec::new());
    let plain = asks_with(&["Go on", "Not now"], false, look, None);
    let paged = asks_with(
        &["Go on", "Not now"],
        false,
        QuestionLook::default(),
        Some(Box::new(page)),
    );
    for mut app in [plain, paged] {
        app.read_the_box();
        for words in ["Go on", "Go on", "Enter", "Go on"] {
            let said = clicks(&mut app, words);
            assert!(
                matches!(said, None | Some(Action::None)),
                "{words}: {said:?}"
            );
        }
        match press(&mut app, KeyCode::Enter) {
            Action::ResolveQuestion(_, QuestionReply::AnsweredChoices { choices, .. }) => {
                assert_eq!(choices, ["Go on"]);
            }
            other => panic!("the key answers with what is marked: {other:?}"),
        }
    }
}

#[test]
fn a_click_checks_one_of_many() {
    let mut app = asks(&["alpha", "beta"], true);
    clicks(&mut app, "alpha");
    clicks(&mut app, "beta");
    clicks(&mut app, "alpha");
    let question = app.question.as_ref().expect("it stands");
    assert_eq!(question.selected, [false, true]);
}

#[test]
fn a_key_on_the_status_line_is_pressed_by_a_click() {
    let mut app = app();
    app.input.insert("first");
    assert_eq!(clicks(&mut app, "Newline"), Some(Action::None));
    type_in(&mut app, "second");
    assert_eq!(app.input.text(), "first\nsecond");
    app.push_block(crate::app::Block::Output("words".to_owned()));
    clicks(&mut app, "Browse");
    assert!(app.browses());
    clicks(&mut app, "Back");
    assert!(!app.browses());
    // The one that takes a line away from the model's turn asks what the key asks.
    assert_eq!(app.input.text(), "first\nsecond");
}

#[test]
fn a_click_in_the_prompt_places_the_cursor() {
    let mut app = app();
    app.input.insert("one two\nthree 日本 four");
    clicks(&mut app, "two");
    type_in(&mut app, "x");
    assert_eq!(app.input.text(), "one xtwo\nthree 日本 four");
    clicks(&mut app, "本");
    type_in(&mut app, "y");
    assert_eq!(app.input.text(), "one xtwo\nthree 日y本 four");

    // Under the end of a line is its end.
    let rows = frame(&mut app, 80, 24);
    let row = rows.iter().position(|row| row.contains("xtwo")).unwrap();
    app.click(&left(60, row as u16));
    type_in(&mut app, "z");
    assert_eq!(app.input.text(), "one xtwoz\nthree 日y本 four");
}

#[test]
fn a_click_in_the_prompt_comes_back_from_the_transcript() {
    let mut app = app();
    app.input.insert("a draft");
    app.push_block(crate::app::Block::Output("words".to_owned()));
    app.key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
    assert!(app.browses());
    clicks(&mut app, "draft");
    assert!(!app.browses());
    type_in(&mut app, "good ");
    assert_eq!(app.input.text(), "a good draft");
}

#[test]
fn a_click_on_the_arrow_sends_nothing() {
    let mut app = app();
    app.input.insert("not yet");
    assert!(matches!(clicks(&mut app, "→"), None | Some(Action::None)));
    assert_eq!(app.input.text(), "not yet");
}

#[test]
fn a_click_on_a_name_that_completes_writes_it_and_runs_nothing() {
    let mut app = app();
    app.candidates.push(crate::menu::Candidate {
        needs_more: false,
        inputs: Vec::new(),
        name: "tidy".to_owned(),
        summary: "Tidy the notes".to_owned(),
        aliases: Vec::new(),
        kind: crate::menu::Kind::Skill,
        label: None,
        state: None,
    });
    type_in(&mut app, "/ti");
    assert_eq!(clicks(&mut app, "Tidy the notes"), Some(Action::None));
    assert!(
        app.input.text().starts_with("/tidy"),
        "{}",
        app.input.text()
    );
}

#[test]
fn a_click_takes_an_earlier_prompt_once_it_is_marked() {
    let dir = tempfile::tempdir().expect("a directory");
    let mut history = History::at(Some(dir.path().join("history")));
    for prompt in ["the oldest", "the middle one", "the newest"] {
        history.push(prompt).expect("it is stored");
    }
    let mut app = App::new("a/model".to_owned(), history);
    app.key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
    clicks(&mut app, "the middle one");
    assert_eq!(app.input.text(), "");
    clicks(&mut app, "the middle one");
    assert_eq!(app.input.text(), "the middle one");
}

/// Only a plain click is one: with `Shift` held the terminal selects text.
#[test]
fn other_buttons_and_held_keys_are_no_click() {
    let mut app = app();
    app.input.insert("words");
    let rows = frame(&mut app, 80, 24);
    let row = rows.iter().position(|row| row.contains("words")).unwrap() as u16;
    let mut held = left(4, row);
    held.modifiers = KeyModifiers::SHIFT;
    let mut right = left(4, row);
    right.kind = MouseEventKind::Down(MouseButton::Right);
    let mut up = left(4, row);
    up.kind = MouseEventKind::Up(MouseButton::Left);
    for event in [held, right, up] {
        assert_eq!(app.click(&event), None);
    }
}

/// A click can land on any cell of any size of terminal.
#[test]
fn no_cell_of_the_main_view_faults() {
    let apps: [fn() -> App; 3] = [
        app,
        || standing(Asking::push()),
        || asks(&["alpha", "beta"], true),
    ];
    for make in apps {
        for (width, height) in [(1, 1), (12, 5), (30, 10), (80, 24)] {
            for y in 0..height {
                let mut app = make();
                app.input.insert("日本 a long line that wraps");
                frame(&mut app, width, height);
                for x in 0..width {
                    if app.click(&left(x, y)).is_some() {
                        frame(&mut app, width, height);
                    }
                }
            }
        }
    }
}

/// What came from the model cannot be under a click before it is drawn.
#[test]
fn a_click_is_for_what_was_drawn() {
    let mut app = app();
    let output: StreamItem = event(CommittedPayload::Notice {
        kind: servo_agent_plugin_sdk::NoticeKind::Feedback,
        message: "said".to_owned(),
        models: Vec::new(),
    });
    app.apply(output);
    assert_eq!(app.click(&left(3, 3)), None);
}

/// The question a session asks before it is open: a click marks a choice and trusts nothing.
#[test]
fn a_click_marks_a_choice_of_the_startup_question() {
    let mut app = app();
    app.asking(crate::app::StartupQuestion::new(
        "Project `/tmp/x` is not trusted.",
        "Trust this project?",
        vec!["Trust".to_owned(), "Decline".to_owned()],
    ));
    let clicks = |app: &mut App, words: &str| {
        let (x, y) = place(&frame(app, 80, 24), words);
        app.answer_startup(&crossterm::event::Event::Mouse(left(x, y)))
    };
    drawn(&mut app, 80, 24);
    clicks(&mut app, "Trust  ");
    assert_eq!(app.startup_pick, None, "it just came up");
    app.read_the_startup_question();
    for _ in 0..3 {
        assert_eq!(clicks(&mut app, "Trust  "), None);
        assert_eq!(app.startup_pick, Some(0));
    }
    assert_eq!(clicks(&mut app, "Choose"), None);
    let enter = crossterm::event::Event::Key(KeyEvent::from(KeyCode::Enter));
    assert_eq!(app.answer_startup(&enter), Some(true));
}

/// The name of a picture that the model showed opens the file that the session keeps of it.
#[test]
fn a_click_on_a_picture_that_was_shown_opens_it() {
    let mut app = app();
    let shown = |name: &str, kept: Option<&str>| crate::app::ShownPicture {
        name: name.to_owned(),
        caption: None,
        kept: kept.map(std::path::PathBuf::from),
    };
    app.push_block(Block::Pictures(vec![
        shown("before.png", Some("/s/blobs/a")),
        shown("after.png", Some("/s/blobs/b")),
        shown("gone.png", None),
    ]));
    let opens = |path: &str| Some(Action::OpenPicture(path.into()));
    assert_eq!(clicks(&mut app, "before.png"), opens("/s/blobs/a"));
    assert_eq!(clicks(&mut app, "after.png"), opens("/s/blobs/b"));
    assert_eq!(clicks(&mut app, "gone.png"), None);
}
