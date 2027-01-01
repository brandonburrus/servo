//! What the tests of more than one module share.

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use async_trait::async_trait;
use servo_agent_plugin_sdk::testing::FakeSession;
use servo_agent_plugin_sdk::{
    AgentInfo, AgentOutcome, AgentProgram, AgentSent, ChildHandle, ChildSpec, Error, Event,
    EventStream, FoundProgram, HostContext, PluginConfig, ProgramPlace, Result, SessionId,
    SessionOps, SessionRef, Sha256Hex, Spawned, SpendLimits,
};
use tokio::io::AsyncWrite;

use crate::catalog::Catalog;
use crate::definition::Definition;
use crate::settings::Settings;
use crate::start::Agents;

/// A sink whose text can be read back.
#[derive(Clone, Default)]
pub(crate) struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    pub(crate) fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl AsyncWrite for Capture {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

pub(crate) fn config(settings: serde_json::Value, host: HostContext) -> PluginConfig {
    PluginConfig::new(settings.as_object().cloned().unwrap()).with_host(host)
}

/// A definition that says nothing past its name and description.
pub(crate) fn definition(name: &str) -> Definition {
    Definition {
        name: name.to_owned(),
        description: format!("The {name}."),
        instructions: Some(format!("Work as {name}.")),
        model: None,
        effort: None,
        read_only: false,
        worktree: false,
        commands: None,
        skills: Vec::new(),
        limits: SpendLimits::default(),
        sha256: Sha256Hex::new("abc"),
        path: PathBuf::from(format!("/agents/{name}.md")),
    }
}

/// What a session with these settings and definitions can start agents from.
pub(crate) fn agents(settings: serde_json::Value, definitions: Vec<Definition>) -> Agents {
    Agents {
        settings: Settings::read(&config(settings, HostContext::new())).unwrap(),
        catalog: Catalog {
            definitions,
            ..Catalog::default()
        },
        programs: Vec::new(),
        started_program: Default::default(),
        is_fixed: false,
    }
}

/// The agents of a project whose user has both programs and the definition `reviewer`, and let
/// the programs work as `allowed` says.
pub(crate) fn with_programs(allowed: Option<ProgramPlace>) -> Agents {
    let mut agents = agents(serde_json::json!({}), vec![definition("reviewer")]);
    let programs = AgentProgram::ALL.map(|name| FoundProgram::new(name, None, allowed));
    agents.programs = programs.to_vec();
    agents
}

/// The SDK's fake session, `depth` below the top one.
pub(crate) fn fake(depth: u8) -> FakeSession {
    FakeSession::new(|_| unreachable!("nothing asks for a snapshot")).at_depth(depth)
}

pub(crate) fn event(seq: u64, mut payload: serde_json::Value) -> Event {
    payload["seq"] = seq.into();
    payload["ts"] = "2026-12-23T00:00:00.000Z".into();
    serde_json::from_value(payload).unwrap()
}

/// A session whose agents are only what a test says they are, for what the SDK's
/// fake session does not play: agents below agents, a log to read, a read-only
/// session, a secret to scrub, and a call that fails.
#[derive(Clone, Default)]
pub(crate) struct Stage {
    pub(crate) agents: Vec<AgentInfo>,
    pub(crate) events: Vec<Event>,
    pub(crate) read_only: bool,
    pub(crate) fails: Option<Error>,
    /// What is said about each agent that starts.
    pub(crate) notes: Vec<String>,
}

impl SessionRef for Stage {
    fn id(&self) -> SessionId {
        SessionId::new("stage")
    }

    fn depth(&self) -> u8 {
        0
    }

    fn redact_text(&self, text: &str) -> String {
        text.replace("hunter2", "[redacted]")
    }
}

#[async_trait]
impl SessionOps for Stage {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        Err(Error::Other("no children".to_owned()))
    }

    async fn start_child(&self, _: ChildSpec) -> Result<Arc<dyn ChildHandle>> {
        if let Some(error) = &self.fails {
            return Err(error.clone());
        }
        let started = self.agents.first();
        let id = started
            .expect("a test that starts one says which")
            .id
            .clone();
        let stage = self.clone();
        Ok(Arc::new(Actor { stage, id }))
    }

    async fn agents(&self) -> Result<Vec<AgentInfo>> {
        Ok(self.agents.clone())
    }

    async fn agent(&self, id: &str) -> Result<Option<Arc<dyn ChildHandle>>> {
        let found = self.agents.iter().any(|info| info.id == id);
        Ok(found.then(|| {
            Arc::new(Actor {
                stage: self.clone(),
                id: id.to_owned(),
            }) as Arc<dyn ChildHandle>
        }))
    }

    fn read_only(&self) -> bool {
        self.read_only
    }
}

/// One agent of a [`Stage`].
struct Actor {
    stage: Stage,
    id: String,
}

#[async_trait]
impl ChildHandle for Actor {
    async fn info(&self) -> AgentInfo {
        let mut agents = self.stage.agents.iter();
        agents.find(|info| info.id == self.id).cloned().unwrap()
    }

    fn start_notes(&self) -> Vec<String> {
        self.stage.notes.clone()
    }

    async fn send(&self, _: &str) -> Result<AgentSent> {
        match &self.stage.fails {
            Some(error) => Err(error.clone()),
            None => Ok(AgentSent::Queued),
        }
    }

    async fn stop(&self) -> Result<AgentInfo> {
        Ok(self.info().await)
    }

    async fn wait(&self) -> Result<AgentOutcome> {
        Ok(AgentOutcome::new(self.info().await, None))
    }

    async fn events(&self) -> Result<Vec<Event>> {
        Ok(self.stage.events.clone())
    }

    async fn subscribe(&self, _: Option<u64>) -> Result<EventStream> {
        Ok(Box::pin(futures::stream::empty()))
    }
}
