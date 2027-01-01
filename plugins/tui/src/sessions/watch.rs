//! What the `/sessions` screen waits on, polled by the surface's loop. Nothing is awaited in
//! place: stopping a session can take as long as its process takes to end.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use servo_agent_plugin_sdk::{
    ConfigAdmin, Deleted, Deletion, Error, ExportRequest, FrontendServices, Machine, NewSession,
    Result, RunningSession, SearchItem, SearchStream, SessionHandle, SessionId, SessionLibrary,
    SessionMeta, SessionQuery, Warning, resume,
};

use super::looking::{Look, Looking};
use super::{Answer, Ask, Chosen, Drafts, Saved, Screen, Sending, Starting, Stored, compose};
use crate::input::Draft;
use crate::surface::Shared;

/// How often the sessions that run are read while the screen is up.
const REFRESH: Duration = Duration::from_secs(1);

/// How long after a letter the conversations are searched.
const SETTLES: Duration = Duration::from_millis(80);

/// What was asked of a session, once it is done or refused.
pub(crate) enum Told {
    Stopped {
        title: String,
        stopped: Result<()>,
    },
    Renamed(Result<String>),
    Seen(Result<()>),
    /// Whether its files are to be kept, and what came of it.
    Kept(bool, Result<bool>),
    /// The file that a session was written to.
    Exported(Result<PathBuf>),
    /// Whether it is to be archived, and what came of it.
    Archived(bool, Result<bool>),
    /// What would go with the session called so, to ask about.
    Deletion {
        id: SessionId,
        title: String,
        deletion: Result<Deletion>,
    },
    Deleted {
        id: SessionId,
        title: String,
        deleted: Result<Deleted>,
    },
    Sent {
        id: SessionId,
        title: String,
        /// What was written, which is there again when it was not taken.
        draft: Draft,
        sent: Result<()>,
    },
    Answered {
        title: String,
        came: Came,
    },
    Started(Box<Starting>, Result<SessionId>),
}

/// What came of an answer: it was refused, or it was taken and a rule could not be written.
pub(crate) struct Came(Result<Vec<Warning>>);

impl Came {
    pub(crate) fn problem(&self) -> Option<String> {
        match &self.0 {
            Ok(warnings) => warnings.first().map(|warning| warning.message.clone()),
            Err(error) => Some(super::why(error)),
        }
    }
}

/// Something the loop waited for on the screen's behalf.
pub(crate) enum News {
    Running(Result<Vec<RunningSession>>),
    Stored(Result<Stored>),
    Told(Told),
    Look(Look),
    /// What a search came upon, or that it is over.
    Sought(Option<Box<Result<SearchItem>>>),
}

impl News {
    /// Whether a session was deleted.
    pub(crate) fn has_deleted_one(&self) -> bool {
        matches!(self, Self::Told(Told::Deleted { deleted: Ok(_), .. }))
    }
}

/// What came of something that was waited for.
#[derive(Default)]
pub(crate) struct Heard {
    /// Whether there is something new to draw.
    pub(crate) changed: bool,
    /// What was refused, when the screen that would say it is gone.
    pub(crate) refused: Option<String>,
    /// What was done, such as where a session was written to, when it is gone.
    pub(crate) said: Option<String>,
    /// A session that was started to be opened.
    pub(crate) open: Option<Chosen>,
}

/// What the screen is waiting for.
#[derive(Default)]
pub(crate) struct Watch {
    running: Option<BoxFuture<'static, Result<Vec<RunningSession>>>>,
    stored: Option<BoxFuture<'static, Result<Stored>>>,
    /// Whether the running sessions have been asked for since the screen opened.
    listed: bool,
    /// Whether what is stored may be other than what the screen shows.
    stale: Option<bool>,
    asked: FuturesUnordered<BoxFuture<'static, Told>>,
    /// The search that goes on, and what it is for. It stays once it is over, so that it is
    /// not begun again.
    seeking: Option<Seeking>,
    /// The session in the preview.
    looking: Looking,
    /// The machine that the screen's sessions are on, for what is said once it is closed.
    machine: Option<Arc<Machine>>,
}

/// A search of the host. Dropping it ends it.
struct Seeking {
    text: String,
    only: bool,
    /// `None` once it is over.
    stream: Option<SearchStream>,
}

impl Seeking {
    fn begin(text: &str, only: bool, project: &Path, library: &Arc<dyn SessionLibrary>) -> Self {
        let query = SessionQuery::new(text).with_project(only.then(|| project.to_path_buf()));
        let library = Arc::clone(library);
        let stream = async move {
            // Most letters are followed by another one at once.
            tokio::time::sleep(SETTLES).await;
            match library.search(query).await {
                Ok(stream) => stream,
                Err(error) => futures::stream::once(async { Err(error) }).boxed(),
            }
        };
        Self {
            text: text.to_owned(),
            only,
            stream: Some(futures::stream::once(stream).flatten().boxed()),
        }
    }
}

