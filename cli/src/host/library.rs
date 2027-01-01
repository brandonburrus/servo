//! Every session of this home, for a surface that lets a person choose among them.
//!
//! What runs is read from the files of the hosts and never asked of them, so one that hangs
//! holds nothing up. Only what is done with one session connects to its host.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use async_trait::async_trait;
use futures::stream::BoxStream;
use servo_agent_core::connection::RemoteSession;
use servo_agent_core::host::{HostFiles, HostRecord, HostState};
use servo_agent_core::{SessionIndex, SessionStore, StoreError, rfc3339_millis, storage};
use servo_agent_plugin_sdk::{
    AttentionKind, Deleted, Deletion, Ended, Error, ExportRequest, HistoryPage, Input, Listing,
    NewSession, Preview, Result, RunningSession, RunningState, SearchStream, SessionDriver as _,
    SessionId, SessionLibrary, SessionMeta, SessionOps as _, SessionQuery, SessionRef as _,
    StoredList, UsageQuery, UsageStream,
};

use super::open::Hosts;
use super::run::Run;
use super::start::{Asked, Start};
use crate::app;
use crate::deleting;
use crate::manager::failed;
use crate::projects::Projects;
use crate::sessions::{self, exporting, running, searching, stopping};
use crate::usage;
use crate::verbs::{self, Load};

/// What a session came to whose process was killed while it was at work.
const CRASHED: &str = "Its process ended before the work was done";

/// About how many events are shown of a session as it is stored. There is nobody to ask for
/// others, and all of them are read either way.
const NEWEST: usize = 4_000;

/// What the work in `entries` came to that the owner has not seen.
pub(crate) fn unseen(
    home: &Path,
    store: &SessionStore,
    entries: &[SessionMeta],
) -> Vec<(SessionId, Ended)> {
    let mut ended: Vec<(SessionId, Ended)> = Vec::new();
    // What cannot be read of a crash is only not told.
    for (host, written) in HostFiles::new(home).crashed().unwrap_or_default() {
        let at = rfc3339_millis(written);
        if store.is_unseen(&host.session, &at) {
            let crash = Ended::new(at, AttentionKind::Error, CRASHED);
            ended.push((host.session, crash));
        }
    }
    for meta in entries {
        let told = ended.iter().any(|(id, _)| *id == meta.id);
        if !told && let Some(what) = store.unseen(&meta.id) {
            ended.push((meta.id.clone(), what));
        }
    }
    ended
}

/// The sessions of one home, for whatever lists them: the terminal, or what serves an app.
pub(crate) struct Library {
    hosts: Arc<Hosts>,
    projects: Projects,
    /// What the last listing read, for the next.
    index: Arc<SessionIndex>,
    /// The session that is looked at here, for as long as it is.
    looked_at: Mutex<Weak<RemoteSession>>,
}

