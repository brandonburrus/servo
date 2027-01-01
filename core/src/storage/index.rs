//! What a pass remembers from one start to the next, and the lock it runs under.
//!
//! Measuring a session means looking at every file of it, so its sizes are kept, with
//! the state of its log when they were taken. The file is a cache: without it, every
//! session is measured again and a pass is due.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::{BLOBS_DIR, CACHE_DIR, EVENTS_FILE, META_FILE, SessionId};

use super::Survey;
use super::kinds::{Kinds, space, temporary};
use super::over::Gone;
use crate::clock::{millis_of, rfc3339_millis};
use crate::durable;
use crate::store::{SessionStore, StoreError, create_dir_private};

const INDEX_FILE: &str = "storage.json";
const PASS_FILE: &str = "storage.lock";

/// The space one session or more takes, by what it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sizes {
    /// What can be trimmed, by kind.
    pub kinds: BTreeMap<String, u64>,
    /// The log, its index, and what the log cites.
    pub conversation: u64,
    /// What commands left in the temporary folder.
    pub temporary: u64,
    /// The rest.
    pub other: u64,
}

impl Sizes {
    /// All of it.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.kinds.values().sum::<u64>() + self.conversation + self.temporary + self.other
    }

    /// What removing the kind `name` would free.
    #[must_use]
    pub fn kind(&self, name: &str) -> u64 {
        self.kinds.get(name).copied().unwrap_or_default()
    }

    /// Add what another session takes.
    pub fn add(&mut self, more: &Self) {
        for (name, bytes) in &more.kinds {
            *self.kinds.entry(name.clone()).or_default() += bytes;
        }
        self.conversation += more.conversation;
        self.temporary += more.temporary;
        self.other += more.other;
    }
}

/// How long the log was and when it was last written, which a session that was opened
/// since no longer has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Log(u64, u64);