impl Watch {
    /// Start what `screen` needs next. With no screen nothing is read, and what was asked for
    /// goes on. Says whether there is something new to draw.
    pub(crate) fn follow(
        &mut self,
        screen: Option<&mut Screen>,
        library: Option<&Arc<dyn SessionLibrary>>,
    ) -> bool {
        let (Some(screen), Some(library)) = (screen, library) else {
            self.running = None;
            self.stored = None;
            self.listed = false;
            self.stale = None;
            self.seeking = None;
            self.looking = Looking::default();
            return false;
        };
        if self.running.is_none() {
            let wait = match std::mem::replace(&mut self.listed, true) {
                true => REFRESH,
                false => Duration::ZERO,
            };
            let library = Arc::clone(library);
            self.running = Some(Box::pin(async move {
                tokio::time::sleep(wait).await;
                library.running().await
            }));
        }
        if self.stored.is_none() && self.stale.unwrap_or(true) {
            self.stale = Some(false);
            let (library, project) = (Arc::clone(library), screen.project().to_path_buf());
            self.stored = Some(Box::pin(async move { read(&*library, project).await }));
        }
        let wanted = screen.wanted();
        let had = self.seeking.as_ref().map(|now| (&*now.text, now.only));
        if wanted != had {
            self.seeking =
                wanted.map(|(text, only)| Seeking::begin(text, only, screen.project(), library));
            screen.seeks();
        }
        self.looking.follow(screen.preview.as_deref_mut(), library)
    }

    /// Set about what a key asked for, which is anything but opening a session.
    pub(crate) fn ask(&mut self, ask: Ask, shared: &Arc<Shared>) {
        let Some(library) = shared.library() else {
            return;
        };
        self.asked.push(match ask {
            Ask::Stop { id, title } => Box::pin(async move {
                let stopped = library.stop(&id).await;
                Told::Stopped { title, stopped }
            }),
            Ask::Rename { id, name } => {
                Box::pin(async move { Told::Renamed(library.rename(&id, &name).await) })
            }
            Ask::Seen(id) => Box::pin(async move { Told::Seen(library.mark_seen(&id).await) }),
            Ask::Keep { id, kept } => {
                let storage = shared.storage();
                Box::pin(async move {
                    let none = "this surface cannot say what stored sessions take";
                    Told::Kept(
                        kept,
                        match storage {
                            Some(storage) => storage.keep(&id, kept).await,
                            None => Err(Error::Invalid(none.to_owned())),
                        },
                    )
                })
            }
            Ask::Export(id) => {
                Box::pin(
                    async move { Told::Exported(library.export(&id, ExportRequest::new()).await) },
                )
            }
            Ask::Archive { id, archived } => {
                Box::pin(
                    async move { Told::Archived(archived, library.archive(&id, archived).await) },
                )
            }
            Ask::Deletion { id, title } => Box::pin(async move {
                let deletion = library.deletion(&id).await;
                Told::Deletion {
                    id,
                    title,
                    deletion,
                }
            }),
            Ask::Delete {
                id,
                title,
                deletion,
            } => Box::pin(async move {
                let deleted = library.delete(&deletion).await;
                Told::Deleted { id, title, deleted }
            }),
            Ask::Send(send) => {
                let session = self.looking.session(&send.id);
                Box::pin(sends(*send, session, library, Arc::clone(shared)))
            }
            Ask::Start(starting) => {
                let shared = Arc::clone(shared);
                Box::pin(async move {
                    let started = async {
                        shared.settle_in(&starting.dir).await?;
                        library
                            .start(
                                NewSession::default().with_cwd(&starting.dir),
                                &starting.task,
                            )
                            .await
                    };
                    let started = started.await;
                    Told::Started(starting, started)
                })
            }
            Ask::Answer { id, title, answer } => {
                let session = self.looking.session(&id);
                let config = shared.config();
                Box::pin(async move {
                    let came = match session {
                        Some(session) => answers(session, config, answer).await,
                        None => Err(Error::Invalid("it does not run any more".to_owned())),
                    };
                    let came = Came(came);
                    Told::Answered { title, came }
                })
            }
            Ask::Open(_) | Ask::Go(_) => return,
        });
    }

