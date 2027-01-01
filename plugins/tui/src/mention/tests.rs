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

/// The session is sent the words of a line, so that is where the names have to be.
#[test]
fn names_are_placed_in_the_words_that_are_sent() {
    let file = |name: &str| servo_agent_plugin_sdk::Attachment::new(name, name.as_bytes().to_vec());
    let mut input = crate::input::Input::default();
    input.insert("é @a.txt ");
    input.attach(file("b"));
    input.insert("with /okf @");
    input.attach(file("c"));
    input.insert("and @d.txt");
    let draft = input.draft();
    let sent = draft.words();
    assert_eq!(sent, "é @a.txt with /okf @and @d.txt");
    let found = names(&draft, &candidates());
    let named: Vec<&str> = found.into_iter().map(|name| &sent[name]).collect();
    assert_eq!(named, ["@a.txt", "/okf", "@d.txt"]);
}

/// An issue is a `#` that begins a word and the whole number after it, whatever sentence it
/// is in.
#[test]
fn an_issue_is_a_word_that_begins_with_a_hash() {
    for (text, named) in [
        ("fix #123 and #45.", vec!["#123", "#45"]),
        ("#1, #1", vec!["#1", "#1"]),
        ("#4294967295 #4294967296", vec!["#4294967295"]),
        ("#123abc #0 #0123 #include # #1_ a#2 #", Vec::new()),
        (r#"read @"notes #12.txt" for #3"#, vec!["#3"]),
        ("/review #12", Vec::new()),
        ("!echo #12", Vec::new()),
    ] {
        let draft = typed(text);
        assert_eq!(words(&draft, numbers(&draft)), named, "{text}");
    }
}

/// The `#` has to be typed. How the digits came does not matter.
#[test]
fn a_pasted_hash_names_no_issue() {
    let pasted = |range: Range<usize>| Draft {
        text: "fix #123 now".to_owned(),
        pasted: std::iter::once(range).collect(),
        ..Draft::default()
    };
    let draft = pasted(4..8);
    assert_eq!(words(&draft, numbers(&draft)), Vec::<&str>::new());
    let draft = pasted(5..8);
    assert_eq!(words(&draft, numbers(&draft)), ["#123"]);
}

/// A title is one name, whatever its words look like, and what is in a path is part of that.
#[test]
fn a_session_is_named_by_its_title_or_its_id() {
    let draft = Draft {
        text: "ask &\"fix @src #12 &0123\" or &01K3TA, not R&D, && or @\"a &0123\"".to_owned(),
        ..Draft::default()
    };
    let said = |ranges: Vec<Range<usize>>| -> Vec<String> {
        let words = ranges.into_iter().map(|range| draft.text[range].to_owned());
        words.collect()
    };
    let title = "&\"fix @src #12 &0123\"";
    assert_eq!(said(sessions(&draft)), [title, "&01K3TA"]);
    assert_eq!(said(numbers(&draft)), Vec::<String>::new());
    assert_eq!(said(names(&draft, &[])), [title, "&01K3TA", "@\"a &0123\""]);
}

/// Once the label of a file between them is cut, the ID and the word are one, and that names
/// nothing.
#[test]
fn an_id_that_a_file_ends_is_no_name() {
    let mut input = crate::input::Input::default();
    input.insert("&\"Docs\" and #12 or &01K3TA");
    input.attach(servo_agent_plugin_sdk::Attachment::new("a", b"a".to_vec()));
    input.insert("is broken");
    let draft = input.draft();
    let sent = draft.words();
    assert!(sent.ends_with("&01K3TAis broken"), "{sent}");
    let found = names(&draft, &[]);
    let named: Vec<&str> = found.into_iter().map(|name| &sent[name]).collect();
    assert_eq!(named, ["&\"Docs\"", "#12"]);
}
