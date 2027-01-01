use servo_agent_plugin_sdk::{CommittedPayload, LateAnswer, QuestionOutcome, QuestionRequest};

use super::super::permission::tests::{app, drawn, event, type_in};
use super::*;
use crate::app::clicking::tests::{left, place};

fn step(title: &str, question: &str, choices: &[&str]) -> QuestionStep {
    let mut request = QuestionRequest::new(question);
    request.title = Some(title.to_owned());
    request.choices = choices.iter().map(|it| (*it).to_owned()).collect();
    QuestionStep::of(request).expect("a step")
}

fn three() -> Vec<QuestionStep> {
    let mut migration = step(
        "Migration",
        "How should old rows be moved?",
        &["In the background", "In one migration"],
    );
    migration.look.recommended = Some(1);
    migration.look.first = 1;
    migration.look.details = vec![
        "No lock.".into(),
        "Locks the table for about 2 seconds.".into(),
    ];
    vec![
        step("Database", "Which database?", &["SQLite", "Postgres"]),
        migration,
        step("Naming", "What should the table be called?", &[]),
    ]
}

fn requested(id: &str, steps: Vec<QuestionStep>, later: bool) -> StreamItem {
    event(CommittedPayload::QuestionRequested {
        question_id: QuestionId::from(id.to_owned()),
        call_id: "call_q".into(),
        question: "What should the table be called?".to_owned(),
        title: Some("Naming".to_owned()),
        choices: Vec::new(),
        multiple: false,
        allow_blank: false,
        own_words: false,
        look: QuestionLook::default(),
        page: None,
        agent: None,
        steps,
        later,
    })
}

fn resolved(id: &str, outcome: QuestionOutcome, said: Option<LateAnswer>) -> StreamItem {
    event(CommittedPayload::QuestionResolved {
        question_id: QuestionId::from(id.to_owned()),
        outcome,
        said: said.map(Box::new),
    })
}

/// What was drawn, without the folder that the tests run in.
fn box_of(drawn: &str) -> &str {
    drawn.split_once('\n').map_or(drawn, |(_, rest)| rest)
}

fn press(app: &mut App, code: KeyCode, held: KeyModifiers) -> Action {
    if let Some(question) = &mut app.question {
        question.standing.stand();
    }
    app.key(KeyEvent::new(code, held))
}

fn tap(app: &mut App, code: KeyCode) -> Action {
    press(app, code, KeyModifiers::NONE)
}

fn asking(steps: Vec<QuestionStep>) -> App {
    let mut app = app();
    app.apply(requested("q1", steps, false));
    app
}

fn chose(choice: &str) -> Option<QuestionReply> {
    Some(QuestionReply::AnsweredChoices {
        choices: vec![choice.to_owned()],
        context: None,
    })
}

fn sent(action: Action) -> Vec<Option<QuestionReply>> {
    match action {
        Action::ResolveQuestion(_, QuestionReply::AnsweredSteps(replies)) => replies,
        other => panic!("{other:?}"),
    }
}

#[test]
fn several_questions_are_asked_one_after_another_and_sent_from_the_summary() {
    let mut app = asking(three());
    insta::assert_snapshot!("first", box_of(&drawn(&mut app, 70, 24)));
    assert_eq!(tap(&mut app, KeyCode::Enter), Action::None);
    insta::assert_snapshot!("second", box_of(&drawn(&mut app, 70, 24)));
    assert_eq!(tap(&mut app, KeyCode::Enter), Action::None);
    type_in(&mut app, "orders");
    tap(&mut app, KeyCode::Enter);
    insta::assert_snapshot!("summary", box_of(&drawn(&mut app, 70, 24)));
    let replies = sent(tap(&mut app, KeyCode::Enter));
    let named = Some(QuestionReply::Answered("orders".to_owned()));
    assert_eq!(replies, [chose("SQLite"), chose("In one migration"), named]);
    assert!(app.question.is_none());
}

#[test]
fn going_back_keeps_answers_and_drafts_and_one_can_be_left_out() {
    let mut app = asking(three());
    tap(&mut app, KeyCode::Enter);
    tap(&mut app, KeyCode::Right);
    type_in(&mut app, "ord");
    // The caret is behind the text, so the key moves it first.
    tap(&mut app, KeyCode::Left);
    assert_eq!(app.question.as_ref().expect("open").step(), 2);
    for _ in 0..3 {
        tap(&mut app, KeyCode::Left);
    }
    assert_eq!(app.question.as_ref().expect("open").step(), 1);
    tap(&mut app, KeyCode::Left);
    // Another choice that is only marked is no other answer.
    tap(&mut app, KeyCode::Down);
    for _ in 0..2 {
        tap(&mut app, KeyCode::Right);
    }
    assert_eq!(app.question.as_ref().expect("open").answer.text(), "ord");
    for _ in 0..4 {
        tap(&mut app, KeyCode::Right);
    }
    let said = drawn(&mut app, 70, 24);
    assert!(said.contains("Send 1 of 3"), "{said}");
    assert_eq!(said.matches("Not answered").count(), 2, "{said}");
    assert_eq!(
        sent(tap(&mut app, KeyCode::Enter)),
        [chose("SQLite"), None, None]
    );
}