    /// The next thing to happen, which with nothing waited for is never.
    ///
    /// What is waited for is held here while it is polled, so a `select` that drops this call
    /// for another arm loses none of it.
    pub(crate) async fn next(&mut self) -> News {
        tokio::select! {
            running = crate::agents::due(&mut self.running) => News::Running(running),
            stored = crate::agents::due(&mut self.stored) => News::Stored(stored),
            Some(told) = self.asked.next() => News::Told(told),
            item = async {
                match self.seeking.as_mut().and_then(|now| now.stream.as_mut()) {
                    Some(stream) => stream.next().await,
                    None => std::future::pending().await,
                }
            } => News::Sought(item.map(Box::new)),
            look = self.looking.next() => News::Look(look),
        }
    }

    /// Put what happened on `screen`, if it is still there.
    pub(crate) fn heard(
        &mut self,
        screen: Option<&mut Screen>,
        drafts: &Drafts,
        news: News,
    ) -> Heard {
        let Some(screen) = screen else {
            let machine = self.machine.as_deref();
            let (said, refused) = match news {
                News::Told(Told::Renamed(Err(error))) => {
                    let why = super::why(&error);
                    (None, Some(format!("The session was not renamed: {why}")))
                }
                News::Told(Told::Sent {
                    id,
                    title,
                    draft,
                    sent: Err(error),
                }) => {
                    drafts.give_back(&id, draft);
                    let why = super::why(&error);
                    (
                        None,
                        Some(format!("{title} did not take your message: {why}")),
                    )
                }
                News::Told(Told::Started(starting, started)) => {
                    let title = starting.title();
                    match started {
                        Ok(_) => (Some(format!("Started {title}")), None),
                        Err(error) => {
                            drafts.give_back_new(starting.draft);
                            let why = super::why(&error);
                            (None, Some(format!("{title} did not start: {why}")))
                        }
                    }
                }
                News::Told(told) => match told.says(machine) {
                    Some((said, true)) => (None, Some(said)),
                    Some((said, false)) => (Some(said), None),
                    None => (None, None),
                },
                _ => (None, None),
            };
            return Heard {
                changed: said.is_some() || refused.is_some(),
                said,
                refused,
                open: None,
            };
        };
        self.machine = screen.look.machine().cloned();
        let mut open = None;
        let changed = match news {
            News::Running(running) => {
                let ended = running.as_ref().is_ok_and(|now| screen.has_ended_one(now));
                if ended {
                    self.stale = Some(true);
                }
                // One that was started somewhere is shown as it runs.
                if let (Some(preview), Ok(now)) = (&screen.preview, &running)
                    && preview.is_stored()
                    && now.iter().any(|session| session.id == preview.id)
                {
                    self.looking.again(&preview.id);
                }
                screen.runs(running)
            }
            News::Stored(stored) => {
                screen.stored(stored);
                true
            }
            News::Told(told) => {
                self.stale = Some(true);
                // Asked at once, and not when the second is over.
                self.running = None;
                self.listed = false;
                match &told {
                    Told::Sent {
                        id, sent: Ok(()), ..
                    } if !self.looking.runs() => {
                        // What comes of the message is at the end.
                        if let Some(preview) = &mut screen.preview
                            && preview.id == *id
                        {
                            preview.found = None;
                        }
                        self.looking.again(id);
                    }
                    // Its box is closed, so what it asks now is read again.
                    Told::Answered { came, .. } if came.0.is_err() => {
                        if let Some(preview) = &screen.preview {
                            self.looking.again(&preview.id);
                        }
                    }
                    _ => {}
                }
                open = screen.told(told);
                true
            }
            News::Sought(item) => {
                if item.is_none()
                    && let Some(now) = &mut self.seeking
                {
                    now.stream = None;
                }
                screen.sought(item.map(|item| *item));
                true
            }
            News::Look(look) => self.looking.heard(screen.preview.as_deref_mut(), look),
        };
        Heard {
            changed,
            refused: None,
            said: None,
            open,
        }
    }
}

/// Send a message to a session that is looked at. One that does not run is started for it, once
/// its project is settled as it is for one that is opened.
async fn sends(
    send: Sending,
    session: Option<Arc<dyn SessionHandle>>,
    library: Arc<dyn SessionLibrary>,
    shared: Arc<Shared>,
) -> Told {
    let Sending {
        id,
        title,
        dir,
        input,
        steer,
        draft,
    } = send;
    let sent = async {
        match session {
            Some(session) if steer => session.steer(input).await.map(drop),
            Some(session) => session.send(input).await.map(drop),
            None => {
                if let Some(dir) = dir {
                    shared.settle_in(&dir).await?;
                }
                library.send(&id, input).await
            }
        }
    };
    let sent = sent.await;
    Told::Sent {
        id,
        title,
        draft,
        sent,
    }
}

