use super::*;
use crate::file::parse;

fn workflow() -> Workflow {
    let text = "\
---
name: improve
description: Improve a file
inputs:
  file (file): The file
  goal (text): What to reach
  score (number, default 8): The score
  depth (one of quick, very deep, optional): How far
  again (yes/no, optional): Whether to go on
  tags (list, optional): What it is about
---

# Do

Work.
";
    parse(text).unwrap()
}

fn given(pairs: &[(&str, &[&str])]) -> Given {
    let own = |values: &[&str]| values.iter().map(|it| (*it).to_owned()).collect();
    let pairs = pairs.iter();
    pairs
        .map(|(name, values)| ((*name).to_owned(), own(values)))
        .collect()
}

#[test]
fn named_inputs_come_first_and_the_rest_is_text() {
    let workflow = workflow();
    let read = |text: &str| read(&workflow, text).unwrap();
    assert_eq!(read(""), given(&[]));
    assert_eq!(
        read("file=src/a.rs score=9 and mind = the tests"),
        given(&[
            ("file", &["src/a.rs"]),
            ("score", &["9"]),
            ("goal", &["and mind = the tests"]),
        ])
    );
    assert_eq!(
        read(r#"goal="say \"hi\" \\ there" tags=a tags="b c""#),
        given(&[("goal", &[r#"say "hi" \ there"#]), ("tags", &["a", "b c"])])
    );
    // A quote that does not end takes the rest.
    assert_eq!(
        read("goal=\"to the end"),
        given(&[("goal", &["to the end"])])
    );
    // With all that is needed there, text is for one that can be left out.
    assert_eq!(
        read("file=a goal=b 9"),
        given(&[("file", &["a"]), ("goal", &["b"]), ("score", &["9"])])
    );
}

#[test]
fn text_that_no_input_takes_is_refused() {
    let all = "file=a goal=b score=1 depth=quick again=yes tags=x and more";
    let refused = read(&workflow(), all).unwrap_err();
    assert_eq!(
        refused,
        "every input has a value already, so nothing takes `and more`"
    );
    let mut none = workflow();
    none.inputs.clear();
    let refused = read(&none, "more").unwrap_err();
    assert_eq!(refused, "improve takes no inputs");
}

#[test]
fn a_line_reads_back_as_what_it_was_made_of() {
    let workflow = workflow();
    let values = given(&[
        ("file", &["a b.rs"]),
        ("goal", &[r#"a "b" \c"#]),
        ("tags", &["x", ""]),
    ]);
    let line = line("improve", &workflow, &values);
    assert_eq!(
        line,
        r#"/improve file="a b.rs" goal="a \"b\" \\c" tags=x tags="" "#
    );
    let back = read(&workflow, line.strip_prefix("/improve").unwrap());
    assert_eq!(back.unwrap(), values);
}

#[test]
fn the_end_of_a_line_is_finished() {
    let workflow = workflow();
    let rows = |text: &str| match finish(&workflow, text) {
        Typing::Rows(rows) => rows.into_iter().map(|row| row.value).collect::<Vec<_>>(),
        Typing::File { before, typed } => vec![format!("{before}|{typed}")],
    };
    assert_eq!(
        rows(""),
        ["file=", "goal=", "score=", "depth=", "again=", "tags="]
    );
    // One that has a value is not offered again, unless it is a list.
    assert_eq!(
        rows("tags=a goal=b "),
        [
            "tags=a goal=b file=",
            "tags=a goal=b score=",
            "tags=a goal=b depth=",
            "tags=a goal=b again=",
            "tags=a goal=b tags="
        ]
    );
    assert_eq!(rows("sc"), ["score="]);
    assert_eq!(rows("file=@src/c"), ["file=|src/c"]);
    assert_eq!(rows("goal=x file="), ["goal=x file=|"]);
    assert_eq!(rows("depth="), ["depth=quick ", "depth=\"very deep\" "]);
    assert_eq!(rows("depth=QU"), ["depth=quick "]);
    assert_eq!(rows("again=yes"), [""; 0]);
    assert_eq!(rows("score="), [""; 0]);
    assert_eq!(rows("some text fi"), [""; 0]);
    assert_eq!(rows("goal=\"some text"), [""; 0]);
}

#[test]
fn a_form_asks_for_each_type() {
    let workflow = workflow();
    let asked = |at: usize| asked(&workflow.inputs[at], Vec::new(), None);
    assert_eq!(asked(0).takes, InputTakes::File);
    assert!(!asked(0).optional);
    assert_eq!(asked(1).takes, InputTakes::Text);
    assert_eq!(asked(2).takes, InputTakes::Number);
    assert_eq!(asked(2).default.as_deref(), Some("8"));
    assert!(matches!(asked(3).takes, InputTakes::Choice { choices } if choices[1] == "very deep"));
    assert!(matches!(asked(4).takes, InputTakes::Choice { choices } if choices == ["yes", "no"]));
    assert_eq!(asked(5).takes, InputTakes::Several);
    assert!(asked(5).optional && asked(5).default.is_none());
}

/// What a handoff writes for a workflow says what was written, whatever is in it.
#[test]
fn a_message_that_was_handed_off_is_read_whole() {
    let message = "Say \"hi\" in C:\\x\n\nand score=9 -- --stop \\";
    let line = servo_agent_plugin_sdk::handoff::starts_workflow("improve", "goal", message);
    let inputs = line.strip_prefix("start improve ").unwrap();
    assert_eq!(
        read(&workflow(), inputs).unwrap(),
        given(&[("goal", &[message])])
    );
}
