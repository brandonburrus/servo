use serde_json::json;
use servo_agent_plugin_sdk::LineName;

use super::*;
use crate::definition::Definition;
use crate::testing::{agents, definition, fake};

fn mentions(definitions: Vec<Definition>) -> Mentions {
    Mentions::new(Arc::new(agents(json!({}), definitions)))
}

/// `text` with every word of it that starts with an `@` as a name, unless it is a path.
fn line(text: &str) -> NamedLine {
    let words = text.match_indices('@').filter(|(start, _)| {
        let word = text[*start..].split(' ').next().unwrap_or_default();
        !word.contains('/')
    });
    let words = words.map(|(start, _)| {
        let length = text[start..].find(' ').unwrap_or(text.len() - start);
        let word = &text[start + 1..start + length];
        LineName::new(
            word.trim_end_matches([',', ':', '!']),
            start..start + length,
        )
    });
    NamedLine::new(text, words.collect())
}

#[test]
fn only_a_whole_name_as_it_is_written_is_an_agent() {
    let source = mentions(vec![definition("reviewer"), definition("v1.2")]);
    assert!(source.holds("reviewer", false));
    for other in ["Reviewer", "review", "./reviewer", "reviewer.rs", ""] {
        assert!(!source.holds(other, false), "{other}");
    }
    assert!(!source.holds("reviewer", true), "a quoted name is a path");
    assert!(!source.holds("v1.2", false), "a dot makes it a path");
}

#[tokio::test]
async fn the_agents_that_start_with_what_was_typed_are_offered() {
    let source = mentions(vec![
        definition("prereview"),
        definition("reviewer"),
        definition("v1.2"),
    ]);
    let rows = source.complete("re").await.rows;
    let [row] = rows.as_slice() else {
        panic!("{rows:?}")
    };
    assert_eq!(
        (row.value.as_str(), row.detail.as_str(), row.kind),
        ("reviewer", "The reviewer.", Some(CompletionKind::Agent))
    );
    assert_eq!(source.complete("").await.rows.len(), 2);
}

#[tokio::test]
async fn the_note_says_what_is_at_work_and_nothing_a_definition_wrote() {
    let mut lost = definition("lost");
    lost.model = Some("nowhere".to_owned());
    let source = mentions(vec![
        definition("busy"),
        definition("idle"),
        lost,
        definition("reviewer"),
    ]);
    let session = fake(0);
    for name in ["reviewer", "busy", "busy"] {
        let mut spec = source.agents.defined(name, None).unwrap();
        spec.task = "secret task".to_owned();
        session.start_child(spec).await.unwrap();
    }
    let text = "ask @reviewer, @idle @busy @lost @lost and @reviewer";
    let note = source.note(&line(text), Arc::new(session)).await.unwrap();
    let manual = note.manual.unwrap();
    let help = crate::pages::start();
    assert!(
        manual.ends_with(&help) && help.contains("--worktree"),
        "{manual}"
    );
    assert_eq!(
        note.text,
        "The user's message names these agents, and you do the delegating. Give each the part \
         of the message meant for it, when that part is due, with what it needs to know from \
         this conversation. If the message has no task for one, take the task from the \
         conversation, or ask the user when there is none.\n\
         - @reviewer: agent 1 is running. To go on with its work, message it with: agent send 1 \
         \"<message>\". It is named 2 times, because the user wants 2 separate agents of it, \
         each with its own part. Start a new one with: agent start --agent reviewer \"<task>\"\n\
         - @idle: none is running. Start a new one with: agent start --agent idle \"<task>\"\n\
         - @busy: agents 2 and 3 are running. To go on with the work of one, message it with: \
         agent send <id> \"<message>\". Start a new one with: agent start --agent busy \
         \"<task>\"\n\
         - @lost: none is running. No new one can start: its definition asks for a model that \
         agents.models does not have."
    );
}

#[tokio::test]
async fn a_program_is_named_like_a_definition() {
    let source = Mentions::new(Arc::new(crate::testing::with_programs(None)));
    assert!(source.holds("claude-code", false));
    let offered = source.complete("co").await;
    let names: Vec<&str> = offered.rows.iter().map(|it| it.value.as_str()).collect();
    assert_eq!(names, ["codex"]);
    let session: Arc<dyn SessionOps> = Arc::new(fake(0));
    let note = source.note(&line("have @codex look"), session).await;
    let note = note.unwrap().text;
    assert!(
        note.contains("- @codex: none is running. Start a new one with: agent start --agent codex"),
        "{note}"
    );
}
