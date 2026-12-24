use std::cell::RefCell;

use super::*;

fn answering(values: &[&str]) -> Option<BoxFuture<'static, Vec<Completion>>> {
    let rows: Vec<Completion> = values
        .iter()
        .map(|value| Completion::new(*value, "about it"))
        .collect();
    Some(Box::pin(async move { rows }))
}

/// Follow each line in turn, and say which were asked about.
fn follow(offers: &mut Offers, lines: &[Option<(&str, &str)>]) -> Vec<String> {
    let asked = RefCell::new(Vec::new());
    for line in lines {
        offers.follow(*line, |name, args| {
            asked.borrow_mut().push(format!("{name} {args}"));
            answering(&["x"])
        });
    }
    asked.into_inner()
}

#[tokio::test]
async fn a_command_is_asked_once_at_a_time_and_again_once_it_has_answered() {
    let mut offers = Offers::default();

    let asked = follow(
        &mut offers,
        &[Some(("resume", "a")), Some(("resume", "ab"))],
    );
    assert_eq!(asked, ["resume a"], "one question is out at a time");

    let offered = offers.landed().await;
    assert_eq!((offered.name.as_str(), offered.rows.len()), ("resume", 1));
    assert!(!offers.is_waiting());

    let asked = follow(
        &mut offers,
        &[Some(("resume", "ab")), Some(("resume", "ab"))],
    );
    assert_eq!(asked, ["resume ab"], "the newest line, once");
}

#[test]
fn another_command_or_no_command_drops_the_question_that_was_out() {
    let mut offers = Offers::default();

    let asked = follow(&mut offers, &[Some(("resume", "a")), Some(("help", "a"))]);
    assert_eq!(asked, ["resume a", "help a"]);

    follow(&mut offers, &[None]);
    assert!(!offers.is_waiting());
    assert_eq!(follow(&mut offers, &[Some(("help", "a"))]), ["help a"]);
}

#[test]
fn a_name_no_command_answers_to_is_waited_on_by_nothing() {
    let mut offers = Offers::default();

    offers.follow(Some(("nope", "a")), |_, _| None);

    assert!(!offers.is_waiting());
}

#[test]
fn what_an_answer_says_reaches_the_screen_without_control_characters() {
    let drawn = row(Completion::new("a\u{1b}[31m", "two\nlines").with_label("\u{7}bell"));

    for text in [
        drawn.name.as_str(),
        drawn.summary.as_str(),
        drawn.label.as_deref().expect("a label"),
    ] {
        assert!(!text.chars().any(char::is_control), "{text:?}");
    }
}