async fn answers(
    session: Arc<dyn SessionHandle>,
    config: Option<Arc<dyn ConfigAdmin>>,
    answer: Answer,
) -> Result<Vec<Warning>> {
    let taken = match answer {
        Answer::Permission(id, answer) => {
            return crate::frontend::settle(session, config, id, answer).await;
        }
        Answer::Approval(id, decision) => session.resolve_approval(&id, decision).await,
        Answer::Grant(id, decision) => session.resolve_grant(&id, decision).await,
        Answer::Question(id, reply) => session.resolve_question(&id, reply).await,
    };
    taken.map(|()| Vec::new())
}

/// The stored sessions, and which of them belong to the project that `dir` is in.
async fn read(library: &dyn SessionLibrary, dir: PathBuf) -> Result<Stored> {
    let list = library.stored().await?;
    let sorted = tokio::task::spawn_blocking(move || {
        let roots = list.roots;
        // Of another machine it says where each belongs, and no path of it is one here.
        let mut project = match &roots {
            Some(roots) => Belongs::There(root_of(&dir, &list.listing.entries, roots)),
            None => Belongs::Here(Project::of(&dir)),
        };
        let archived: BTreeSet<SessionId> = list.archived.into_iter().collect();
        let kept: BTreeSet<SessionId> = list.kept.into_iter().collect();
        let projects = match &roots {
            Some(roots) => projects_there(&list.listing.entries, roots),
            None => projects(&list.listing.entries),
        };
        let entries = list.listing.entries.into_iter();
        let sessions = entries.map(|meta| {
            let root = roots
                .as_ref()
                .and_then(|roots| roots.get(&meta.id))
                .cloned();
            Saved {
                here: match &mut project {
                    Belongs::Here(project) => project.has(&meta.cwd),
                    Belongs::There(project) => {
                        root.as_deref().unwrap_or(Path::new(&meta.cwd)) == project
                    }
                },
                archived: archived.contains(&meta.id),
                kept: kept.contains(&meta.id),
                root,
                meta,
            }
        });
        Stored {
            sessions: sessions.collect(),
            ended: list.ended,
            unread: list.listing.unread.len(),
            projects,
        }
    });
    sorted
        .await
        .map_err(|error| Error::Other(format!("the saved sessions could not be read: {error}")))
}

/// Which sessions are of the project that the person works in.
enum Belongs {
    Here(Project),
    /// Those whose project has this folder on another machine.
    There(PathBuf),
}

/// The project that `dir` is in on another machine, as far as a session in it tells.
fn root_of(dir: &Path, sessions: &[SessionMeta], roots: &BTreeMap<SessionId, PathBuf>) -> PathBuf {
    let mut same = sessions.iter().filter(|meta| Path::new(&meta.cwd) == dir);
    let root = same.find_map(|meta| roots.get(&meta.id));
    root.cloned().unwrap_or_else(|| dir.to_path_buf())
}

/// The projects of `sessions` on another machine, each once and in their order.
fn projects_there(sessions: &[SessionMeta], roots: &BTreeMap<SessionId, PathBuf>) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    let found = sessions.iter().filter_map(|meta| roots.get(&meta.id));
    found.filter(|root| seen.insert(*root)).cloned().collect()
}

/// The folders that `sessions` work in and that are still there, each once and in their order.
fn projects(sessions: &[SessionMeta]) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    let mut projects = Vec::new();
    for session in sessions {
        if !seen.insert(PathBuf::from(&session.cwd)) {
            continue;
        }
        let dir = compose::main_of(Path::new(&session.cwd));
        if dir.is_dir() && !projects.contains(&dir) {
            projects.push(dir);
        }
    }
    projects
}

/// The project a person works in: a repository with all of its worktrees, or one folder.
pub(super) struct Project {
    dir: PathBuf,
    checkouts: Vec<PathBuf>,
    /// What is known of a folder already, since most sessions share theirs with others.
    known: BTreeMap<String, bool>,
}

impl Project {
    pub(super) fn of(dir: &Path) -> Self {
        Self {
            dir: dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()),
            checkouts: resume::checkouts(dir),
            known: BTreeMap::new(),
        }
    }

    pub(super) fn has(&mut self, cwd: &str) -> bool {
        if let Some(known) = self.known.get(cwd) {
            return *known;
        }
        let path = Path::new(cwd);
        let has = match self.checkouts.is_empty() {
            true => path.canonicalize().is_ok_and(|path| path == self.dir) || path == self.dir,
            false => resume::checkout_of(path, &self.checkouts).is_some(),
        };
        self.known.insert(cwd.to_owned(), has);
        has
    }
}
