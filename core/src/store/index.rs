//! What a process that lists sessions again and again remembers of them.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt as _;

use super::*;

/// What [`SessionStore::list_again`] found last, so that only what has changed since is read.
///
/// It is kept in memory and written nowhere: another process could not tell whether a file of it
/// is out of date without looking at the same files.
#[derive(Debug, Default)]
pub struct SessionIndex(pub(super) Mutex<Known>);

/// Every session of the last listing.
pub(super) type Known = BTreeMap<SessionId, Dated>;

/// A session, with when something last happened in it.
#[derive(Clone, Debug)]
pub(super) struct Dated {
    pub(super) meta: SessionMeta,
    pub(super) activity: String,
    /// The files that it was read from, as they were before that.
    pub(super) from: Option<Stamps>,
}

/// The log of a session and its `meta.json`, neither of which changes without its stamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamps {
    log: Stamp,
    /// None when there is no file yet.
    meta: Option<Stamp>,
}

impl Stamps {
    /// `None` when there is no log that could be compared later.
    pub(super) fn of(dir: &Path) -> Option<Self> {
        Some(Self {
            log: Stamp::of(&dir.join(EVENTS_FILE))?,
            meta: Stamp::of(&dir.join(META_FILE)),
        })
    }
}

/// A log only grows or is cut, and `meta.json` is replaced by another file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn of(path: &Path) -> Option<Self> {
        let file = fs::symlink_metadata(path).ok()?;
        Some(Self {
            device: file.dev(),
            inode: file.ino(),
            len: file.len(),
            modified: (file.mtime(), file.mtime_nsec()),
            changed: (file.ctime(), file.ctime_nsec()),
        })
    }
}
