//! What the `/sessions` screen waits on, polled by the surface's loop. Nothing is awaited in
//! place: stopping a session can take as long as its process takes to end.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use servo_agent_sdk::{Error, Result, RunningSession, SessionLibrary, resume};

use super::{Ask, Saved, Screen, Stored};

/// How often the sessions that run are read while the screen is up.
const REFRESH: Duration = Duration::from_secs(1);

/// What was asked of a session, once it is done or refused.
pub(crate) enum Told {
    Stopped { title: String, stopped: Result<()> },
    Renamed(Result<String>),
    Seen(Result<()>),
}

/// Something the loop waited for on the screen's behalf.
pub(crate) enum News {
    Running(Result<Vec<RunningSession>>),
    Stored(Result<Stored>),
    Told(Told),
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
}

impl Watch {
    /// Start what `screen` needs next. With no screen nothing is read, and what was asked for
    /// goes on.
    pub(crate) fn follow(
        &mut self,
        screen: Option<&Screen>,
        library: Option<&Arc<dyn SessionLibrary>>,
    ) {
        let (Some(screen), Some(library)) = (screen, library) else {
            self.running = None;
            self.stored = None;
            self.listed = false;
            self.stale = None;
            return;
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
    }

    /// Set about what a key asked for, which is anything but opening a session.
    pub(crate) fn ask(&mut self, ask: Ask, library: Option<&Arc<dyn SessionLibrary>>) {
        let Some(library) = library.cloned() else {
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
            Ask::Open(_) => return,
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
        }
    }

    /// Put what happened on `screen`, or say what was refused in a line of its own when the
    /// screen is gone. The first answer is whether there is something new to draw.
    pub(crate) fn heard(
        &mut self,
        screen: Option<&mut Screen>,
        news: News,
    ) -> (bool, Option<String>) {
        let Some(screen) = screen else {
            let refused = match news {
                News::Told(Told::Stopped {
                    title,
                    stopped: Err(error),
                }) => Some(format!(
                    "{title} could not be stopped: {}",
                    super::why(&error)
                )),
                News::Told(Told::Renamed(Err(error))) => Some(format!(
                    "The session was not renamed: {}",
                    super::why(&error)
                )),
                _ => None,
            };
            return (refused.is_some(), refused);
        };
        let changed = match news {
            News::Running(running) => {
                let ended = running.as_ref().is_ok_and(|now| screen.has_ended_one(now));
                if ended {
                    self.stale = Some(true);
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
                screen.told(told);
                true
            }
        };
        (changed, None)
    }
}

/// The stored sessions, and which of them belong to the project that `dir` is in.
async fn read(library: &dyn SessionLibrary, dir: PathBuf) -> Result<Stored> {
    let list = library.stored().await?;
    let sorted = tokio::task::spawn_blocking(move || {
        let mut project = Project::of(&dir);
        let entries = list.listing.entries.into_iter();
        let sessions = entries.map(|meta| Saved {
            here: project.has(&meta.cwd),
            meta,
        });
        Stored {
            sessions: sessions.collect(),
            ended: list.ended,
            unread: list.listing.warnings.len(),
        }
    });
    sorted
        .await
        .map_err(|error| Error::Other(format!("the saved sessions could not be read: {error}")))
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
