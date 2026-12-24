use std::sync::Mutex;

use serde_json::json;
use servo_agent_sdk::testing::FakeSession;
use servo_agent_sdk::{AgentState, Error, PickItem, SessionOps, Sessions, SwitchTo, Switched};

use super::*;
use crate::testing::{agents, definition, fake};

/// A surface that keeps what it is told, and whether that was a short answer.
#[derive(Default)]
struct Surface(Mutex<Vec<(String, bool)>>);

#[async_trait]
impl FrontendServices for Surface {
    fn print(&self, markdown: &str) {
        self.0.lock().unwrap().push((markdown.to_owned(), false));
    }

    fn notice(&self, kind: NoticeKind, message: &str) {
        assert_eq!(kind, NoticeKind::Feedback);
        self.0.lock().unwrap().push((message.to_owned(), true));
    }

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(None)
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("the command never asks for the sessions")
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        Err(Error::Invalid("this surface opens no session".to_owned()))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

fn session() -> Arc<FakeSession> {
    Arc::new(fake(0))
}

/// The answer to a line, and whether it was a short one rather than a page.
async fn answered(slash: &AgentsSlash, args: &str, session: &Arc<FakeSession>) -> (String, bool) {
    let surface = Surface::default();
    slash
        .run(args, &surface, Arc::clone(session) as _)
        .await
        .unwrap();
    let printed = surface.0.lock().unwrap();
    assert_eq!(printed.len(), 1, "one line gets one answer");
    printed[0].clone()
}

async fn typed_with(slash: &AgentsSlash, args: &str, session: &Arc<FakeSession>) -> String {
    answered(slash, args, session).await.0
}

async fn typed(args: &str, session: &Arc<FakeSession>) -> String {
    let slash = AgentsSlash::new(Arc::new(agents(json!({}), Vec::new())));
    typed_with(&slash, args, session).await
}

#[tokio::test]
async fn every_spelling_of_the_list_shows_the_agents() {
    let session = session();
    for args in ["", "list", " ls "] {
        assert_eq!(typed(args, &session).await, "No agents", "{args:?}");
    }
    typed("start Fix it", &session).await;
    let listed = typed("", &session).await;
    assert!(listed.starts_with(TABLE_HEADER), "{listed}");
    assert!(
        listed.contains("\n| 1 | agent | running | 0 | - |"),
        "{listed}"
    );
    assert_eq!(
        typed("list all", &session).await,
        "/agents list takes no arguments"
    );
}

/// A list is a page to read, and every other answer is a remark beside the work.
#[tokio::test]
async fn only_a_list_with_something_in_it_is_printed() {
    let session = session();
    let slash = AgentsSlash::new(Arc::new(agents(json!({}), Vec::new())));
    for (args, short) in [
        ("", true),
        ("start Fix it", true),
        ("", false),
        ("send 1 also this", true),
        ("stop 1", true),
        ("stop 9", true),
        ("dance", true),
    ] {
        let (said, was_short) = answered(&slash, args, &session).await;
        assert_eq!(was_short, short, "{args:?}: {said}");
    }
}

/// A file that lists tools restricts an agent where it was written for and not here.
#[tokio::test]
async fn the_list_marks_a_definition_whose_fields_were_not_used() {
    let mut other = definition("other");
    other.unused = vec!["permissionMode".to_owned(), "tools".to_owned()];
    let slash = AgentsSlash::new(Arc::new(agents(json!({}), vec![definition("mine"), other])));
    let listed = typed_with(&slash, "", &session()).await;
    assert!(
        listed.starts_with("No agents\n\n| Definition |"),
        "{listed}"
    );
    assert!(
        listed.contains("\n| mine | /agents/mine.md | - |"),
        "{listed}"
    );
    assert!(
        listed.contains("\n| other | /agents/other.md | permissionMode, tools |"),
        "{listed}"
    );
}

#[tokio::test]
async fn start_takes_options_and_then_the_rest_of_the_line_as_the_task() {
    let session = session();
    let said = typed(
        "start --name parser --max-requests=3 --read-only  Fix the --name flag,  please",
        &session,
    )
    .await;
    assert_eq!(said, "Started agent 1 (parser)");
    let spec = session.started_agents()[0].spec().clone();
    assert_eq!(spec.task, "Fix the --name flag,  please");
    assert_eq!(spec.label.as_deref(), Some("parser"));
    assert_eq!(spec.limits.requests, Some(3));
    assert!(spec.read_only && !spec.awaited);
    typed("start -- --fork is broken", &session).await;
    assert_eq!(session.started_agents()[1].spec().task, "--fork is broken");
}

#[tokio::test]
async fn start_obeys_the_same_limits_as_the_command() {
    let session = session();
    for (args, said) in [
        ("start", "/agents start needs a task"),
        ("start --name x", "/agents start needs a task"),
        ("start --name", "--name needs a value"),
        (
            "start --name \"doc check\" t",
            "--name takes one word here, without quotes",
        ),
        (
            "start --name='doc check' t",
            "--name takes one word here, without quotes",
        ),
        ("start --bogus t", "unknown option --bogus"),
        (
            "start --worktree --read-only t",
            "--worktree cannot be combined with --read-only",
        ),
        (
            "start --agent nobody t",
            "no agent definition is called nobody, and there are no others",
        ),
    ] {
        assert_eq!(typed(args, &session).await, said, "{args}");
    }
    let off = AgentsSlash::new(Arc::new(agents(json!({"max_depth": 0}), Vec::new())));
    let refused = typed_with(&off, "start t", &session).await;
    assert!(refused.contains("agents.max_depth is 0"), "{refused}");
    assert!(session.started_agents().is_empty());

    for _ in 0..4 {
        typed("start t", &session).await;
    }
    assert_eq!(
        typed("start t", &session).await,
        "Started agent 5 (agent)\n\n5 agents are running or queued; each adds its own context and \
         cost"
    );
}

#[tokio::test]
async fn send_and_stop_reach_the_agent_they_name() {
    let session = session();
    typed("start t", &session).await;
    assert_eq!(
        typed("send 1 look  at  this", &session).await,
        "agent 1 is running; it reads the message at its next model request"
    );
    assert_eq!(session.started_agents()[0].sent(), ["look  at  this"]);
    assert_eq!(typed("stop 1", &session).await, "agent 1 is stopped");
    let info = session.agent("1").await.unwrap().unwrap().info().await;
    assert_eq!(info.state, AgentState::Stopped);
    for (args, said) in [
        ("send 1", "/agents send takes an id and a message"),
        ("send", "/agents send takes an id and a message"),
        ("stop", "stop needs the id of an agent"),
        (
            "stop 9",
            "no agent is called 9; this session has 1 (agent, stopped)",
        ),
        (
            "kill 1",
            "/agents does not take kill; it takes list, start, send, and stop",
        ),
    ] {
        assert_eq!(typed(args, &session).await, said, "{args}");
    }
}

#[test]
fn help_documents_every_spelling() {
    let slash = AgentsSlash::new(Arc::new(agents(json!({}), Vec::new())));
    assert_eq!(slash.name(), "agents");
    assert!(slash.aliases().is_empty());
    let docs = slash.subcommands();
    let names: Vec<&str> = docs.iter().map(|doc| doc.name.as_str()).collect();
    assert_eq!(names, ["list", "start", "send", "stop"]);
    assert_eq!(docs[0].aliases, ["ls"]);
    for spelling in ["/agents start", "/agents send", "/agents stop"] {
        assert!(slash.details().contains(spelling), "{spelling}");
    }
    for name in names {
        assert!(slash.usage().contains(name), "{name}");
    }
    assert!(!slash.summary().is_empty());
}
