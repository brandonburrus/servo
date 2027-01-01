use super::*;

fn changes(old: &str, new: &str) -> Vec<(Option<TaskChange>, String)> {
    let parts = compared(old, new).into_iter().map(|part| match part {
        ReviewPart::Markdown { text, change } => (change, text),
        other => panic!("{other:?}"),
    });
    parts.collect()
}

#[test]
fn blocks_that_changed_are_marked_between_those_that_stay() {
    let old = "a\n\n```\nb\n\nc\n```\n\nd";
    let new = "a\n\n```\nb\n\nC\n```\n\nd\n\ne";
    assert_eq!(
        changes(old, new),
        [
            (None, "a".to_owned()),
            (Some(TaskChange::Removed), "```\nb\n\nc\n```".to_owned()),
            (Some(TaskChange::New), "```\nb\n\nC\n```".to_owned()),
            (None, "d".to_owned()),
            (Some(TaskChange::New), "e".to_owned()),
        ]
    );
    assert_eq!(changes(old, old).len(), 1);
    assert!(changes("", "").is_empty());
}

#[test]
fn an_answer_says_what_becomes_of_the_notes() {
    let first = answers(false, true, &Offers::default());
    let label = |at: usize, noted| first[at].words(noted, &[]);
    assert_eq!(label(0, true).0, "Approve with notes");
    assert_eq!(label(0, false).1, "Servo starts with the first task.");
    assert_eq!(
        label(2, true).1,
        "Servo stops here and waits for you. Your notes are not sent."
    );
    assert!(first[1].needs_notes);
    assert_eq!(answers(true, true, &Offers::default())[2].id, KEEP);
}
