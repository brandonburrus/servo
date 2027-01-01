//! Running a project's server as the model's commands run.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use rmcp::RoleClient;
use rmcp::service::{RxJsonRpcMessage, TxJsonRpcMessage};
use rmcp::transport::Transport;
use rmcp::transport::async_rw::AsyncRwTransport;
use servo_agent_plugin_sdk::{Confinement, ExecChild, Signal};
use tokio::io::{AsyncRead, AsyncWrite};

/// How long a server gets to leave by itself, and then again once it is told to.
const LEAVING: Duration = Duration::from_secs(3);

type Reads = Box<dyn AsyncRead + Send + Unpin>;
type Writes = Box<dyn AsyncWrite + Send + Unpin>;

/// Where the connections of a session learn what its commands run in now, and in which folder.
#[derive(Default)]
pub(crate) struct Place {
    now: Mutex<Option<Now>>,
    /// The folder of the session, once it has started.
    session: OnceLock<PathBuf>,
    /// The folder of the first caller, where no session started it.
    caller: OnceLock<PathBuf>,
}

/// Says what the commands run in when it is asked, since a reload replaces it.
type Now = Arc<dyn Fn() -> Option<Confinement> + Send + Sync>;

impl Place {
    pub(crate) fn set(&self, now: Now) {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
    }

    pub(crate) fn now(&self) -> Option<Confinement> {
        let now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        let now = now.clone();
        now.and_then(|now| now())
    }

    /// Record the folder that the session runs in. The first one stays.
    pub(crate) fn set_session_folder(&self, folder: &Path) {
        let _ = self.session.set(folder.to_path_buf());
    }

    /// Record where a caller runs, which counts while no session has said. The first one
    /// stays, so a server is in the same folder whoever asks for it next.
    pub(crate) fn called_from(&self, folder: &Path) {
        let _ = self.caller.set(folder.to_path_buf());
    }

    /// The folder that servers start in, once a session or a caller has settled it.
    pub(crate) fn known_folder(&self) -> Option<&Path> {
        let known = self.session.get().or_else(|| self.caller.get());
        known.map(PathBuf::as_path)
    }

    /// The same, or that of this process when nothing has settled it. That guess settles
    /// nothing.
    pub(crate) fn folder(&self) -> PathBuf {
        match self.known_folder() {
            Some(folder) => folder.to_path_buf(),
            None => std::env::current_dir().unwrap_or_default(),
        }
    }
}

/// A program that an executor started, as an MCP transport.
pub(crate) struct ConfinedProcess {
    transport: AsyncRwTransport<RoleClient, Reads, Writes>,
    /// Gone once it has ended.
    child: Option<Box<dyn ExecChild>>,
}

impl ConfinedProcess {
    /// The transport over the pipes of `child`, which has its input and output piped.
    pub(crate) fn new(mut child: Box<dyn ExecChild>) -> std::io::Result<Self> {
        let Some(stdin) = child.stdin() else {
            let _ = child.signal_group(Signal::Kill);
            return Err(std::io::Error::other("the program has no input"));
        };
        Ok(Self {
            transport: AsyncRwTransport::new_client(child.output(), stdin),
            child: Some(child),
        })
    }

    pub(crate) fn id(&self) -> Option<u32> {
        self.child.as_ref()?.process_id()
    }
}

impl Transport<RoleClient> for ConfinedProcess {
    type Error = std::io::Error;

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleClient>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        self.transport.send(item)
    }

    fn receive(&mut self) -> impl Future<Output = Option<RxJsonRpcMessage<RoleClient>>> + Send {
        self.transport.receive()
    }

    /// Close its input, and stop it when that does not make it leave. What it started and
    /// left behind goes in any case.
    async fn close(&mut self) -> Result<(), Self::Error> {
        let closed = self.transport.close().await;
        if let Some(child) = &mut self.child {
            if tokio::time::timeout(LEAVING, child.wait()).await.is_err() {
                let _ = child.signal_group(Signal::Term);
                let _ = tokio::time::timeout(LEAVING, child.wait()).await;
            }
            let _ = child.signal_group(Signal::Kill);
            self.child = None;
        }
        closed
    }
}

impl Drop for ConfinedProcess {
    fn drop(&mut self) {
        if let Some(child) = &self.child {
            let _ = child.signal_group(Signal::Kill);
        }
    }
}