#[test]
fn an_answer_is_changed_from_the_summary() {
    let mut app = asking(three());
    tap(&mut app, KeyCode::Enter);
    tap(&mut app, KeyCode::Enter);
    type_in(&mut app, "orders");
    tap(&mut app, KeyCode::Enter);
    tap(&mut app, KeyCode::Left);
    // What was answered in words is what stands in the field.
    type_in(&mut app, "_v2");
    tap(&mut app, KeyCode::Right);
    let replies = sent(tap(&mut app, KeyCode::Enter));
    assert_eq!(
        replies[2],
        Some(QuestionReply::Answered("orders_v2".to_owned()))
    );
}

#[test]
fn nothing_answered_cannot_be_sent() {
    let mut app = asking(three());
    for _ in 0..3 {
        tap(&mut app, KeyCode::Right);
    }
    assert_eq!(tap(&mut app, KeyCode::Enter), Action::None);
    let said = drawn(&mut app, 70, 24);
    assert!(said.contains("Nothing is answered yet. Go back, or decline."));
    assert!(!said.contains("Send"), "{said}");
    let declined = tap(&mut app, KeyCode::Esc);
    assert!(matches!(
        declined,
        Action::ResolveQuestion(_, QuestionReply::Declined)
    ));
}

#[test]
fn answers_are_thrown_away_only_by_a_second_escape() {
    let mut app = asking(three());
    tap(&mut app, KeyCode::Enter);
    assert_eq!(tap(&mut app, KeyCode::Esc), Action::None);
    let said = drawn(&mut app, 70, 24);
    assert!(said.contains("Press Esc again to decline all 3 questions."));
    let mut held = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    held.kind = KeyEventKind::Repeat;
    assert_eq!(app.key(held), Action::None);
    // Any step on takes it back.
    tap(&mut app, KeyCode::Right);
    assert_eq!(tap(&mut app, KeyCode::Esc), Action::None);
    assert!(matches!(
        tap(&mut app, KeyCode::Esc),
        Action::ResolveQuestion(_, QuestionReply::Declined)
    ));
}

/// A terminal that says so sends a held key as one that repeats, and any other sends it
/// again and again before the box has stood long enough.
#[test]
fn a_held_enter_answers_one_question_only() {
    let mut app = asking(three());
    tap(&mut app, KeyCode::Enter);
    let step = |app: &App| app.question.as_ref().expect("open").step();
    drawn(&mut app, 70, 24);
    app.caught_up();
    for _ in 0..20 {
        app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }
    assert_eq!(step(&app), 1);
    let mut held = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    held.kind = KeyEventKind::Repeat;
    app.question.as_mut().expect("open").standing.stand();
    app.key(held);
    assert_eq!(step(&app), 1);
}

#[test]
fn a_click_on_a_title_goes_there() {
    let mut app = asking(three());
    let screen = drawn(&mut app, 70, 24);
    let rows: Vec<String> = screen.lines().map(str::to_owned).collect();
    let (x, y) = place(&rows, "Naming");
    app.question.as_mut().expect("open").standing.stand();
    app.click(&left(x, y));
    assert_eq!(app.question.as_ref().expect("open").step(), 2);
}

fn previewed() -> App {
    let mut one = step(
        "Retry",
        "How should a failed upload be tried again?",
        &["A loop in upload()", "Not at all"],
    )
    .alone();
    let lines: Vec<String> = (1..=30).map(|at| format!("let line = {at};")).collect();
    one.look.previews = vec![format!("```rust\n{}\n```", lines.join("\n")), String::new()];
    let mut app = app();
    app.apply(event(one.requested("q1".into(), "call_q".into(), None)));
    app
}

#[test]
fn a_preview_stands_beside_the_choices_or_below_them() {
    let mut app = previewed();
    insta::assert_snapshot!("beside", box_of(&drawn(&mut app, 110, 30)));
    insta::assert_snapshot!("below", box_of(&drawn(&mut app, 70, 30)));
    let high = |said: String| {
        said.lines()
            .filter(|row| row.starts_with(['│', ' ']))
            .count()
    };
    let before = high(drawn(&mut app, 110, 30));
    tap(&mut app, KeyCode::Down);
    let after = drawn(&mut app, 110, 30);
    assert!(!after.contains("let line"), "{after}");
    assert_eq!(high(after), before, "the box keeps its size");
}

