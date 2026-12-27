use serde_json::json;
use servo_agent_sdk::testing::FakeSession;
use servo_agent_sdk::{AgentState, LineName};

use super::*;
use crate::definition::Definition;
use crate::testing::{Stage, agents, definition, fake};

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

async fn direct(session: &Arc<FakeSession>, text: &str) -> Result<Option<DirectLine>> {
    let source = mentions(vec![definition("reviewer"), definition("tester")]);
    source.direct(&line(text), Arc::clone(session) as _).await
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
async fn a_line_starts_an_agent_and_the_next_one_reaches_it() {
    let session = Arc::new(fake(0));
    let started = direct(&session, "  @reviewer, check @src/x.rs  ").await;
    assert_eq!(
        started.unwrap(),
        Some(DirectLine::new("1", "reviewer", true))
    );
    let told = direct(&session, "@reviewer and the tests").await.unwrap();
    assert_eq!(told, Some(DirectLine::new("1", "reviewer", false)));
    let agents = session.started_agents();
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0].spec().task, "check @src/x.rs");
    assert_eq!(agents[0].sent(), ["and the tests"]);
}

#[tokio::test]
async fn one_that_ended_is_not_continued() {
    let session = Arc::new(fake(0));
    direct(&session, "@reviewer one").await.unwrap();
    session.started_agents()[0].finish(AgentState::Finished, None);
    let started = direct(&session, "@reviewer two").await.unwrap();
    assert_eq!(started, Some(DirectLine::new("2", "reviewer", true)));
    assert!(session.started_agents()[0].sent().is_empty());
}

#[tokio::test]
async fn with_two_at_work_or_two_named_the_session_decides() {
    let session = Arc::new(fake(0));
    let named = direct(&session, "@reviewer look and @tester run").await;
    assert_eq!(named.unwrap(), None);
    assert!(session.started_agents().is_empty());
    let twice = direct(&session, "@reviewer look @reviewer run").await;
    assert_eq!(twice.unwrap(), None, "the same one twice is two");
    assert!(session.started_agents().is_empty());

    direct(&session, "@reviewer look").await.unwrap();
    let source = mentions(vec![definition("reviewer")]);
    let mut start = source.agents.defined("reviewer", None).unwrap();
    start.task = "more".to_owned();
    session.start_child(start).await.unwrap();
    assert_eq!(direct(&session, "@reviewer go on").await.unwrap(), None);
    assert!(
        session
            .started_agents()
            .iter()
            .all(|agent| agent.sent().is_empty())
    );
}

#[tokio::test]
async fn what_cannot_be_done_is_said() {
    let session = Arc::new(fake(0));
    let empty = direct(&session, "@reviewer  ").await.unwrap_err();
    assert_eq!(empty.message(), "Say what reviewer should do");
    let source = mentions(vec![definition("reviewer")]);
    let files = line("@reviewer look").with_files(true);
    let files = source.direct(&files, Arc::clone(&session) as _).await;
    assert!(files.unwrap_err().message().contains("attached file"));
    let refused = Stage {
        fails: Some(Error::Locked("not now".to_owned())),
        ..Stage::default()
    };
    let words = line("@reviewer look");
    let refused = source.direct(&words, Arc::new(refused));
    assert_eq!(refused.await.unwrap_err().message(), "not now");
    assert!(session.started_agents().is_empty());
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
    assert_eq!(
        note,
        "The owner's message names these agents. Give each the part of the message meant for \
         it, when that part is due.\n\
         - @reviewer: agent 1 is running. Message it with: agent send 1 \"<message>\" \
         It is named 2 times, because the owner wants 2 separate agents of it, each with its \
         own part. Start each new one with: agent start --agent reviewer \"<task>\"\n\
         - @idle: none is running. Start one with: agent start --agent idle \"<task>\"\n\
         - @busy: agents 2 and 3 are running. Message one with: agent send <id> \"<message>\"\n\
         - @lost: none is running, and none can start: its definition asks for a model that \
         agents.models does not have."
    );
}
