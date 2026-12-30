use super::*;
use crate::testing::{pasted, ran, replied, typed as by_hand};

fn mixed() -> PastWords {
    // "never " and " to main" are typed, and "push" is pasted.
    PastWords::new("never push to main", vec![0..6, 10..18])
}

#[test]
fn only_typed_words_can_be_quoted_and_never_over_what_is_between() {
    let words = mixed();
    assert_eq!(
        typed(&words).as_deref(),
        Some("never [pasted text left out] to main")
    );
    assert!(has_typed(&words, "TO  main"));
    assert!(!has_typed(&words, "push"));
    assert!(!has_typed(&words, "never push to main"));
    assert!(!has_typed(&words, " "));
    assert_eq!(typed(&PastWords::new("all of it", Vec::new())), None);
}

#[test]
fn a_range_that_fits_nowhere_proves_nothing() {
    let words = PastWords::new("né", vec![0..2, 5..9]);
    assert_eq!(typed(&words), None);
    assert!(!has_typed(&words, "né"));
}

#[test]
fn a_session_is_told_part_by_part() {
    let mut parts = vec![
        PastPart::new(1, PastWhat::Owner(mixed())),
        replied(2, "I'll push."),
        ran(3, "git push", false),
    ];
    parts.push(PastPart::new(
        4,
        PastWhat::Refused {
            line: "rm -r x".to_owned(),
            reason: Some(PastWords::new("no", std::iter::once(0..2).collect())),
        },
    ));
    parts.push(PastPart::new(
        5,
        PastWhat::Undone {
            files: vec!["a.rs".to_owned()],
        },
    ));
    let text = Text::new(PastText::new(parts, 5), 10_000, 0);
    assert_eq!(
        text.json(),
        json!([
            {"n": 1, "user": [{"typed": "never "}, {"not_typed": "push"}, {"typed": " to main"}]},
            {"n": 2, "model": "I'll push."},
            {"n": 3, "command": "git push", "run_by": "model", "ended": "failed"},
            {"n": 4, "user_said_no_to": "rm -r x", "why": [{"typed": "no"}]},
            {"n": 5, "user_undid_changes_to": ["a.rs"]},
        ])
    );
    assert_eq!(text.typed_after(1), ["no"]);
}

#[test]
fn a_long_session_is_read_from_its_end() {
    let parts = (1..=50).map(|n| by_hand(n, &"word ".repeat(40))).collect();
    let text = Text::new(PastText::new(parts, 50), 500, 0);
    assert!(
        text.left_out > 30 && text.left_out < 50,
        "{}",
        text.left_out
    );
    assert!(text.part(50).is_some() && text.part(1).is_none());
}

#[test]
fn a_session_is_worth_reading_when_somebody_typed_in_it_and_it_went_on() {
    let worth = |parts: Vec<PastPart>, since| {
        Text::new(PastText::new(parts, 9), 10_000, since).is_worth_it()
    };
    assert!(worth(vec![by_hand(1, "do it"), replied(2, "done")], 0));
    assert!(worth(vec![by_hand(1, "do it"), replied(2, "done")], 1));
    assert!(!worth(vec![by_hand(1, "do it"), replied(2, "done")], 2));
    // As a script starts one.
    assert!(!worth(vec![pasted(1, "do it"), ran(2, "ls", true)], 0));
}