impl Log {
    fn of(dir: &Path) -> Self {
        let Ok(meta) = fs::symlink_metadata(dir.join(EVENTS_FILE)) else {
            return Self::default();
        };
        let written = meta
            .modified()
            .ok()
            .and_then(|at| at.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |at| u64::try_from(at.as_nanos()).unwrap_or(u64::MAX));
        Self(meta.len(), written)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Measured {
    log: Log,
    /// The names of the kinds it was measured by. A build with other plugins knows others.
    names: Vec<String>,
    sizes: Sizes,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Index {
    #[serde(skip)]
    path: PathBuf,
    /// When the last pass began.
    #[serde(default)]
    passed: Option<String>,
    /// Whether that one ran out of time.
    #[serde(default)]
    unfinished: bool,
    /// The sessions that a pass which ran out of time has found cannot be deleted. The
    /// next one goes on after them, and one that is through looks at all again.
    #[serde(default)]
    passed_over: BTreeSet<SessionId>,
    /// The sessions that a pass has deleted and nobody was told of.
    #[serde(default)]
    deleted: Vec<Gone>,
    #[serde(default)]
    sessions: BTreeMap<SessionId, Measured>,
}

/// Where the cache of the store is, beside its sessions.
fn cache_dir(store: &SessionStore) -> PathBuf {
    store.root().with_file_name(CACHE_DIR)
}

impl Index {
    pub(super) fn read(store: &SessionStore) -> Self {
        let path = cache_dir(store).join(INDEX_FILE);
        let read: Option<Self> = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        Self {
            path,
            ..read.unwrap_or_default()
        }
    }

    /// Whether a pass should run at `now`, which is `every` after the last one, and at
    /// once after one that was not through.
    pub(super) fn due(&self, now: SystemTime, every: Duration) -> bool {
        let (Some(last), Some(now)) = (
            self.passed.as_deref().and_then(millis_of),
            millis_of(&rfc3339_millis(now)),
        ) else {
            return true;
        };
        // A clock that was set back must not put the next pass off for longer.
        self.unfinished || now < last || u128::from(now - last) >= every.as_millis()
    }

    pub(super) fn passed(&mut self, now: SystemTime, unfinished: bool) {
        self.passed = Some(rfc3339_millis(now));
        self.unfinished = unfinished;
        if !unfinished {
            self.passed_over.clear();
        }
    }

    pub(super) fn is_passed_over(&self, id: &SessionId) -> bool {
        self.passed_over.contains(id)
    }

    /// Do not look at the session `id` again until a pass is through.
    pub(super) fn pass_over(&mut self, id: &SessionId) {
        self.passed_over.insert(id.clone());
    }

    /// Remember on disk that `gone` is being deleted, since this process can end before
    /// it says so.
    pub(super) fn delete(&mut self, gone: Gone) {
        self.deleted.push(gone);
        self.save();
    }

    /// Every session that was deleted and that nobody was told of, which is now.
    pub(super) fn tell(&mut self) -> Vec<Gone> {
        std::mem::take(&mut self.deleted)
    }

    /// What the session `id` in `dir` takes, measured when its log has changed.
    ///
    /// The index is not told, so that many can be measured at once: [`keep`](Self::keep)
    /// takes what is new.
    pub(super) fn sizes(
        &self,
        store: &SessionStore,
        kinds: &Kinds,
        id: &SessionId,
        dir: &Path,
    ) -> io::Result<(Sizes, Option<Measured>)> {
        let log = Log::of(dir);
        if let Some(known) = self.sessions.get(id)
            && known.log == log
            && known.names.iter().map(String::as_str).eq(kinds.names())
        {
            return Ok((known.sizes.clone(), None));
        }
        let mut sizes = Sizes::default();
        for name in kinds.names() {
            let bytes = kinds.removable(dir, name)?;
            if bytes > 0 {
                sizes.kinds.insert(name.to_owned(), bytes);
            }
        }
        for name in [EVENTS_FILE, META_FILE, BLOBS_DIR] {
            sizes.conversation += space(&dir.join(name))?;
        }
        sizes.temporary = temporary(dir)?;
        // An open session changes while it is measured.
        sizes.other = space(dir)?.saturating_sub(sizes.total()) + store.chat_space(id)?;
        let measured = Measured {
            log,
            names: kinds.names().map(str::to_owned).collect(),
            sizes: sizes.clone(),
        };
        Ok((sizes, Some(measured)))
    }

    /// Remember what the session `id` took, for as long as its log does not change.
    pub(super) fn keep(&mut self, id: &SessionId, measured: Measured) {
        self.sessions.insert(id.clone(), measured);
    }

    /// Measure the session `id` again next time: something was removed from it.
    pub(super) fn forget(&mut self, id: &SessionId) {
        self.sessions.remove(id);
    }

    /// Keep what is known for the next pass, of the sessions `survey` found. Losing it
    /// costs time and nothing else.
    pub(super) fn write(&mut self, survey: &Survey) {
        let stored: HashSet<&SessionId> =
            survey.units.iter().flat_map(|unit| &unit.members).collect();
        self.sessions.retain(|id, _| stored.contains(id));
        self.save();
    }

    pub(super) fn save(&self) {
        if let Ok(bytes) = serde_json::to_vec(self) {
            let _ = durable::atomic_write_unsynced(&self.path, &bytes);
        }
    }
}

/// The one pass over a store that may run at a time.
///
/// Its lock file names the sessions being trimmed, so that a process that wants one of
/// them knows to wait.
pub(super) struct Pass {
    lock: Flock<fs::File>,
}

impl Pass {
    /// Begin one. `None` while another process is at it.
    pub(super) fn begin(store: &SessionStore) -> Result<Option<Self>, StoreError> {
        let dir = cache_dir(store);
        let path = dir.join(PASS_FILE);
        let failed = |source| StoreError::Io {
            path: path.clone(),
            source,
        };
        create_dir_private(&dir).map_err(failed)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        let file = durable::open_private(&path, &mut options).map_err(failed)?;
        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(lock) => {
                // What a killed pass left names sessions nobody is trimming.
                lock.set_len(0).map_err(failed)?;
                Ok(Some(Self { lock }))
            }
            Err((_, Errno::EWOULDBLOCK)) => Ok(None),
            Err((_, error)) => Err(failed(error.into())),
        }
    }

    /// Say that `ids` are about to be locked, until the answer is dropped.
    pub(super) fn announce(&self, ids: &[SessionId]) -> Result<Announced<'_>, StoreError> {
        let announced = Announced(self);
        let mut text = String::new();
        for id in ids {
            text.push_str(id.as_str());
            text.push('\n');
        }
        // Written at the end of an empty file, so nobody reads one list over another.
        self.lock
            .set_len(0)
            .and_then(|()| io::Seek::rewind(&mut &*self.lock))
            .and_then(|()| (&*self.lock).write_all(text.as_bytes()))
            .map_err(|source| StoreError::Io {
                path: PathBuf::from(PASS_FILE),
                source,
            })?;
        Ok(announced)
    }
}

pub(super) struct Announced<'a>(&'a Pass);

impl Drop for Announced<'_> {
    fn drop(&mut self) {
        let _ = self.0.lock.set_len(0);
    }
}

/// Whether a pass has the session `id` right now, and will give it back in a moment.
pub(crate) fn trimming(store: &SessionStore, id: &SessionId) -> bool {
    let mut options = OpenOptions::new();
    options.read(true);
    let Ok(mut file) = durable::open_private(&cache_dir(store).join(PASS_FILE), &mut options)
    else {
        return false;
    };
    let mut text = String::new();
    if file.read_to_string(&mut text).is_err() || !text.lines().any(|line| line == id.as_str()) {
        return false;
    }
    // A pass that was killed left its list behind, and no lock.
    matches!(
        Flock::lock(file, FlockArg::LockSharedNonblock),
        Err((_, Errno::EWOULDBLOCK))
    )
}
