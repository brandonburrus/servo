use std::path::Path;
use std::sync::Mutex;

use servo_agent_sdk::{AgentState, Error, PickItem, SessionOps, Sessions, SwitchTo, Switched};

use super::*;
use crate::stubs::StubSession;

/// A surface that only remembers what it was asked to print.
#[derive(Default)]
struct Surface(Mutex<Vec<String>>);

#[async_trait]
impl FrontendServices for Surface {
    fn print(&self, markdown: &str) {
        self.0.lock().unwrap().push(markdown.to_owned());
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

/// What `/jobs` prints for `args`.
async fn jobs(session: &Arc<StubSession>, args: &str) -> String {
    let surface = Surface::default();
    JobsSlash
        .run(
            args,
            &surface,
            Arc::clone(session) as Arc<dyn SessionHandle>,
        )
        .await
        .unwrap();
    surface.0.into_inner().unwrap().join("\n")
}

async fn start(session: &StubSession, cwd: &Path) {
    let host = Host::for_session(session as &dyn SessionOps);
    manager::start(
        &host,
        &["serve".to_owned()],
        Some("web"),
        cwd,
        None,
        1 << 20,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn the_table_holds_commands_and_agents_or_one_kind() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    assert_eq!(jobs(&session, "").await, "No background jobs");
    assert_eq!(jobs(&session, "list --only agents").await, "No agents");
    fake.put_agent("parser", AgentState::Running);
    start(&session, temp.path()).await;

    let all = jobs(&session, "").await;
    let rows: Vec<&str> = all.lines().skip(2).collect();
    assert_eq!(rows.len(), 2, "{all}");
    assert!(
        rows[0].starts_with("| `1` | parser | running | agent |"),
        "{all}"
    );
    assert!(rows[0].ends_with("| - | - |"), "{all}");
    assert!(
        rows[1].starts_with("| `2` | web | running | command |"),
        "{all}"
    );
    let commands = jobs(&session, "list --only commands").await;
    assert!(!commands.contains("parser"), "{commands}");
    assert_eq!(
        jobs(&session, "list --only 1").await,
        "--only takes agents or commands"
    );
}

#[tokio::test]
async fn logs_refuses_an_agent_and_points_the_owner_at_the_screen() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    fake.put_agent("parser", AgentState::Running);
    start(&session, temp.path()).await;
    let refused = jobs(&session, "logs 1").await;
    assert!(refused.contains("is an agent"), "{refused}");
    assert!(refused.contains("/agents"), "{refused}");
    assert_eq!(jobs(&session, "logs 2").await, "hello\n[redacted]\n");
    assert_eq!(
        jobs(&session, "logs 9").await,
        "Invalid: unknown background job 9"
    );
}

#[tokio::test]
async fn kill_stops_agents_and_commands() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    fake.put_agent("parser", AgentState::Running);
    start(&session, temp.path()).await;
    assert_eq!(jobs(&session, "kill 1").await, "stopped");
    assert!(fake.killed.lock().unwrap().is_empty());
    assert_eq!(jobs(&session, "kill 2").await, "killed");
    assert_eq!(
        jobs(&session, "kill 9").await,
        "Invalid: unknown background job 9"
    );
    assert_eq!(
        jobs(&session, "kill broken").await,
        "[redacted] lookup failed"
    );
}

#[test]
fn slash_metadata_names_only_the_safe_spellings() {
    let slash = JobsSlash;
    assert_eq!(slash.name(), "jobs");
    assert!(slash.aliases().is_empty());
    assert!(slash.details().contains("never starts"));
    assert!(slash.usage().contains("logs <id>"));
    assert!(slash.usage().contains("--only agents|commands"));
    assert!(slash.details().contains("`/agents`"));
}

#[test]
fn slash_subcommands_are_the_forms_it_takes() {
    let taken: Vec<String> = JobsSlash
        .subcommands()
        .iter()
        .map(|doc| doc.spelled())
        .collect();
    assert_eq!(
        taken,
        [
            "/list [--only agents|commands]",
            "/logs <id> [--tail N | --from BYTE]",
            "/kill <id>"
        ]
    );
}
