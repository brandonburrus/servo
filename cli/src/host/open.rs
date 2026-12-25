//! Finding the host of a session, or starting one.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use servo_agent_core::connection::{Client, Connected, RemoteSession};
use servo_agent_core::host::{HostFiles, HostRecord, HostState, ProgramCopies, ProgramCopy};
use servo_agent_core::{SessionStore, StoreError};
use servo_agent_sdk::protocol::connection::{ClientKind, Hello, SurfaceEnv};
use servo_agent_sdk::{Error, Result, SessionDriver as _, SessionId, Warning};
use tokio::process::Command;
use tokio::sync::OnceCell;

use super::start::{Asked, Launched, Start, launch};
use super::{NAME, blocking};
use crate::manager::failed;
use crate::sessions;
use crate::version::VERSION as SERVO_VERSION;

/// How long a host may take to be ready, and how long a session that another process has is
/// waited for.
const PATIENCE: Duration = Duration::from_secs(10);

/// How long to wait before a session that another process has is looked at again.
const NEXT_LOOK: Duration = Duration::from_millis(50);

/// The hosts of one Servo home.
pub(super) struct Hosts {
    home: PathBuf,
    /// The program a host is started from, by way of a copy that no update changes.
    program: PathBuf,
    copy: OnceCell<ProgramCopy>,
    patience: Duration,
}

/// A session that was reached, with what there is to say of how it was opened.
#[derive(Debug)]
pub(super) struct Reached {
    pub(super) session: Arc<RemoteSession>,
    pub(super) warnings: Vec<Warning>,
    pub(super) notes: Vec<String>,
}

impl Hosts {
    pub(super) fn new(home: PathBuf, program: PathBuf) -> Self {
        Self {
            home,
            program,
            copy: OnceCell::new(),
            patience: PATIENCE,
        }
    }

    /// Open the session `start` asks for: in the host it has, or else in a new one.
    pub(super) async fn open(&self, start: &Start) -> Result<Reached> {
        let Asked::Stored { id, model } = &start.session else {
            return self.launch(start).await?.ok_or_else(|| {
                Error::Other("the new session is in use by another process".to_owned())
            });
        };
        let give_up = Instant::now() + self.patience;
        let mut looked = false;
        loop {
            let mut unreached = None;
            if let Some(host) = self.host_of(id).await? {
                match reach(&host.socket).await? {
                    Ok(session) => {
                        if let Some(model) = model {
                            session.set_model(model).await?;
                        }
                        if let Some(effort) = &start.effort {
                            session.set_reasoning(Some(effort.as_str())).await?;
                        }
                        return Ok(Reached {
                            session,
                            warnings: too_late(start),
                            notes: Vec::new(),
                        });
                    }
                    Err(error) => unreached = Some(error),
                }
            } else if !looked || self.holder(id).await?.is_none() {
                // Whether another process has the session is found out by the host. To test
                // it here first could refuse the session to one that is just starting.
                if let Some(opened) = self.launch(start).await? {
                    return Ok(opened);
                }
            }
            // Its host starts or ends right now, or it is in a process that is no host.
            if Instant::now() >= give_up {
                return Err(match unreached {
                    Some(error) => error,
                    None => self.held(id).await?,
                });
            }
            looked = true;
            tokio::time::sleep(NEXT_LOOK).await;
        }
    }

    /// Join the session `id` in the host it has.
    pub(super) async fn join(&self, id: &SessionId) -> Result<Arc<RemoteSession>> {
        match self.host_of(id).await? {
            Some(host) => reach(&host.socket).await?,
            None => Err(Error::Other(format!("session {id} is over already"))),
        }
    }

    /// Start a host and connect to it, or `None` when another process has the session.
    async fn launch(&self, start: &Start) -> Result<Option<Reached>> {
        let copy = self.copy.get_or_try_init(|| async {
            let (copies, program) = (ProgramCopies::new(&self.home), self.program.clone());
            blocking(
                "the program of the session's process could not be prepared",
                move || copies.prepare(&program, SERVO_VERSION),
            )
            .await
        });
        let mut host = Command::new(copy.await.map_err(failed)?.path());
        host.arg0(NAME);
        match launch(host, start, PATIENCE).await.map_err(failed)? {
            Launched::Locked => Ok(None),
            Launched::Ready(starting, ready) => {
                let session = reach(&ready.socket).await??;
                starting.let_go();
                Ok(Some(Reached {
                    session,
                    warnings: ready.warnings,
                    notes: ready.notes,
                }))
            }
        }
    }

    /// The host of `id`, unless it has none or that one is ending.
    pub(super) async fn host_of(&self, id: &SessionId) -> Result<Option<HostRecord>> {
        let (files, id) = (HostFiles::new(&self.home), id.clone());
        let found = blocking("the session's process could not be looked for", move || {
            files.find(&id)
        })
        .await;
        Ok(found
            .map_err(failed)?
            .filter(|host| host.state != HostState::Ending))
    }

    /// The process that has the session `id`.
    async fn holder(&self, id: &SessionId) -> Result<Option<u32>> {
        let (store, id) = (SessionStore::new(&self.home), id.clone());
        let holder = move || match store.holder(&id) {
            Err(StoreError::NotFound(_)) => Ok(None),
            holder => holder,
        };
        blocking("the session could not be looked for", holder)
            .await
            .map_err(failed)
    }

    /// Why the session `id` cannot be opened while another process has it.
    async fn held(&self, id: &SessionId) -> Result<Error> {
        let pid = self.holder(id).await?;
        let locked = StoreError::SessionLocked {
            id: id.clone(),
            pid,
        };
        Ok(Error::Locked(sessions::fail(locked).message().to_owned()))
    }
}

/// Connect to the host at `socket`. The inner error is of one that may only just have ended,
/// and the outer one is there to stay.
async fn reach(socket: &Path) -> Result<Result<Arc<RemoteSession>>> {
    let env = SurfaceEnv::of(|name| std::env::var(name).ok());
    let hello = Hello::new(ClientKind::Surface, SERVO_VERSION).with_env(Some(env));
    match Client::connect(socket, hello).await {
        Ok(connected @ Connected::Incompatible { .. }) => {
            RemoteSession::join(connected).await.map(Ok)
        }
        Ok(connected) => Ok(RemoteSession::join(connected).await),
        Err(error @ Error::Timeout(_)) => Err(error),
        Err(error) => Ok(Err(error)),
    }
}

/// What to say when `start` has something for a session that runs already.
fn too_late(start: &Start) -> Vec<Warning> {
    if start.overrides.is_empty() && start.permissions.is_none() {
        return Vec::new();
    }
    vec![Warning::new(
        "this session runs already, so -c and --permissions change nothing in it",
        "end the session, then resume it with them",
    )]
}

#[cfg(test)]
mod tests;
