//! The session store: one directory per session, on disk, shared by every
//! surface.
//!
//! The layout is in `spec/tech/sessions.md`:
//!
//! ```text
//! <home>/sessions/<ulid>/
//!   meta.json              # the index: what `session ls` reads
//!   events.jsonl           # append-only event log, the source of truth
//!   lock                   # flock held by the one process that may write
//!   turn.lock              # flock held while a turn runs, or its files are changed from outside
//!   dropped                # bytes a torn tail cost, and where it began, until a resume records them
//!   reaped                 # what a resume found running in run/, until it records it
//!   unsaved                # only in a run that is not saved: the id of its top session
//!   ended.json             # how the last work ended while no surface showed the session
//!   seen                   # when the owner last saw the session
//!   storage.json           # what was trimmed from it, and whether the person keeps it
//!   blobs/<sha256>         # content-addressed payloads
//!   outputs/bash-<n>.txt   # full bash output the log truncated
//! <home>/deleted/<ulid>/   # a session on its way out, which nothing lists
//! ```
//!
//! Two rules shape everything here. The log is authoritative, so `meta.json` is
//! a cache: `open` rebuilds it from the log, and a listing that finds it missing
//! reconstructs the entry in memory without writing. And a session has one
//! writer, so the lock is taken before anything is read or repaired: a second
//! process opening the session learns who has it instead of interleaving with it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use servo_agent_plugin_sdk::Reaped;
use servo_agent_plugin_sdk::helpers::files::{Replace, Sync};
use servo_agent_plugin_sdk::{
    BlobRef, ChildKind, CommittedPayload, EVENT_SCHEMA_VERSION, Event, EventPayload, Forked,
    ForkedFrom, LogReadError, Logged, MIN_EVENT_SCHEMA_VERSION, SessionId, SessionMeta,
    SessionStatus, TurnReason,
};

use crate::clock::utc_now;
use crate::durable::{self, open_private, open_regular};
use crate::events::EventSink;
use crate::fold::safe_string;
use crate::fork::{Cut, ForkRefusal, cited_prompt, cut, settled};
use crate::hash::sha256_hex;
use crate::recover::StoredLog;
use crate::title::{NameRefusal, chosen_title, retitle};

pub(crate) use servo_agent_plugin_sdk::REAPED_FILE;
pub use servo_agent_plugin_sdk::RUN_DIR;
pub use servo_agent_plugin_sdk::{
    BIN_DIR, BLOBS_DIR, DROPPED_FILE, EVENTS_FILE, LOCK_FILE, META_FILE, OUTPUTS_DIR,
};
pub(crate) use servo_agent_plugin_sdk::{
    DELETED_DIR, ENDED_FILE, SEEN_FILE, TURN_LOCK_FILE, UNSAVED_FILE,
};
pub(crate) use servo_agent_plugin_sdk::{SESSION_SCRATCH_DIR, SESSION_TMP_DIR};

mod beside;
mod blobs;
mod catalog;
mod chats;
mod codec;
mod deleting;
mod ending;
mod files;
mod forking;
mod index;
mod keeping;
mod locking;
mod open;
mod projection;
mod sidecars;
mod standing;
mod unsaved;

