use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;
use servo_agent_plugin_sdk::testing::FakeSession;
use servo_agent_plugin_sdk::{
    AgentState, Error, PickItem, SessionOps, Sessions, SwitchTo, Switched,
};

use super::*;
use crate::testing::{agents, definition, fake};

/// A surface that keeps what it is told, and whether that was a short answer.
#[derive(Default)]
struct Surface {
    said: Mutex<Vec<(String, bool)>>,
    /// Whether the command said that it did its work.
    done: AtomicBool,
}

#[async_trait]
impl FrontendServices for Surface {
    fn print(&self, markdown: &str) {
        self.said.lock().unwrap().push((markdown.to_owned(), false));
    }

    fn notice(&self, kind: NoticeKind, message: &str) {
        assert_eq!(kind, NoticeKind::Feedback);
        self.said.lock().unwrap().push((message.to_owned(), true));
    }

    fn done(&self) {
        self.done.store(true, Ordering::SeqCst);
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
    let printed = surface.said.lock().unwrap();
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

#[tokio::test]
async fn the_list_says_what_each_definition_is_for_and_what_it_runs_with() {
    let mut full = definition("full");
    full.model = Some("sonnet".to_owned());
    full.description = "Reviews a diff | finds bugs. Use it after a change.".to_owned();
    full.commands = Some(vec!["mcp-github".to_owned(), "skill*".to_owned()]);
    let mut long = definition("long");
    long.model = Some("haiku".to_owned());
    long.description = "word, ".repeat(60);
    long.commands = Some(Vec::new());
    let settings = json!({"models": {"sonnet": "anthropic/claude-sonnet-5-6"}});
    let slash = AgentsSlash::new(Arc::new(agents(
        settings,
        vec![definition("mine"), full, long],
    )));
    let session = session();
    let listed = typed_with(&slash, "", &session).await;
    let rows: Vec<&str> = listed.lines().collect();
    assert_eq!(
        rows[..4],
        [
            "| Name | Model | Description | Commands |",
            "|---|---|---|---|",
            "| mine | inherit | The mine. | all |",
            "| full | anthropic/claude-sonnet-5-6 | Reviews a diff \\| finds bugs. | mcp-github, \
             skill* |",
        ]
    );
    // A name nobody has set is as the file has it, and says so once an agent starts.
    let cut = rows[4]
        .strip_prefix("| long | haiku | word, word, ")
        .and_then(|row| row.strip_suffix(", word... | none |"))
        .unwrap_or_else(|| panic!("{}", rows[4]));
    assert!(cut.len() < 120, "{cut}");

    typed("start Fix it", &session).await;
    let listed = typed_with(&slash, "", &session).await;
    assert!(listed.starts_with(TABLE_HEADER), "{listed}");
    assert!(
        listed.contains("\n\n| Name | Model | Description |"),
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
    assert!(spec.read_only);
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

/// Whether `/agents <args>` says that it did its work.
async fn did_its_work(args: &str, session: &Arc<FakeSession>) -> bool {
    let slash = AgentsSlash::new(Arc::new(agents(json!({}), Vec::new())));
    let surface = Surface::default();
    slash
        .run(args, &surface, Arc::clone(session) as _)
        .await
        .unwrap();
    surface.done.into_inner()
}

/// The word that answers is all there is to see of any of these. An agent that has ended
/// is as stopped as it was asked to be, and that there are none is what a list was asked.
#[tokio::test]
async fn an_agent_listed_started_told_or_stopped_is_work_done() {
    let session = session();
    for args in ["", "start Fix it", "send 1 also this", "stop 1", "stop 1"] {
        assert!(did_its_work(args, &session).await, "/agents {args}");
    }
}

#[tokio::test]
async fn what_agents_refuses_is_not_work_done() {
    let session = session();
    typed("start Fix it", &session).await;
    for args in [
        "list all",
        "start",
        "start --bogus t",
        "start --agent nobody t",
        "send 1",
        "send 9 hello",
        "stop",
        "stop 1 9",
        "dance",
    ] {
        assert!(!did_its_work(args, &session).await, "/agents {args}");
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

/// What a handoff writes for an agent says what was written, whatever is in it.
#[test]
fn a_message_that_was_handed_off_is_the_task() {
    let message = "--model \"x\" is\n\nnot -- an option";
    let line = servo_agent_plugin_sdk::handoff::starts_agent("reviewer", Some("low"), message);
    let request = parse_start(line.strip_prefix("start ").unwrap()).unwrap();
    let Request::Start { options, task } = request else {
        panic!("it starts one");
    };
    assert_eq!(task, message);
    assert_eq!(options.agent.as_deref(), Some("reviewer"));
    assert_eq!(
        options.effort.map(|it| it.to_string()).as_deref(),
        Some("low")
    );
}
