//! Deleting a session with its agents, for good.
//!
//! What goes is several folders, refs of a repository, a worktree and lines of the prompt
//! history, and a crash can come between any two of them. So it is written down first,
//! beside the sessions. From then on no list shows any of the sessions and nothing opens
//! them, and whoever starts next finishes what was not done.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use serde::{Deserialize, Serialize};
use servo_agent_sdk::{AgentWorktree, ContentPart, EventPayload, SessionId};

use super::record::Record;
use super::{TrimRefusal, space, whole};
use crate::durable::{self, sync_dir};
use crate::search::{joined, typed_in};
use crate::store::{
    SessionStore, StoreError, ensure_private_dir, last_activity, read_private, remove_tree,
};

/// The folder in Servo's home that says what is being deleted.
const FOLDER: &str = "deleting";
/// The file in it that one process has at a time.
const LOCK: &str = "lock";
/// How long to wait for another process that deletes sessions.
const PATIENCE: Duration = Duration::from_secs(30);

/// What a session and its agents hold, and what they left elsewhere.
#[derive(Clone, Debug, Default)]
pub struct Contents {
    /// The session, then its agents.
    pub sessions: Vec<SessionId>,
    /// What a listing calls it.
    pub title: Option<String>,
    /// How many messages the person and the model wrote in it, without its agents.
    pub messages: usize,
    /// What it takes on disk with its agents.
    pub bytes: u64,
    /// When it or an agent of it was last used, as RFC 3339 UTC.
    pub last_used: String,
    /// Whether the person keeps it.
    pub kept: bool,
    /// What the person typed in it, as the prompt history has it.
    pub prompts: Vec<String>,
    /// The folders that any of them worked in, with the ones they have moved from.
    pub folders: Vec<PathBuf>,
    /// What its agents were given to work in.
    pub worktrees: Vec<AgentWorktree>,
    /// Whether a log could not be read, so that not all of this is known.
    pub unreadable: bool,
}

/// What the session `id` holds.
///
/// # Errors
///
/// There is no such session, it is an agent's, or the store does not read.
pub fn contents(store: &SessionStore, id: &SessionId) -> Result<Contents, TrimRefusal> {
    let title = store.listed(id).ok().flatten().and_then(|meta| meta.title);
    Ok(contents_of(store, whole(store, id)?, title)?)
}

/// What `sessions` hold, a session and then its agents, which a listing calls `title`.
pub(super) fn contents_of(
    store: &SessionStore,
    sessions: Vec<SessionId>,
    title: Option<String>,
) -> Result<Contents, StoreError> {
    let top = sessions.first().cloned();
    let mut all = Contents {
        sessions,
        title,
        ..Contents::default()
    };
    for member in all.sessions.clone() {
        let dir = store.dir(&member)?;
        all.bytes += space(&dir).unwrap_or(0) + store.chat_space(&member).unwrap_or(0);
        all.last_used = last_activity(&dir)
            .unwrap_or_default()
            .max(std::mem::take(&mut all.last_used));
        // One that does not say is taken for one that is.
        all.kept |= Record::read(&dir).map_or(true, |record| record.kept);
        match store.committed(&member) {
            Ok(events) => {
                for event in events {
                    all.add(event.payload, Some(&member) == top.as_ref());
                }
            }
            Err(_) => all.unreadable = true,
        }
    }
    Ok(all)
}