pub(crate) use beside::BesideLog;
pub(crate) use blobs::read_blob_in;
use blobs::{blob_matches, blob_name, blob_path_in};
use catalog::listed_meta;
pub use chats::{NewChat, chats_folder, copy_files, is_chat, is_in_chats};
#[cfg(test)]
use codec::RawRecords;
#[cfg(feature = "fuzz")]
pub(crate) use codec::fuzz_torn_tail;
#[cfg(test)]
use codec::parse_log;
use codec::{
    LogRecord, each_event, each_line, gate_log_header, gate_schema_line, read_log,
    read_log_for_fork, spill_file, spill_name, truncate, write_log,
};
pub(crate) use codec::{Outline, each_outline, last_activity, parse_event, raw_records};
use deleting::remove_session;
pub(crate) use deleting::remove_tree;
use files::{
    copy_private, has_committed_event, is_initialized, same_workspace, sync_dir, validate_id,
    verify_private_dir,
};
pub(crate) use files::{
    create_dir_private, create_new_dir_private, ensure_private_dir, ensure_session_scratch,
    ensure_session_tmp, read_private,
};
pub(crate) use forking::folder_of;
#[cfg(test)]
use forking::publish_fork;
pub use forking::{ForkPlace, ForkPoint};
pub use index::SessionIndex;
use index::{Dated, Known, Stamps};
pub(crate) use keeping::{discard_usage, keep, requests_of, save_usage, today};
pub(crate) use locking::is_at;
use locking::{Discard, SessionLock, claim, held_by};
pub use locking::{LockedDir, OpenSession, TurnLock};
use open::{Entry, LogFile};
use projection::{Rebuilt, activity_ts, apply, read_meta, rebuild_meta, scan, write_meta};
use sidecars::{
    DroppedRecord, clear_dropped, clear_reaped, read_dropped, read_pid, read_reaped, write_dropped,
    write_reaped,
};
pub use standing::ModelInUse;
use unsaved::{is_unsaved, mark_unsaved, unsaved_top};

/// How much of a log's end a selection reads to date a session.
///
/// The answer is the last event's timestamp, so the search runs backwards from
/// the end over this window: a log grows without bound, and a selection must
/// not read it whole. The window grows until it holds the last event.
const TAIL_BYTES: u64 = 4 * 1024;

/// The largest session-owned file a plain read will load into memory.
///
/// Every file in a session directory other than the append-only log has a
/// bounded purpose, and the log is read line by line, none of which is longer.
/// Refusing larger files keeps a damaged or planted file from exhausting the
/// process; the size is far above what an attachment or a session's records
/// are allowed to reach.
const MAX_PRIVATE_FILE_BYTES: u64 = 256 * 1024 * 1024;

/// What went wrong reaching a session's directory.
#[derive(Debug)]
pub enum StoreError {
    /// There is no directory for this id.
    NotFound(SessionId),
    /// The id is not a plain directory name, so it cannot name a session.
    InvalidId(SessionId),
    /// The reference is not a content address, so it names no blob.
    InvalidBlob(BlobRef),
    /// Another process holds the lock.
    SessionLocked {
        id: SessionId,
        /// Who held it, when the holder had written its pid.
        pid: Option<u32>,
    },
    /// The directory exists but its log has no `session.created`: it was made
    /// and never started, so there is nothing to resume.
    NotInitialized(SessionId),
    /// Nothing in this directory to resume.
    NothingToResume {
        cwd: String,
        /// Sessions are stored here, and every one is a child a plugin started:
        /// a resume of the latest never takes one, so the directory is not empty
        /// but is still nothing to resume without an id.
        only_children: bool,
    },
    /// A prefix names more than one session, so it names none of them.
    Ambiguous {
        prefix: String,
        /// Every id it starts.
        matches: Vec<SessionId>,
    },
    /// The session belongs to a run that is not saved, so nobody can ask for it by id.
    Unsaved(SessionId),
    /// A file exists but does not say what it should.
    Corrupt { path: PathBuf, reason: String },
    /// The event log was written by a newer Servo whose schema this build does
    /// not read. Opening it would drop records it does not know, so the reader
    /// refuses instead of reporting the first unknown shape as corruption.
    NewerLog {
        /// The schema version the log names in `session.created`.
        schema_version: u32,
        /// The `servo_version` that header names, when it has one.
        written_by: Option<String>,
    },
    /// The session cannot be forked where it was asked to be.
    Fork {
        /// The session that was asked to be forked.
        source: SessionId,
        /// Why not.
        refusal: ForkRefusal,
    },
    /// The name asked for cannot be a title.
    Name(NameRefusal),
    /// A read, write, or lock failed.
    Io { path: PathBuf, source: io::Error },
}

