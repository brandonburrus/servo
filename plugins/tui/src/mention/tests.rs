use super::*;
use crate::menu::Kind;

fn typed(text: &str) -> Draft {
    Draft {
        text: text.to_owned(),
        ..Draft::default()
    }
}

fn words(draft: &Draft, ranges: Vec<Range<usize>>) -> Vec<&str> {
    let ranges = ranges.into_iter();
    ranges.map(|range| &draft.text[range]).collect()
}

/// A mention is an `@` that begins a word, wherever it is. The punctuation of the
/// sentence around it stays with it: only the workspace says whether a path has it.
#[test]
fn a_mention_is_a_word_that_begins_with_an_at() {
    for (text, mentioned) in [
        (
            "look at @src/main.rs, and @notes.txt.",
            vec!["@src/main.rs,", "@notes.txt."],
        ),
        (r#"see @"my notes.txt" now"#, vec![r#"@"my notes.txt""#]),
        // An address is not one, nor is an `@` with no path.
        ("mail bob@example.com", Vec::new()),
        ("a lone @ here", Vec::new()),
        ("line one\n@a", vec!["@a"]),
        // An unclosed quote is the word it begins.
        (r#"@"never closed"#, vec![r#"@"never"#]),
    ] {
        let draft = typed(text);
        assert_eq!(words(&draft, ranges(&draft)), mentioned, "{text}");
    }
}

/// An `@` that was pasted is somebody else's: an annotation in code is not a
/// request for a file.
#[test]
fn a_pasted_at_is_not_a_mention() {
    let draft = Draft {
        text: "review @Override and @notes.txt".to_owned(),
        pasted: std::iter::once(7..16).collect(),
        ..Draft::default()
    };
    assert_eq!(words(&draft, ranges(&draft)), ["@notes.txt"]);
}

fn candidates() -> Vec<Candidate> {
    let named = |name: &str, kind| Candidate {
        name: name.to_owned(),
        kind,
        ..Candidate::default()
    };
    vec![named("okf", Kind::Skill), named("model", Kind::Command)]
}

/// The session refuses names that overlap or that hold nothing, so it is told of none.
#[test]
fn a_line_names_its_files_and_its_skills_in_order() {
    for (text, named) in [
        (
            "use /okf on @a.txt and /OKF or /okf, too",
            vec!["/okf", "@a.txt", "/OKF"],
        ),
        ("only words", Vec::new()),
        ("no /model and no /gone", Vec::new()),
        // The path has what looks like a skill in it.
        (
            r#"read @"the /okf file" and @b"#,
            vec![r#"@"the /okf file""#, "@b"],
        ),
    ] {
        let draft = typed(text);
        assert_eq!(words(&draft, names(&draft, &candidates())), named, "{text}");
    }
}

/// A line that was pasted from its first character on is text for the model, and what
/// opens like a command is offered no file.
#[test]
fn a_line_that_opens_like_a_command_names_no_file() {
    let draft = Draft {
        text: "/tmp/x with /okf and @a.txt".to_owned(),
        pasted: std::iter::once(0..6).collect(),
        ..Draft::default()
    };
    assert_eq!(words(&draft, names(&draft, &candidates())), ["/okf"]);
}