impl Contents {
    /// Take in one event of the session, or of an agent of it when it is not `own`.
    fn add(&mut self, event: EventPayload, own: bool) {
        match event {
            EventPayload::SessionCreated { cwd, .. } => self.works_in(cwd),
            EventPayload::SessionMoved { to, .. } => self.works_in(to),
            EventPayload::AgentQueued { spec, .. } => {
                // One that is told more is queued again.
                let same = |other: &AgentWorktree, held: &AgentWorktree| {
                    (&other.source, &other.branch) == (&held.source, &held.branch)
                };
                if let Some(held) = spec.worktree
                    && !self.worktrees.iter().any(|other| same(other, &held))
                {
                    self.worktrees.push(held);
                }
            }
            EventPayload::UserMessage {
                content,
                typed,
                drafted,
                ..
            } if own => {
                let typed = typed.filter(|_| !drafted);
                self.messages += 1;
                let whole = joined(content.iter().filter_map(|part| match part {
                    ContentPart::Text { text } => Some(text.as_str()),
                    _ => None,
                }));
                self.typed(typed.unwrap_or_else(|| typed_in(&whole)));
            }
            EventPayload::ShellStarted { command, .. } if own => self.typed(format!("!{command}")),
            EventPayload::ModelResponse { .. } if own => self.messages += 1,
            _ => {}
        }
    }

    fn works_in(&mut self, folder: String) {
        let folder = PathBuf::from(folder);
        if !self.folders.contains(&folder) {
            self.folders.push(folder);
        }
    }

    fn typed(&mut self, prompt: String) {
        let prompt = prompt.trim_end();
        if !prompt.is_empty() && !self.prompts.iter().any(|known| known == prompt) {
            self.prompts.push(prompt.to_owned());
        }
    }
}

/// A ref of Servo's own that goes with a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoingRef {
    /// A checkout of the repository it is in.
    pub repository: PathBuf,
    /// Its full name.
    pub name: String,
    /// The commit it was at. One that is at another by then stays.
    pub commit: String,
}

/// A worktree that goes with a session, unless something is in it by then.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoingWorktree {
    /// Where it is.
    pub path: PathBuf,
    /// The main checkout of its repository.
    pub repository: PathBuf,
}

/// A branch of an agent that goes with it, unless it has work of its own by then.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoingBranch {
    /// A checkout of the repository it is in.
    pub repository: PathBuf,
    /// Its name.
    pub name: String,
}

/// All that goes with a session that is being deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Going {
    /// The session, then its agents.
    pub sessions: Vec<SessionId>,
    /// Refs of Servo's own.
    pub refs: Vec<GoingRef>,
    /// Worktrees that Servo made.
    pub worktrees: Vec<GoingWorktree>,
    /// Branches that Servo made for agents.
    pub branches: Vec<GoingBranch>,
    /// The lines of the prompt history.
    pub prompts: Vec<String>,
}

impl Going {
    /// The file that says so.
    fn file(&self, folder: &Path) -> io::Result<PathBuf> {
        let top = self.sessions.first().ok_or(io::ErrorKind::InvalidInput)?;
        Ok(folder.join(format!("{top}.json")))
    }
}

/// The right to delete sessions, which one process has at a time.
#[derive(Debug)]
pub struct Deleting<'a> {
    store: &'a SessionStore,
    folder: PathBuf,
    _lock: Flock<fs::File>,
}

impl<'a> Deleting<'a> {
    /// Take it, and wait for another process that is at it.
    ///
    /// # Errors
    ///
    /// The other process takes too long, or the home of Servo cannot be written to.
    pub fn begin(store: &'a SessionStore) -> Result<Self, StoreError> {
        Self::begin_within(store, PATIENCE)
    }

    /// [`Deleting::begin`], waiting no longer than `patience`.
    pub(super) fn begin_within(
        store: &'a SessionStore,
        patience: Duration,
    ) -> Result<Self, StoreError> {
        let folder = folder_of(store);
        let failed = |source| StoreError::Io {
            path: folder.join(LOCK),
            source,
        };
        let file = Self::open(&folder).map_err(failed)?;
        let lock = durable::lock_exclusive(file, patience).map_err(failed)?;
        Ok(Self {
            store,
            folder,
            _lock: lock,
        })
    }

