//! Questions in Markdown, in a box with and without room for all of them.

use servo_agent_plugin_sdk::QuestionRequest;

use super::*;

const LONG: &str = "Two things break with **large files**:\n\n- `POST /files` times out\n- The file is held in memory\n\n```mermaid\nflowchart LR\n  Browser -->|file| API\n  API --> Storage\n  API --> Database\n```\n\nWhich way should an upload take?";

fn asked(text: &str, details: &[&str], previews: &[&str]) -> Question {
    let owned = |all: &[&str]| all.iter().map(|it| (*it).to_owned()).collect();
    let look = QuestionRequest::new(text)
        .with_details(owned(details))
        .with_previews(owned(previews))
        .with_markdown()
        .look;
    owner_question(
        text,
        Some("Uploads"),
        &["Through the API", "Straight"],
        false,
    )
    .with_look(look)
}

fn shown(question: &Question, width: u16, height: u16) -> String {
    let (blocks, status) = (Vec::new(), Status::Idle);
    let mut screen = view(&blocks, &status);
    screen.question = Some(question);
    drawn_at(&screen, width, height)
}

#[test]
fn a_question_is_drawn_as_markdown_with_its_diagram() {
    let question = asked(LONG, &["Checks `each` file", "No **file** there"], &[]);
    let drawn = shown(&question, 100, 40);
    for said in [
        "Two things break with large files:",
        "• POST /files times out",
        "│ Browser ├",
        "Which way should an upload take?",
        "Checks each file",
    ] {
        assert!(drawn.contains(said), "{said}: {drawn}");
    }
    assert!(
        !drawn.contains("```") && !drawn.contains("to scroll"),
        "{drawn}"
    );
}

#[test]
fn a_question_that_does_not_fit_scrolls_and_keeps_what_it_asks() {
    let mut question = asked(LONG, &[], &[]);
    let first = shown(&question, 80, 20);
    assert!(first.contains("Two things break"), "{first}");
    assert!(first.contains("PageUp/PageDown to scroll"), "{first}");
    assert!(
        first.contains("Which way should an upload take?"),
        "{first}"
    );
    assert!(first.contains("Straight"), "{first}");

    assert!(question.scrolled.by(true, 100));
    let last = shown(&question, 80, 20);
    assert!(!last.contains("Two things break"), "{last}");
    assert!(last.contains("└──────────┘"), "{last}");
    assert!(last.contains("Which way should an upload take?"), "{last}");
    assert!(!question.scrolled.by(true, 1), "it is at its end");
}

#[test]
fn a_question_without_a_last_sentence_that_asks_still_scrolls_to_its_end() {
    let lines: Vec<String> = (0..30).map(|at| format!("- point {at}")).collect();
    let mut question = asked(&lines.join("\n"), &[], &[]);
    assert!(!shown(&question, 80, 20).contains("point 29"));
    question.scrolled.by(true, 100);
    let drawn = shown(&question, 80, 20);
    assert!(
        drawn.contains("point 29") && drawn.contains("of 30"),
        "{drawn}"
    );
    for height in 5..20 {
        shown(&question, 30, height);
    }
}

#[test]
fn a_question_of_a_plugin_keeps_its_marks() {
    let question = owner_question("Delete **/*.rs and `x`?", None, &["Yes", "No"], false);
    let drawn = shown(&question, 80, 24);
    assert!(drawn.contains("Delete **/*.rs and `x`?"), "{drawn}");
}

#[test]
fn a_preview_is_drawn_and_code_in_it_keeps_its_spaces() {
    let mermaid = "```mermaid\nflowchart LR\n  Send --> Next\n```";
    let question = asked("Which?", &[], &[mermaid, "```text\na     b\n```"]);
    for width in [120, 80] {
        let drawn = shown(&question, width, 40);
        assert!(
            drawn.contains("Preview") && drawn.contains("│ Send ├"),
            "{drawn}"
        );
    }
    let mut question = question;
    question.pick = 1;
    assert!(shown(&question, 120, 40).contains("a     b"));
}

/// The question has the whole width, also where a preview stands beside its choices.
#[test]
fn a_question_is_as_wide_as_its_box_over_a_preview() {
    let text = "A question that is longer than the column that the choices have beside a preview?";
    let question = asked(text, &[], &["one", "two"]);
    let drawn = shown(&question, 120, 40);
    assert!(drawn.contains(text), "{drawn}");
}
