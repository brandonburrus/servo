//! Every session of this home, for a surface that lets a person choose among them.
//!
//! What runs is read from the files of the hosts and never asked of them, so one that hangs
//! holds nothing up. Only what is done with one session connects to its host.

use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};

use async_trait::async_trait;
use servo_agent_core::host::{HostFiles, HostRecord, HostState};
use servo_agent_core::{SessionStore, StoreError, rfc3339_millis};
use servo_agent_sdk::{
    AttentionKind, Ended, Error, Input, ListFilter, Preview, Result, RunningSession, RunningState,
    SessionDriver as _, SessionId, SessionLibrary, SessionOps as _, SessionRef as _, Sessions as _,
    StoredList, WorktreeChoice,
};

use super::hosted::Hosted;
use super::run::Run;
use super::start::{Asked, Start};
use crate::manager::failed;
use crate::sessions::{self, running, stopping};

/// What a session came to whose process was killed while it was at work.
const CRASHED: &str = "Its process ended before the work was done";

/// About how many events the preview of a stored session shows. It has no older ones to ask
/// for, and all of them are read either way.
const NEWEST: usize = 4_000;

#[async_trait]
impl SessionLibrary for Hosted {
    async fn running(&self) -> Result<Vec<RunningSession>> {
        self.at_home("the running sessions", |home, store| {
            let found = HostFiles::new(&home).list();
            let found = found.map_err(|error| failed(running::unread(&error)))?;
            let hosts = found.hosts.into_iter();
            Ok(hosts.filter_map(|host| shown(host, &store)).collect())
        })
        .await
    }

    async fn stored(&self) -> Result<StoredList> {
        let all = ListFilter::all().with_limit(usize::MAX);
        let mut listing = self.manager.list(all).await?;
        // An agent belongs to its session, which is where it is found.
        listing.entries.retain(|meta| meta.parent_id.is_none());
        self.at_home("the stored sessions", move |home, store| {
            let mut ended: Vec<(SessionId, Ended)> = Vec::new();
            // What cannot be read of a crash is only not told.
            for (host, written) in HostFiles::new(&home).crashed().unwrap_or_default() {
                let at = rfc3339_millis(written);
                if store.is_unseen(&host.session, &at) {
                    let crash = Ended::new(at, AttentionKind::Error, CRASHED);
                    ended.push((host.session, crash));
                }
            }
            for meta in &listing.entries {
                let told = ended.iter().any(|(id, _)| *id == meta.id);
                if !told && let Some(what) = store.unseen(&meta.id) {
                    ended.push((meta.id.clone(), what));
                }
            }
            Ok(StoredList::new(listing).with_ended(ended))
        })
        .await
    }

    async fn mark_seen(&self, id: &SessionId) -> Result<()> {
        let id = id.clone();
        self.at_home("the session", move |_, store| {
            let marked = store.mark_seen(&id);
            marked.map_err(|error| failed(sessions::fail(error)))
        })
        .await
    }

    async fn rename(&self, id: &SessionId, name: &str) -> Result<String> {
        if let Some(session) = super::for_script().map_err(failed)?.running(id).await? {
            let renamed = session.rename(name).await;
            let title = session.title();
            let _ = session.leave().await;
            return renamed.map(|()| title.unwrap_or_else(|| name.trim().to_owned()));
        }
        let (id, name) = (id.clone(), name.to_owned());
        self.at_home("the session", move |_, store| {
            let renamed = store.rename(&id, &name);
            renamed.map_err(|error| failed(sessions::fail(error)))
        })
        .await
    }

    async fn stop(&self, id: &SessionId) -> Result<()> {
        stopping::stop(id).await.map_err(failed)
    }

    async fn preview(&self, id: &SessionId) -> Result<Preview> {
        if let Some(session) = self.hosts.for_preview().running(id).await? {
            let looked_at = Arc::downgrade(&session);
            *self
                .looked_at
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = looked_at;
            return Ok(Preview::Running(session));
        }
        let id = id.clone();
        self.at_home("the session", move |_, store| {
            let page = store.newest(&id, NEWEST);
            let page = page.and_then(|page| match page.events.is_empty() {
                // A session has a first event as soon as it is stored.
                true => Err(StoreError::NotFound(id.clone())),
                false => Ok(page),
            });
            let page = page.map_err(|error| failed(sessions::fail(error)))?;
            Ok(Preview::Stored(page))
        })
        .await
    }

    async fn send(&self, id: &SessionId, input: Input) -> Result<()> {
        let hosts = self.hosts.for_preview();
        let session = match hosts.running(id).await? {
            Some(session) => session,
            None => {
                let stored = Asked::Stored {
                    id: id.clone(),
                    model: None,
                };
                let dir = self.cwd_of(id).await?;
                let start = self.start_in(stored, dir.as_deref());
                hosts.open(&start, false).await?.session
            }
        };
        let sent = session.send(input).await;
        let _ = session.leave().await;
        sent.map(drop)
    }

    async fn start(&self, cwd: &Path, task: &str) -> Result<SessionId> {
        let new = Asked::New {
            cwd: Some(cwd.to_path_buf()),
            model: None,
            worktree: WorktreeChoice::Auto,
            unsaved: false,
        };
        let start = Start {
            run: Some(Run::aside(task)),
            ..self.start_in(new, Some(cwd))
        };
        let begun = self.hosts.begin(&start).await.map_err(failed)?;
        let taken = || Error::Other("the new session is in use by another process".to_owned());
        begun.map(|begun| begun.session).ok_or_else(taken)
    }
}

impl Hosted {
    async fn cwd_of(&self, id: &SessionId) -> Result<Option<PathBuf>> {
        let id = id.clone();
        self.at_home("the session", move |_, store| Ok(store.cwd_of(&id)))
            .await
    }

    /// Read or write files of this home, away from the thread that drives the surface.
    async fn at_home<T: Send + 'static>(
        &self,
        what: &str,
        work: impl FnOnce(PathBuf, SessionStore) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let home = self.hosts.home().to_path_buf();
        let store = SessionStore::new(&home);
        let done = tokio::task::spawn_blocking(move || work(home, store)).await;
        done.map_err(|error| Error::Other(format!("{what} could not be reached: {error}")))?
    }
}

/// The session of `host` as a surface lists it, unless there is nothing in it to go to.
fn shown(host: HostRecord, store: &SessionStore) -> Option<RunningSession> {
    let state = match host.state {
        HostState::NeedsYou => RunningState::NeedsYou,
        HostState::Working => RunningState::Working,
        HostState::Idle => RunningState::Idle,
        HostState::Ending => return None,
    };
    // Nobody has written in it yet.
    if state == RunningState::Idle && host.title.is_none() {
        return None;
    }
    let ended = (state == RunningState::Idle && host.surfaces == 0)
        .then(|| store.unseen(&host.session))
        .flatten();
    Some(
        RunningSession::new(host.session, host.cwd, state, host.since)
            .with_title(host.title)
            .with_line(host.line)
            .with_agents(host.agents)
            .with_surfaces(host.surfaces)
            .with_ended(ended),
    )
}