#[test]
fn a_long_preview_scrolls_with_a_key_and_starts_over_for_another_choice() {
    let mut app = previewed();
    drawn(&mut app, 110, 30);
    press(&mut app, KeyCode::Down, KeyModifiers::SHIFT);
    let said = drawn(&mut app, 110, 30);
    assert!(!said.contains("let line = 4;"), "{said}");
    assert!(said.contains("let line = 5;"), "{said}");
    for _ in 0..20 {
        press(&mut app, KeyCode::Down, KeyModifiers::SHIFT);
    }
    assert!(drawn(&mut app, 110, 30).contains("let line = 30;"));
    tap(&mut app, KeyCode::Down);
    tap(&mut app, KeyCode::Up);
    drawn(&mut app, 110, 30);
    tap(&mut app, KeyCode::Down);
    tap(&mut app, KeyCode::Up);
    assert!(drawn(&mut app, 110, 30).contains("let line = 30;"));
}

/// No size of the terminal makes the box draw past its edges or panic.
#[test]
fn the_boxes_fit_every_size() {
    let mut sure = asking(three());
    tap(&mut sure, KeyCode::Enter);
    tap(&mut sure, KeyCode::Esc);
    let mut summary = asking(three());
    for _ in 0..3 {
        tap(&mut summary, KeyCode::Right);
    }
    for mut app in [asking(three()), sure, summary, previewed()] {
        for width in [1, 5, 12, 30, 99, 100, 140] {
            for height in [1, 4, 8, 12, 20, 40] {
                drawn(&mut app, width, height);
            }
        }
    }
}

#[test]
fn one_that_waits_never_opens_by_itself_and_keeps_what_was_typed() {
    let mut app = app();
    app.input.insert("then add a test");
    app.apply(requested("q7", Vec::new(), true));
    insta::assert_snapshot!("waits", box_of(&drawn(&mut app, 70, 16)));
    assert!(app.question.is_none());

    press(&mut app, KeyCode::Char('y'), KeyModifiers::CONTROL);
    type_in(&mut app, "ord");
    insta::assert_snapshot!("waits_open", box_of(&drawn(&mut app, 70, 16)));
    assert_eq!(tap(&mut app, KeyCode::Esc), Action::None);
    assert!(app.question.is_none());
    assert_eq!(app.input.text(), "then add a test");

    press(&mut app, KeyCode::Char('y'), KeyModifiers::CONTROL);
    type_in(&mut app, "ers");
    let action = tap(&mut app, KeyCode::Enter);
    assert!(matches!(
        action,
        Action::ResolveQuestion(_, QuestionReply::Answered(text)) if text == "orders"
    ));
}

#[test]
fn one_that_waits_is_declined_with_a_key_of_its_own() {
    let mut app = app();
    app.apply(requested("q7", Vec::new(), true));
    press(&mut app, KeyCode::Char('y'), KeyModifiers::CONTROL);
    let action = press(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
    assert!(matches!(
        action,
        Action::ResolveQuestion(_, QuestionReply::Declined)
    ));
    // On any other question that key does nothing.
    let mut app = asking(Vec::new());
    let action = press(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
    assert_eq!(action, Action::None);
    assert!(app.question.is_some());
}

#[test]
fn several_that_wait_are_opened_one_after_another() {
    let mut app = app();
    for id in ["q1", "q2"] {
        app.apply(requested(id, Vec::new(), true));
    }
    assert!(drawn(&mut app, 70, 16).contains("2 questions wait for you"));
    let mut opened = Vec::new();
    for _ in 0..3 {
        press(&mut app, KeyCode::Char('y'), KeyModifiers::CONTROL);
        opened.push(app.question.as_ref().expect("open").id.to_string());
        tap(&mut app, KeyCode::Esc);
    }
    assert_eq!(opened, ["q1", "q2", "q1"]);
}

#[test]
fn what_waits_is_there_after_the_log_was_read_and_goes_when_it_is_over() {
    let mut app = app();
    app.replaying = true;
    for id in ["q1", "q2", "q3"] {
        app.apply(requested(id, Vec::new(), true));
    }
    app.apply(resolved("q1", QuestionOutcome::Withdrawn, None));
    app.replaying = false;
    // It is told again when the surface joins.
    app.apply(requested("q2", Vec::new(), true));
    assert_eq!(app.later.len(), 2);
    app.apply(resolved("q2", QuestionOutcome::Withdrawn, None));
    press(&mut app, KeyCode::Char('y'), KeyModifiers::CONTROL);
    app.drop_turn_questions();
    assert!(app.question.is_some(), "no turn has it");
    app.apply(resolved("q3", QuestionOutcome::Withdrawn, None));
    assert!(app.question.is_none() && app.later.is_empty());
}

#[test]
fn an_answer_that_came_late_and_a_refusal_are_said() {
    let said = |answer: Option<&str>| {
        LateAnswer::new(
            "for the model".to_owned(),
            "What should the table be called?".to_owned(),
            Some("Naming".to_owned()),
            answer.map(str::to_owned),
        )
    };
    let mut app = app();
    app.apply(event(CommittedPayload::QuestionAnswered {
        msg_id: "msg_1".into(),
        question_id: "q7".into(),
        said: said(Some("orders")),
    }));
    app.apply(resolved("q8", QuestionOutcome::Declined, Some(said(None))));
    insta::assert_snapshot!("answered_late", box_of(&drawn(&mut app, 80, 16)));
}