#[async_trait]
impl SessionLibrary for Library {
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
        let index = Arc::clone(&self.index);
        self.at_home("the stored sessions", move |home, store| {
            let listed = store.list_again(&index);
            let mut listed = listed.map_err(|error| failed(sessions::fail(error)))?;
            // An agent belongs to its session, which is where it is found.
            listed.entries.retain(|meta| meta.parent_id.is_none());
            let skipped = sessions::skipped_warnings(&listed.skipped);
            let listing = Listing::default()
                .with_warnings(skipped)
                .with_entries(listed.entries)
                .with_unsaved(listed.unsaved);
            let ended = unseen(&home, &store, &listing.entries);
            let marks = storage::marks(&store, &listing.entries);
            Ok(StoredList::new(listing)
                .with_ended(ended)
                .with_archived(marks.archived.into_iter().collect())
                .with_kept(marks.kept.into_iter().collect()))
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

    async fn archive(&self, id: &SessionId, archived: bool) -> Result<bool> {
        let id = id.clone();
        self.at_home("the session", move |_, store| {
            storage::archive(&store, &id, archived).map_err(crate::storage::refused)
        })
        .await
    }

    async fn export(&self, id: &SessionId, request: ExportRequest) -> Result<PathBuf> {
        let id = id.clone();
        self.at_home("the session", move |home, store| {
            exporting::to_home(&home, &store, &id, &request).map_err(failed)
        })
        .await
    }

    async fn deletion(&self, id: &SessionId) -> Result<Deletion> {
        let (id, given) = (id.clone(), self.projects.given().clone());
        self.at_home("the session", move |_, store| {
            deleting::look(&store, &id, &given).map_err(failed)
        })
        .await
    }

    async fn delete(&self, deletion: &Deletion) -> Result<Deleted> {
        let (deletion, given) = (deletion.clone(), self.projects.given().clone());
        self.at_home("the session", move |_, store| {
            let gone = deleting::delete(&store, &deletion, &given).map_err(failed)?;
            Ok(Deleted::new(gone.left).with_kept(gone.kept))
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
        self.newest(id).await.map(Preview::Stored)
    }

    async fn search(&self, query: SessionQuery) -> Result<SearchStream> {
        let store = SessionStore::new(self.hosts.home());
        Ok(streamed(move |stop, tell| {
            searching::stream(&store, &query, stop, tell);
        }))
    }

    async fn usage(&self, query: UsageQuery) -> Result<UsageStream> {
        let store = SessionStore::new(self.hosts.home());
        let (given, policy) = (self.projects.given().clone(), self.projects.policy());
        Ok(streamed(move |stop, tell| {
            let dir = query.project.as_deref();
            // The prices are those of the project, and else of the folder that the terminal
            // is in.
            let loaded = app::load_at(dir, policy, Load::Listing, &given)
                .and_then(|(_, setup, set)| {
                    app::require_plugin(&set, verbs::BUDGETING)?;
                    Ok(setup)
                })
                .map_err(failed);
            match loaded {
                Ok(setup) => usage::stream(&store, &setup.pricing, dir, stop, tell),
                Err(error) => {
                    tell(Err(error));
                }
            }
        }))
    }

    async fn around(&self, id: &SessionId, seq: u64) -> Result<HistoryPage> {
        let id = id.clone();
        self.at_home("the session", move |_, store| {
            stored_page(&id, store.around(&id, seq, NEWEST))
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

    async fn start(&self, new: NewSession, task: &str) -> Result<SessionId> {
        let nowhere = || Error::Invalid("a session in the background needs a folder".to_owned());
        let cwd = new.cwd.ok_or_else(nowhere)?;
        let asked = Asked::New {
            cwd: Some(cwd.clone()),
            model: None,
            worktree: new.worktree,
            unsaved: false,
        };
        let start = Start {
            run: Some(Run::aside(task)),
            purpose: new.purpose,
            read_only_if_held: new.read_only,
            only_command: new.only_command,
            ..self.start_in(asked, Some(&cwd))
        };
        let begun = self.hosts.begin(&start).await.map_err(failed)?;
        let taken = || Error::Other("the new session is in use by another process".to_owned());
        begun.map(|begun| begun.session).ok_or_else(taken)
    }
}

impl Library {
    pub(crate) fn new(hosts: Arc<Hosts>, projects: Projects) -> Self {
        Self {
            hosts,
            projects,
            index: Arc::default(),
            looked_at: Mutex::default(),
        }
    }

    /// The newest messages of a session as they are stored.
    pub(crate) async fn newest(&self, id: &SessionId) -> Result<HistoryPage> {
        let id = id.clone();
        self.at_home("the session", move |_, store| {
            stored_page(&id, store.newest(&id, NEWEST))
        })
        .await
    }

    /// The session that somebody looks at here right now.
    pub(super) fn looked_at(&self) -> Option<SessionId> {
        let looked_at = self.looked_at.lock();
        let looked_at = looked_at.unwrap_or_else(PoisonError::into_inner).upgrade();
        looked_at.map(|session| session.id())
    }

    /// How `session`, which works in `dir` if that is known, is started here.
    pub(crate) fn start_in(&self, session: Asked, dir: Option<&Path>) -> Start {
        let policy = match dir {
            Some(dir) => self.projects.policy_in(dir),
            None => self.projects.policy(),
        };
        Start::plain(session, self.projects.given().clone(), policy)
    }

    /// The folder that the stored session `id` works in, when that is known.
    pub(crate) async fn cwd_of(&self, id: &SessionId) -> Result<Option<PathBuf>> {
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

/// What `work` tells of, away from the thread that drives the surface. It is asked to stop
/// once nobody waits for more.
fn streamed<T: Send + 'static>(
    work: impl FnOnce(&AtomicBool, &dyn Fn(Result<T>) -> bool) + Send + 'static,
) -> BoxStream<'static, Result<T>> {
    let (tell, told) = tokio::sync::mpsc::unbounded_channel();
    let ends = Ends::default();
    let stop = Arc::clone(&ends.0);
    tokio::task::spawn_blocking(move || work(&stop, &|item| tell.send(item).is_ok()));
    let items = futures::stream::unfold((told, ends), |(mut told, ends)| async move {
        let item = told.recv().await?;
        Some((item, (told, ends)))
    });
    Box::pin(items)
}

/// Ends the work that it belongs to once nobody waits for what that finds.
#[derive(Default)]
struct Ends(Arc<AtomicBool>);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// `page` of the stored session `id`, which has a first event as soon as it is stored.
fn stored_page(id: &SessionId, page: Result<HistoryPage, StoreError>) -> Result<HistoryPage> {
    let page = page.and_then(|page| match page.events.is_empty() {
        true => Err(StoreError::NotFound(id.clone())),
        false => Ok(page),
    });
    page.map_err(|error| failed(sessions::fail(error)))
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
