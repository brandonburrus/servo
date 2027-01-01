//! A session and its agents over a [`FakeBackground`], for the tests of what is run
//! against one.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::Event;
use servo_agent_plugin_sdk::{
    AgentInfo, AgentOutcome, AgentSent, AgentState, BackgroundProcesses, ChildHandle, ChildSpec,
    Error, EventStream, ModelInfo, Result, SessionDriver, SessionId, SessionOps, SessionRef,
    SessionSnapshot, Spawned, TurnId, TurnOutcome,
};

use crate::manager::tests::FakeBackground;

/// The redaction every stubbed session applies.
pub(crate) fn redact(text: &str) -> String {
    text.replace("secret", "[redacted]")
}

pub(crate) struct StubSession {
    pub(crate) dir: PathBuf,
    pub(crate) background: Arc<FakeBackground>,
}

impl StubSession {
    /// A session under `root` with nothing started, and what holds its jobs.
    pub(crate) fn new(root: &Path) -> (Arc<Self>, Arc<FakeBackground>) {
        let dir = root.join("session");
        let background = Arc::new(FakeBackground::new(&dir));
        let session = Arc::new(Self {
            dir,
            background: Arc::clone(&background),
        });
        (session, background)
    }
}

#[async_trait]
impl SessionRef for StubSession {
    fn id(&self) -> SessionId {
        SessionId::from("sess_1")
    }

    fn depth(&self) -> u8 {
        0
    }

    fn dir(&self) -> Option<PathBuf> {
        Some(self.dir.clone())
    }

    fn background(&self) -> Option<Arc<dyn BackgroundProcesses>> {
        Some(Arc::clone(&self.background) as Arc<dyn BackgroundProcesses>)
    }

    fn redact_text(&self, text: &str) -> String {
        redact(text)
    }
}

#[async_trait]
impl SessionOps for StubSession {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn agent(&self, id: &str) -> Result<Option<Arc<dyn ChildHandle>>> {
        if id == "broken" {
            return Err(Error::Other("secret lookup failed".to_owned()));
        }
        let known = self.background.agents.lock().unwrap().contains_key(id);
        Ok(known.then(|| {
            Arc::new(StubAgent {
                id: id.to_owned(),
                background: Arc::clone(&self.background),
            }) as Arc<dyn ChildHandle>
        }))
    }
}

#[async_trait]
impl SessionDriver for StubSession {
    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn send(&self, _input: servo_agent_plugin_sdk::Input) -> Result<TurnId> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Ok(SessionSnapshot::default())
    }

    async fn interrupt(&self) -> Result<()> {
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(Error::Invalid("no turn".to_owned()))
    }

    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(Error::Invalid("not here".to_owned()))
    }
}

/// An agent the fake holds, which does nothing but stop.
struct StubAgent {
    id: String,
    background: Arc<FakeBackground>,
}

#[async_trait]
impl ChildHandle for StubAgent {
    async fn info(&self) -> AgentInfo {
        let agents = self.background.agents.lock().unwrap();
        let (label, state) = &agents[&self.id];
        AgentInfo::new(self.id.clone(), label.clone(), "task", *state)
    }

    async fn send(&self, _message: &str) -> Result<AgentSent> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn stop(&self) -> Result<AgentInfo> {
        {
            let mut agents = self.background.agents.lock().unwrap();
            let (_, state) = agents.get_mut(&self.id).unwrap();
            if state.is_live() {
                *state = AgentState::Stopped;
            }
        }
        Ok(self.info().await)
    }

    async fn wait(&self) -> Result<AgentOutcome> {
        let left = vec!["Its worktree stays.".to_owned()];
        Ok(AgentOutcome::new(self.info().await, None).with_notes(left))
    }

    async fn events(&self) -> Result<Vec<Event>> {
        Ok(Vec::new())
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Err(Error::Invalid("not here".to_owned()))
    }
}