impl StoreError {
    /// Why the log at `path` was not read. `stopped` says what is wrong with it when it was
    /// the visitor that ended the reading.
    pub(crate) fn of_log<E>(
        path: &Path,
        error: LogReadError<E>,
        stopped: impl FnOnce(E) -> String,
    ) -> Self {
        let reason = match error {
            LogReadError::Io(source) => return Self::io(path, source),
            LogReadError::NewerLog {
                schema_version,
                written_by,
            } => {
                return Self::NewerLog {
                    schema_version,
                    written_by,
                };
            }
            LogReadError::Visitor(error) => stopped(error),
            LogReadError::Link(_) => "it is a link".to_owned(),
            LogReadError::UnsupportedSchema { schema_version } => {
                format!("unsupported event schema version {schema_version}")
            }
            LogReadError::Corrupt { line, reason } => format!("line {line}: {reason}"),
            _ => "it cannot be read".to_owned(),
        };
        Self::Corrupt {
            path: path.to_path_buf(),
            reason,
        }
    }

    pub(crate) fn io(path: &Path, source: io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(id) => write!(f, "no session {id}"),
            Self::InvalidId(id) => {
                write!(f, "{id:?} is not a session id")
            }
            Self::InvalidBlob(blob) => {
                write!(f, "{blob:?} is not a content address")
            }
            Self::SessionLocked { id, pid: Some(pid) } => {
                write!(
                    f,
                    "session {id} is open in another servo process (pid {pid})"
                )
            }
            Self::SessionLocked { id, pid: None } => {
                write!(f, "session {id} is open in another servo process")
            }
            Self::NotInitialized(id) => {
                write!(
                    f,
                    "session {id} was never started: its log has no session.created"
                )
            }
            Self::NothingToResume {
                cwd,
                only_children: false,
            } => write!(f, "no stored session in {cwd}"),
            Self::NothingToResume {
                cwd,
                only_children: true,
            } => write!(
                f,
                "no session a person started in {cwd}: only child sessions are stored there"
            ),
            Self::Ambiguous { prefix, matches } => write!(
                f,
                "{prefix} names more than one session: {}",
                matches
                    .iter()
                    .map(SessionId::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Unsaved(id) => write!(f, "session {id} is from a run that is not saved"),
            Self::Corrupt { path, reason } => write!(f, "{}: {reason}", path.display()),
            Self::NewerLog {
                schema_version,
                written_by,
            } => {
                let writer = match written_by.as_deref().filter(|name| !name.is_empty()) {
                    Some(name) => format!("a newer Servo ({name})"),
                    None => "a newer Servo".to_owned(),
                };
                write!(
                    f,
                    "log was written by {writer} with event schema version {schema_version}; \
                     this build reads up to schema version {EVENT_SCHEMA_VERSION}"
                )
            }
            Self::Fork { source, refusal } => write!(f, "cannot fork {source}: {refusal}"),
            Self::Name(refusal) => write!(f, "{refusal}"),
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// What a caller has to say to start a session.
#[derive(Clone, Debug)]
pub struct NewSession {
    /// The directory the session was started in, absolute.
    pub cwd: String,
    pub model: String,
    pub provider: String,
    pub api: String,
    pub servo_version: String,
}

/// The sessions under one home directory.
#[derive(Clone, Debug)]
pub struct SessionStore {
    root: PathBuf,
}

/// A session directory a listing had to leave out, and what stopped it.
#[derive(Debug)]
pub struct Skipped {
    /// The directory name, which is all a listing can learn about it.
    pub id: SessionId,
    /// Why it could not be read.
    pub error: StoreError,
}

impl std::fmt::Display for Skipped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.id, self.error)
    }
}

/// What a listing found: the sessions it could read, and the ones it could not.
#[derive(Debug, Default)]
pub struct Listed {
    /// Sessions that answered, newest activity first.
    pub entries: Vec<SessionMeta>,
    /// Directories left out of it, one diagnostic each. One session that cannot
    /// be read is not a reason to withhold the others.
    pub skipped: Vec<Skipped>,
    /// Sessions of runs that are not saved, newest activity first. They are in no
    /// list a person sees; a caller that needs every session at work reads both.
    pub unsaved: Vec<SessionMeta>,
}

/// The sessions one run that is not saved made, as their markers tell it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsavedRun {
    /// The session the run started with, which may already be gone.
    pub top: SessionId,
    /// Every other session of the run still in the store.
    pub members: Vec<SessionId>,
}

#[cfg(test)]
mod tests;
