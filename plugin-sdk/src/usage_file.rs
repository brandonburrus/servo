//! What a session used, saved beside its log so a report need not read it whole.
//!
//! The log stays the authority. The file is a cache of the requests a session's log
//! holds, with the log's length beside them: a log that has changed, a session that is
//! open, or a file that cannot be read is read from the log instead. A missing or stale
//! file is never an error a report shows.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::kept::KeptRequest;
use crate::paths::SESSION_USAGE_FILE;

/// The version of a file this build writes, and the only one it reads.
pub const USAGE_FILE_VERSION: u32 = 1;

/// The largest file this reader will load into memory.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// What a session used, written when its log was let go or first read whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SessionUsage {
    pub v: u32,
    /// The length in bytes of the log this was made from.
    pub log_bytes: u64,
    /// When the log was last changed, in nanoseconds since the Unix epoch, when the
    /// filesystem reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_modified: Option<u64>,
    /// One entry for each request the log holds, in the order it sent them.
    pub requests: Vec<KeptRequest>,
}

impl SessionUsage {
    /// What `requests` used, for a log of `log_bytes`.
    #[must_use]
    pub fn new(log_bytes: u64, log_modified: Option<u64>, requests: Vec<KeptRequest>) -> Self {
        Self {
            v: USAGE_FILE_VERSION,
            log_bytes,
            log_modified,
            requests,
        }
    }

    /// Whether this describes the log at `log` as it stands now.
    ///
    /// The length is enough to tell every ordinary change: a resumed or continuing
    /// session only appends, and deleting a torn tail only shortens it.
    #[must_use]
    pub fn describes(&self, log: &Path) -> bool {
        fs::symlink_metadata(log).is_ok_and(|meta| {
            meta.is_file()
                && meta.len() == self.log_bytes
                && self
                    .log_modified
                    .is_none_or(|modified| modified_ns(&meta) == Some(modified))
        })
    }
}

/// When `meta` was last changed, in nanoseconds since the Unix epoch.
#[must_use]
pub fn modified_ns(meta: &fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos()
        .try_into()
        .ok()
}

/// Where the saved usage of the session in `dir` is.
#[must_use]
pub fn path(dir: &Path) -> PathBuf {
    dir.join(SESSION_USAGE_FILE)
}

/// What is saved beside the log of the session in `dir`, when it is a file this build
/// can read. Anything else is `None`, so the caller reads the log instead.
#[must_use]
pub fn read(dir: &Path) -> Option<SessionUsage> {
    let file = crate::protocol::open_regular(&path(dir)).ok()?;
    let len = file.metadata().ok()?.len();
    if len > MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(usize::try_from(len).ok()?);
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let saved: SessionUsage = serde_json::from_slice(&bytes).ok()?;
    (saved.v == USAGE_FILE_VERSION).then_some(saved)
}

/// Read the saved usage of the session in `dir` when it still describes `log`.
#[must_use]
pub fn read_for(dir: &Path, log: &Path) -> Option<SessionUsage> {
    read(dir).filter(|saved| saved.describes(log))
}

#[cfg(test)]
mod tests;