    /// Take it to finish what a crash or an error cut short. `None` when nothing was, or
    /// another process is at it.
    ///
    /// # Errors
    ///
    /// The folder that says what is being deleted cannot be read.
    pub fn resume(store: &'a SessionStore) -> Result<Option<Self>, StoreError> {
        let folder = folder_of(store);
        let failed = |source| StoreError::Io {
            path: folder.clone(),
            source,
        };
        if files(&folder).map_err(failed)?.is_empty() {
            return Ok(None);
        }
        let file = Self::open(&folder).map_err(failed)?;
        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(lock) => Ok(Some(Self {
                store,
                folder,
                _lock: lock,
            })),
            Err((_, Errno::EWOULDBLOCK)) => Ok(None),
            Err((_, error)) => Err(failed(error.into())),
        }
    }

    fn open(folder: &Path) -> io::Result<fs::File> {
        ensure_private_dir(folder)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(false);
        durable::open_private(&folder.join(LOCK), &mut options)
    }

    /// Write down that all of `going` goes, or what of it is left. No list shows its
    /// sessions from here on.
    ///
    /// # Errors
    ///
    /// It could not be written, and nothing has changed.
    pub fn write_down(&self, going: &Going) -> Result<(), StoreError> {
        let written = going.file(&self.folder).and_then(|path| {
            let text = serde_json::to_vec(going)?;
            durable::atomic_write(&path, &text)
        });
        written.map_err(|error| self.failed(error))
    }

    /// Everything that was written down and is not done.
    ///
    /// # Errors
    ///
    /// The folder cannot be read. A file in it that cannot be is passed over.
    pub fn unfinished(&self) -> Result<Vec<Going>, StoreError> {
        let files = files(&self.folder).map_err(|error| self.failed(error))?;
        Ok(files
            .iter()
            .filter_map(|(id, path)| {
                let read = read_private(path).ok();
                let going = read.and_then(|bytes| serde_json::from_slice::<Going>(&bytes).ok());
                going.filter(|going| going.sessions.first() == Some(id))
            })
            .collect())
    }

    /// Take the session `id` out of the store and remove its files. One that is gone is no
    /// error.
    ///
    /// # Errors
    ///
    /// Another process has it open, or something of it cannot be removed. What was taken
    /// out is removed by [`SessionStore::empty_deleted`] then. The answer is what
    /// [`SessionStore::remove`] says.
    pub fn take_out(&self, id: &SessionId) -> Result<Option<StoreError>, StoreError> {
        match self.store.lock_now(id) {
            Ok(locked) => self.store.remove(locked),
            Err(StoreError::NotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Say that `going` is done.
    ///
    /// # Errors
    ///
    /// The file that says otherwise cannot be removed.
    pub fn done(&self, going: &Going) -> Result<(), StoreError> {
        let removed = going.file(&self.folder).and_then(|path| remove_tree(&path));
        removed
            .and_then(|()| sync_dir(&self.folder))
            .map_err(|error| self.failed(error))
    }

    fn failed(&self, source: io::Error) -> StoreError {
        StoreError::Io {
            path: self.folder.clone(),
            source,
        }
    }
}

fn folder_of(store: &SessionStore) -> PathBuf {
    store.root().with_file_name(FOLDER)
}

/// The files that say what is being deleted, each with the session it is named after.
fn files(folder: &Path) -> io::Result<Vec<(SessionId, PathBuf)>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension() == Some("json".as_ref())
            && let Some(id) = path.file_stem().and_then(|name| name.to_str())
        {
            files.push((SessionId::from(id.to_owned()), path));
        }
    }
    files.sort();
    Ok(files)
}

/// The sessions that are being deleted, which are not there any more for anybody else.
pub(crate) fn going(store: &SessionStore) -> BTreeSet<SessionId> {
    let mut going = BTreeSet::new();
    for (id, path) in files(&folder_of(store)).unwrap_or_default() {
        let read = read_private(&path).ok();
        let read = read.and_then(|bytes| serde_json::from_slice::<Going>(&bytes).ok());
        going.extend(read.unwrap_or_default().sessions);
        going.insert(id);
    }
    going
}
