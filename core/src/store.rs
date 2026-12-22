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
//!   dropped                # bytes a torn tail cost, and where it began, until a resume records them
//!   reaped                 # what a resume found running in run/, until it records it
//!   blobs/<sha256>         # content-addressed payloads
//!   outputs/bash-<n>.txt   # full bash output the log truncated
//! ```
//!
//! Two rules shape everything here. The log is authoritative, so `meta.json` is
//! a cache: `open` rebuilds it from the log, and a listing that finds it missing
//! reconstructs the entry in memory without writing. And a session has one
//! writer, so the lock is taken before anything is read or repaired: a second
//! process opening the session learns who has it instead of interleaving with it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, Read as _, Seek as _, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use servo_agent_sdk::Reaped;
use servo_agent_sdk::{
    BlobRef, ChildKind, CommittedPayload, ContentPart, EVENT_SCHEMA_VERSION, Event, EventPayload,
    Forked, ForkedFrom, Logged, MIN_EVENT_SCHEMA_VERSION, SessionId, SessionMeta, SessionStatus,
    TurnReason,
};

use crate::clock::utc_now;
use crate::durable::{self, SyncMode};
use crate::events::EventSink;
use crate::fold::safe_string;
use crate::fork::{ForkRefusal, cited_blobs, cited_prompt, cut};
use crate::hash::sha256_hex;
use crate::recover::StoredLog;
use crate::title::{NameRefusal, chosen_title, shorten};

pub(crate) use servo_agent_sdk::REAPED_FILE;
pub use servo_agent_sdk::RUN_DIR;
pub(crate) use servo_agent_sdk::SESSION_TMP_DIR;
pub use servo_agent_sdk::{
    BIN_DIR, BLOBS_DIR, DROPPED_FILE, EVENTS_FILE, LOCK_FILE, META_FILE, OUTPUTS_DIR,
};

/// How much of a log's end a selection reads to date a session.
///
/// The answer is the last event's timestamp, so the search runs backwards from
/// the end over this window: a log grows without bound, and a selection must
/// not read it whole. An event larger than the window dates its session by the
/// cache instead, which is what a selection does for a log it cannot read.
const TAIL_BYTES: u64 = 64 * 1024;

/// The largest session-owned file a plain read will load into memory.
///
/// Every file in a session directory other than the append-only log has a
/// bounded purpose, and the log itself is read whole when a session opens.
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
    fn io(path: &Path, source: io::Error) -> Self {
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
    sync: SyncMode,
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
}

impl SessionStore {
    /// A store at `<home>/sessions`, the layout `SERVO_HOME` names.
    #[must_use]
    pub fn new(home: impl AsRef<Path>) -> Self {
        Self::at(home.as_ref().join("sessions"))
    }

    /// A store whose root is the sessions directory itself.
    #[must_use]
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            sync: SyncMode::default(),
        }
    }

    /// Use full drive-cache sync for this store's writes.
    #[must_use]
    pub fn with_sync_mode(mut self, mode: SyncMode) -> Self {
        self.sync = mode;
        self
    }

    /// The sync strength this store applies.
    #[must_use]
    pub fn sync_mode(&self) -> SyncMode {
        self.sync
    }

    /// The directory holding every session.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The one session a prefix names.
    ///
    /// A person reads a short id off a listing and types it back, so a prefix is
    /// answered as the id it starts. One that starts more than one is refused
    /// rather than resolved to the first: continuing the wrong conversation is
    /// worse than being asked for more of the id.
    ///
    /// Read from the directory names only. No lock is taken and nothing is read,
    /// so this is the step that comes before a session is locked.
    pub fn resolve(&self, prefix: &str) -> Result<SessionId, StoreError> {
        let wanted = SessionId::from(prefix.to_owned());
        validate_id(&wanted)?;
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::NotFound(wanted));
            }
            Err(error) => return Err(StoreError::io(&self.root, error)),
        };
        let mut matches = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| StoreError::io(&self.root, error))?;
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let name = entry.file_name();
            if let Some(name) = name.to_str()
                && name.starts_with(prefix)
            {
                matches.push(SessionId::from(name.to_owned()));
            }
        }
        match matches.len() {
            0 => Err(StoreError::NotFound(wanted)),
            1 => Ok(matches.remove(0)),
            _ => Err(StoreError::Ambiguous {
                prefix: prefix.to_owned(),
                matches,
            }),
        }
    }

    /// The directory for one session, whether or not it exists.
    ///
    /// The id has to be a single plain directory name: one that is empty, is
    /// `.` or `..`, or holds a separator would name the store root or something
    /// outside it. This rejects that before anything touches the filesystem.
    pub fn dir(&self, id: &SessionId) -> Result<PathBuf, StoreError> {
        validate_id(id)?;
        Ok(self.root.join(id.as_str()))
    }

    /// Make a session directory and take its lock.
    ///
    /// No index entry is written here. A session becomes discoverable when its
    /// first event, `session.created`, is committed; until then it is a
    /// directory holding a lock, and a crash in that window leaves nothing a
    /// listing or a resume would pick up.
    pub fn create(&self, new: NewSession) -> Result<OpenSession, StoreError> {
        self.create_under(new, None)
    }

    /// Make a session directory for a child of `parent` at `depth`.
    ///
    /// The child is an ordinary session in the store, one directory beside the
    /// parent's, and `parent_id` in its index is what makes it a child. It is
    /// listed, locked, resumed and recovered exactly like a session someone
    /// started, because everything that reads a session reads it that way.
    pub fn create_child(
        &self,
        parent: &SessionId,
        depth: u8,
        new: NewSession,
    ) -> Result<OpenSession, StoreError> {
        self.create_under(new, Some((parent.clone(), depth)))
    }

    fn create_under(
        &self,
        new: NewSession,
        parent: Option<(SessionId, u8)>,
    ) -> Result<OpenSession, StoreError> {
        let id = crate::id::new_session_id();
        let dir = self.dir(&id)?;
        self.make_dirs(&dir)?;

        let lock = self.lock(&id, &dir)?;
        let now = utc_now();
        let meta = SessionMeta::new(
            id.clone(),
            new.cwd,
            None,
            now.clone(),
            now,
            new.model,
            new.provider,
            new.api,
            parent.as_ref().map(|(id, _)| id.clone()),
            parent.map_or(0, |(_, depth)| depth),
            None,
            SessionStatus::Idle,
            new.servo_version,
        );

        let discard = Discard::made(dir.clone());
        Ok(OpenSession {
            dir,
            meta: Arc::new(Mutex::new(meta)),
            log: Some(StoredLog::default()),
            named: AtomicBool::new(false),
            _discard: discard,
            _lock: lock,
            log_file: Mutex::new(None),
            sync: self.sync,
        })
    }

    /// Take the lock on an existing session and read its log.
    ///
    /// The tail of the log is repaired here, before anyone can append to it: a
    /// half-written final line is dropped rather than folded into the session.
    /// The index is then rebuilt from the log, because the log is the record: a
    /// cache left behind by a crash, an ignored write, or an earlier run must
    /// never decide which model or title a resume gets.
    pub fn open(&self, id: &SessionId) -> Result<OpenSession, StoreError> {
        self.open_locked(id)?.scan()
    }

    /// Take the lock on an existing session and read its index, not its log.
    ///
    /// This is the first half of [`SessionStore::open`], split out for the one
    /// caller that has to act on a session it may not be able to read: a resume
    /// reconciles the records in `run/` first, and reconciling after the log is
    /// scanned means a log that cannot be read also leaves a command the killed
    /// process started running unsupervised.
    ///
    /// What comes back can describe the session but not its history, so
    /// [`OpenSession::scan`] must run before the log, the sink, or the fold is
    /// used. An index that is missing or not this session's falls back to
    /// reading the log here: a directory that cannot even be identified is
    /// nothing to reconcile.
    pub fn open_locked(&self, id: &SessionId) -> Result<OpenSession, StoreError> {
        self.lock_only(id)?.into_session()
    }

    /// Name a stored session: append a `session.renamed` to its log and put the
    /// name in its index.
    ///
    /// The name is checked before the session is touched, and what comes back is
    /// the title as it is stored, which is the name trimmed and cut to the length a
    /// listing shows. The session is opened the way a resume opens it, under its
    /// lock, so a session another process is running is refused rather than
    /// written to from two places, and a torn tail is repaired before the record
    /// follows it. Nothing else is written: no `session.resumed`, and the session
    /// keeps the date it had, because a name is not activity.
    pub fn rename(&self, id: &SessionId, name: &str) -> Result<String, StoreError> {
        let title = chosen_title(name).map_err(StoreError::Name)?;
        let open = Arc::new(self.open(id)?);
        let seq = open
            .events()
            .last()
            .and_then(|event| event.seq)
            .map_or(1, |seq| seq + 1);
        let event = Event::committed(
            seq,
            utc_now(),
            CommittedPayload::SessionRenamed {
                title: title.clone(),
                generated: false,
            },
        );
        open.append_only()
            .write(event)
            .map_err(|error| StoreError::io(&open.dir().join(EVENTS_FILE), error))?;
        Ok(title)
    }

    /// A session's committed events, read without its lock.
    ///
    /// A reader that must not disturb what it is reading from — a resume of a
    /// child asking its parent what it was spawned with, while the parent is
    /// still running — cannot open it: the lock is exclusive, and what a running
    /// servo holds would come back as `SessionLocked` for a question the child's
    /// own record already answers. The log is append-only and one record is one
    /// line, so what is on disk is what was committed; a torn tail is left alone
    /// here, exactly as a listing leaves it, and nothing is repaired.
    ///
    /// A session with no log has no events, which is a question not yet
    /// answered, not an error: the caller decides what an absent record means.
    pub fn committed(&self, id: &SessionId) -> Result<Vec<Event>, StoreError> {
        Ok(read_log(&self.dir(id)?)?.events)
    }

    /// The sessions a session started as children, in the order its log names
    /// them.
    ///
    /// A resume settles what the session below it left running, and the parent's
    /// `child.spawned` is the only place that link is written. It is read the way
    /// [`SessionStore::committed`] reads a log, without the lock and without
    /// repairing anything, but line by line and forgiving: a line that does not
    /// parse is skipped instead of failing the read, because the log a crash
    /// killed ends in a torn line, and one corrupt record fails an `open` while
    /// saying nothing about the children around it, which may be the ones still
    /// running. A fork is left out: it is an independent session, not work the
    /// parent was waiting on. A session with no log started nothing.
    ///
    /// A user fork copies its source's records, `child.spawned` included, and the
    /// ones it copied stay history: the sessions they name are the source's, and
    /// the source is the session a resume settles them for. They are told apart by
    /// the fork's `session.created`, whose `forked_from.seq` is the last record
    /// copied; what the fork spawns after that is its own. A log whose first
    /// record will not read cannot say it was a fork, and names every child it can
    /// read: settling a child twice costs a lock, and skipping one that is still
    /// running costs the workspace.
    ///
    /// The cost is one read of the whole log, and a resume does it for every
    /// descendant. The upgrade path, if that ever matters, is a marker under
    /// `run/` written when the child is made.
    pub fn children_of(&self, id: &SessionId) -> Result<Vec<SessionId>, StoreError> {
        let path = self.dir(id)?.join(EVENTS_FILE);
        let bytes = match read_private(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(StoreError::io(&path, error)),
        };
        gate_log_schema(&path, &bytes)?;
        const SPAWN: &[u8] = b"child.spawned";
        let copied_through = bytes
            .split(|byte| *byte == b'\n')
            .next()
            .and_then(|first| Logged::parse_line(first).ok())
            .and_then(|record| match record.into_event().payload {
                EventPayload::SessionCreated {
                    forked_from: Some(from),
                    ..
                } => Some(from.seq),
                _ => None,
            })
            .unwrap_or(0);
        let mut children = Vec::new();
        for line in bytes.split(|byte| *byte == b'\n') {
            // A log holds every reply the model wrote, and only a handful of its
            // lines can name a child: the cheap test keeps a resume from parsing
            // the rest of them for it.
            if !line.windows(SPAWN.len()).any(|window| window == SPAWN) {
                continue;
            }
            let Ok(record) = Logged::parse_line(line) else {
                continue;
            };
            let event = record.into_event();
            if event.seq.is_some_and(|seq| seq <= copied_through) {
                continue;
            }
            if let EventPayload::ChildSpawned {
                child_id,
                kind: ChildKind::Child,
                ..
            } = event.payload
                && !children.contains(&child_id)
            {
                children.push(child_id);
            }
        }
        Ok(children)
    }

    /// Copy `source` up to the end of a finished turn into a new session.
    ///
    /// `turn` counts from 1; `None` is the latest turn that finished. The new
    /// session is an ordinary one in its source's directory: its log is the
    /// source's records up to the cut ([`crate::fork`] decides where), led by a
    /// `session.created` that names the new id and records where it came from,
    /// and it holds its own copy of every blob and saved output those records
    /// cite. A resume needs nothing from the source, so a fork outlives it.
    ///
    /// The source is read the way an inspector reads it, without its lock, so a
    /// session another process is running can be forked; the fork takes its own
    /// lock while it is written. Nothing of the source is written.
    ///
    /// Every refusal is decided before the new directory is made. A failure after
    /// that takes the directory back with it, because the log is the last thing
    /// written and a directory with no log is one [`Discard`] removes.
    pub fn fork(&self, source: &SessionId, turn: Option<u32>) -> Result<Forked, StoreError> {
        let refuse = |refusal| StoreError::Fork {
            source: source.clone(),
            refusal,
        };
        let from_dir = self.dir(source)?;
        if !from_dir.is_dir() {
            return Err(StoreError::NotFound(source.clone()));
        }
        let read = read_log_for_fork(&from_dir)?;
        let raw_lines = read.lines;
        let events = read.events;
        match events.iter().find_map(|event| match &event.payload {
            EventPayload::SessionCreated {
                parent_id, depth, ..
            } => Some(parent_id.is_some() || *depth > 0),
            _ => None,
        }) {
            None => return Err(StoreError::NotInitialized(source.clone())),
            Some(true) => return Err(refuse(ForkRefusal::Child)),
            Some(false) => {}
        }
        let cut = cut(&events, turn).map_err(refuse)?;
        let kept = &events[..cut.end];
        let raw_lines = &raw_lines[..cut.end];

        // What the kept records cite, found before anything is made: a source
        // that lost one cannot be copied whole, and a half-made fork is not one.
        let mut files = std::collections::BTreeSet::new();
        for event in kept {
            // A result that names its saved output by the path into this session's
            // directory is a log from before results said `$SESSION`: the fork
            // would copy the file and still tell the model to read the source's.
            if let EventPayload::ToolFinished {
                outcome:
                    servo_agent_sdk::protocol::ExecOutcome {
                        output_path: Some(path),
                        output_inline,
                        ..
                    },
                ..
            }
            | EventPayload::ShellFinished {
                outcome:
                    servo_agent_sdk::protocol::ExecOutcome {
                        output_path: Some(path),
                        output_inline,
                        ..
                    },
                ..
            } = &event.payload
                && spill_file(path, source).is_some()
                && output_inline.contains(path.as_str())
            {
                return Err(refuse(ForkRefusal::AbsoluteSpill {
                    path: PathBuf::from(path),
                }));
            }
            for blob in cited_blobs(&event.payload) {
                files.insert(PathBuf::from(BLOBS_DIR).join(blob_name(blob)?));
            }
            // A request names the prompt it was sent with by hash alone, and a hook
            // can have replaced the one the session opened with, so a replay of a
            // copied request needs that blob in the fork as well.
            if let Some(hash) = cited_prompt(&event.payload) {
                let blob = BlobRef::new(format!("sha256:{hash}"));
                files.insert(PathBuf::from(BLOBS_DIR).join(blob_name(&blob)?));
            }
            if let Some(name) = spill_name(&event.payload, source) {
                files.insert(PathBuf::from(OUTPUTS_DIR).join(name));
            }
        }
        for file in &files {
            let path = from_dir.join(file);
            if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
                return Err(refuse(ForkRefusal::Missing { path }));
            }
        }

        let id = crate::id::new_session_id();
        let dir = self.dir(&id)?;
        self.make_dirs(&dir)?;
        let lock = self.lock(&id, &dir)?;
        let discard = Discard::made(dir.clone());
        for file in &files {
            copy_private(&from_dir.join(file), &dir.join(file), self.sync)?;
        }
        // The copies are on disk, and so are the names they are under, before the
        // log that cites them is: a crash after the log is published must not
        // leave a fork whose records name files that are gone or half written.
        for folder in [BLOBS_DIR, OUTPUTS_DIR] {
            let folder = dir.join(folder);
            if folder.is_dir() {
                sync_dir(&folder, self.sync)?;
            }
        }

        let from = ForkedFrom::new(
            source.clone(),
            cut.turn,
            kept.last().and_then(|event| event.seq).unwrap_or_default(),
        );
        let mut copied = Vec::with_capacity(kept.len());
        let mut rewritten = Vec::with_capacity(kept.len());
        let mut named = false;
        let mut pending_questions: Vec<servo_agent_sdk::QuestionId> = Vec::new();
        for event in kept {
            let mut event = event.clone();
            let mut changed = false;
            match &mut event.payload {
                EventPayload::SessionCreated {
                    session_id,
                    forked_from,
                    ..
                } if !named => {
                    named = true;
                    changed = true;
                    *session_id = id.clone();
                    *forked_from = Some(from.clone());
                }
                EventPayload::ToolFinished {
                    outcome:
                        servo_agent_sdk::protocol::ExecOutcome {
                            output_path: Some(path),
                            ..
                        },
                    ..
                }
                | EventPayload::ShellFinished {
                    outcome:
                        servo_agent_sdk::protocol::ExecOutcome {
                            output_path: Some(path),
                            ..
                        },
                    ..
                } => {
                    // The record names the file it saved; in the fork that is
                    // the fork's copy, so the log cites nothing outside its own
                    // directory and still reads after the source is gone.
                    if let Some(name) = spill_file(path, source) {
                        *path = dir.join(OUTPUTS_DIR).join(name).display().to_string();
                        changed = true;
                    }
                }
                EventPayload::QuestionRequested { question_id, .. } => {
                    pending_questions.push(question_id.clone());
                }
                EventPayload::QuestionResolved { question_id, .. } => {
                    pending_questions.retain(|open| open != question_id);
                }
                _ => {}
            }
            rewritten.push(changed);
            copied.push(event);
        }
        // A fork is a session of its own: a question still pending in the source
        // cannot be answered in the child, so close it as cancelled there.
        let raw_count = copied.len();
        let mut seq = from.seq;
        let ts = copied
            .iter()
            .rev()
            .find_map(|event| event.ts.clone())
            .unwrap_or_default();
        for question_id in pending_questions {
            seq += 1;
            copied.push(Event::committed(
                seq,
                ts.clone(),
                CommittedPayload::QuestionResolved {
                    question_id,
                    outcome: servo_agent_sdk::QuestionOutcome::Cancelled,
                },
            ));
            rewritten.push(true);
        }
        debug_assert_eq!(raw_lines.len(), raw_count);
        let path = dir.join(EVENTS_FILE);
        let records = copied
            .iter()
            .zip(&rewritten)
            .enumerate()
            .map(|(index, (event, changed))| {
                if *changed {
                    LogRecord::Event(event)
                } else {
                    LogRecord::Raw(raw_lines[index].as_slice())
                }
            })
            .collect::<Vec<_>>();
        publish_fork(&dir, &rebuild_meta(&id, &copied).0, &records, self.sync).map_err(
            |error| match error {
                StoreError::Corrupt { reason, .. } => StoreError::Corrupt { path, reason },
                other => other,
            },
        )?;
        // The session is only listed once its directory entry is durable too.
        sync_dir(&self.root, self.sync)?;

        // The log is there, so the discard keeps the directory; the lock goes
        // after it, as it does for every handle.
        drop(discard);
        drop(lock);
        Ok(Forked {
            id,
            from,
            reason: cut.reason,
        })
    }

    /// Take the lock on an existing session and hold nothing but its directory.
    ///
    /// One step further back than [`SessionStore::open_locked`]: neither the
    /// index nor the log is read, so this succeeds for a session whose
    /// `meta.json` is missing and whose log cannot be parsed. That is what a
    /// resume needs, because the command a killed servo left running is
    /// recorded in `run/` and is settled before anything is read: failing the
    /// resume on an unreadable log first would leave that command's process
    /// group running against the workspace the new session is about to use.
    ///
    /// [`LockedDir::into_session`] is the read that follows, on this same lock,
    /// and it is the one that can fail on the index or the log.
    pub fn lock_only(&self, id: &SessionId) -> Result<LockedDir, StoreError> {
        let dir = self.dir(id)?;
        if !dir.is_dir() {
            return Err(StoreError::NotFound(id.clone()));
        }

        let lock = self.lock(id, &dir)?;
        Ok(LockedDir {
            id: id.clone(),
            dir,
            _lock: lock,
            sync: self.sync,
        })
    }

    /// The process holding `id` open, or `None` when no process does.
    ///
    /// A shared lock is tried without waiting and dropped at once, so the probe
    /// never writes the pid file and never blocks. It holds that shared lock for
    /// the moment it takes to drop it: a resume that tries to take the session in
    /// that same moment is told the session is locked. Only operations a person
    /// types probe, which is why that window is accepted rather than closed.
    pub fn holder(&self, id: &SessionId) -> Result<Option<u32>, StoreError> {
        let dir = self.dir(id)?;
        if !dir.is_dir() {
            return Err(StoreError::NotFound(id.clone()));
        }
        let path = dir.join(LOCK_FILE);
        let mut options = OpenOptions::new();
        options.read(true);
        let file = match open_private(&path, &mut options) {
            Ok(file) => file,
            // A session that was never locked has no lock file, and nothing holds it.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(StoreError::io(&path, error)),
        };
        match Flock::lock(file, FlockArg::LockSharedNonblock) {
            Ok(_released_on_drop) => Ok(None),
            Err((_, error)) if error == Errno::EWOULDBLOCK || error == Errno::EAGAIN => {
                // A holder that has not written its pid yet is still a holder.
                Ok(Some(read_pid(&path).unwrap_or(0)))
            }
            Err((_, error)) => Err(StoreError::io(&path, io::Error::from(error))),
        }
    }

    /// The newest session a person started in `cwd`, which is what `--resume`
    /// means, and the directories a listing had to leave out while choosing it.
    ///
    /// A child, a session whose index names a `parent_id` at any depth, is never
    /// the answer: a plugin started it for a conversation that is not its own to
    /// continue. A servo killed while a plugin's child session runs leaves the
    /// child with the newest log in the directory and the parent unfinished, so
    /// resuming the newest session of any kind would continue the child and
    /// never settle the parent. A child stays in [`SessionStore::list`] and is resumed by its id,
    /// while the session that started it is still stored; when children are all a
    /// directory holds, [`StoreError::NothingToResume`] says so, because "nothing
    /// stored" would be false.
    ///
    /// Newest is decided from the logs, which are also what the listing
    /// sorts by. The index is a cache: a `meta.json` write that did not
    /// land leaves the entry older than the log behind it, and choosing on that
    /// would resume a conversation the person moved on from while the newer one
    /// sat unread — and unreconciled, because a session this never selects is
    /// one no resume ever takes the lock on. The last committed event's
    /// timestamp is the durable truth, so it is read from the end of each
    /// candidate's log; a log that cannot be read falls back to the cached time
    /// for that one, because a tiebreak is all a missing answer is, and it must
    /// not cost `--resume` every other session.
    ///
    /// A session that cannot be read is passed over in favour of an older one
    /// that can, and comes back in the second half of the pair: it may be newer
    /// than the one returned, so a caller that resumes the fallback silently
    /// would continue an older conversation with no word about the one it
    /// bypassed. When nothing can be read and something could not, that
    /// session's error is the answer: saying there is nothing to resume would
    /// hide a log that needs attention. An unreadable directory has no `cwd` to
    /// compare and no parentage to read, so it counts as a candidate wherever the
    /// caller is, and a directory holding only children and one such directory
    /// answers with that directory's error rather than with "only children".
    pub fn latest_in(&self, cwd: &str) -> Result<(SessionId, Vec<Skipped>), StoreError> {
        let Listed { entries, skipped } = self.list(Some(cwd))?;
        let (children, started): (Vec<_>, Vec<_>) = entries
            .into_iter()
            .partition(|meta| meta.parent_id.is_some());
        // The listing is already ordered by activity, and partitioning keeps
        // the relative order of the sessions a person started.
        if let Some(newest) = started.into_iter().next() {
            return Ok((newest.id, skipped));
        }
        match skipped.into_iter().next() {
            Some(skipped) => Err(skipped.error),
            None => Err(StoreError::NothingToResume {
                cwd: cwd.to_owned(),
                only_children: !children.is_empty(),
            }),
        }
    }

    /// The entries ordered the way a resume chooses: the newest activity first,
    /// with the id breaking a tie because a ULID is monotonic in time.
    ///
    /// A listing and the resume that follows it must agree on how recent a
    /// session is, so both are ordered out of the log's own last activity
    /// timestamp. The cache is only the fallback for a log that has no readable
    /// record, because a stale `meta.json` must not move a session past one whose
    /// log is newer. A listing is ordered before its limit is applied rather than
    /// after.
    ///
    /// The order says nothing about which sessions are listed. A listing shows
    /// every session, children included, so its first entry is the newest one of
    /// any kind; [`SessionStore::latest_in`] takes the first of the ones a person
    /// started, and a child is resumed by its id while the session that started it
    /// is still stored.
    #[must_use]
    pub fn ordered_by_activity(&self, entries: Vec<SessionMeta>) -> Vec<SessionMeta> {
        let mut ordered: Vec<(String, SessionMeta)> = entries
            .into_iter()
            .map(|meta| {
                let dir = self.root.join(meta.id.as_str());
                let activity = last_activity(&dir).unwrap_or_else(|| meta.updated_at.clone());
                (activity, meta)
            })
            .collect();
        ordered.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.id.cmp(&a.1.id)));
        ordered.into_iter().map(|(_, meta)| meta).collect()
    }

    /// Every session, newest activity first.
    ///
    /// `cwd` restricts the listing to sessions started in that directory, named
    /// by any spelling of it: a session started through a symlink is a session in
    /// the directory the caller is in, and a resume in the real directory has to
    /// find it. A
    /// session whose `meta.json` is unreadable is rebuilt in memory from its
    /// log rather than left out, because a listing is where a person goes to
    /// find it. A directory whose log cannot be read at all is listed under
    /// [`Listed::skipped`] and the walk carries on, unless its cached
    /// `meta.json` is valid: that cache still lists and dates the session for a
    /// resume to report the read failure. One corrupt session must not cost the
    /// person every other one. A log whose `session.created` names a newer
    /// schema is skipped with [`StoreError::NewerLog`], and an older unsupported
    /// schema is corrupt. A directory whose log holds no committed event yet is
    /// skipped silently: it is a session that was never started, not one to
    /// show or resume.
    ///
    /// A listing takes no lock and writes nothing, so it never races the
    /// process that owns a session. Its order is the same activity order
    /// [`SessionStore::latest_in`] chooses in, read from the log rather than
    /// trusted from a cache the writer may not have reached yet. Only a log with
    /// no readable record falls back to the cached `updated_at`.
    pub fn list(&self, cwd: Option<&str>) -> Result<Listed, StoreError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Listed::default()),
            Err(error) => return Err(StoreError::io(&self.root, error)),
        };

        // Resolved once: every entry is compared against the same question, and
        // the answer does not change inside one walk.
        let asked = cwd.map(|cwd| (cwd, fs::canonicalize(cwd).ok()));

        let mut listed = Listed::default();
        for entry in entries {
            let entry = entry.map_err(|error| StoreError::io(&self.root, error))?;
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let id = SessionId::from(entry.file_name().to_string_lossy().into_owned());
            // A missing or empty log is a session that was never started, and
            // skipping it silently is right. Any other failure is a directory
            // this listing owed the person, and hiding it would also hide it
            // from the resume that promises to warn about what it bypassed.
            match has_committed_event(&dir) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) => {
                    listed.skipped.push(Skipped { id, error });
                    continue;
                }
            }
            // A cached `meta.json` is only trusted after the log's own header
            // says this build reads its schema. The header is the first line,
            // so this check is one read rather than a scan of the whole log.
            if let Err(error) = gate_log_header(&dir) {
                listed.skipped.push(Skipped { id, error });
                continue;
            }
            let meta = match read_meta(&dir) {
                Ok(meta) if meta.id == id => meta,
                _ => {
                    // The entry stays in memory: this listing holds no lock,
                    // and the session may be one another process is writing to.
                    let events = match read_log(&dir) {
                        Ok(read) => read.events,
                        Err(error) => {
                            listed.skipped.push(Skipped { id, error });
                            continue;
                        }
                    };
                    if !is_initialized(&events) {
                        continue;
                    }
                    rebuild_meta(&id, &events).0
                }
            };
            if asked
                .as_ref()
                .is_none_or(|(cwd, resolved)| same_workspace(&meta.cwd, cwd, resolved.as_deref()))
            {
                listed.entries.push(meta);
            }
        }

        listed.entries = self.ordered_by_activity(listed.entries);
        Ok(listed)
    }

    fn make_dirs(&self, dir: &Path) -> Result<(), StoreError> {
        // The store root is shared and may already exist. The session directory
        // itself must be new: adopting one already there would put two sessions
        // under one lock and let a fresh session inherit another's records.
        create_dir_private(&self.root).map_err(|error| StoreError::io(&self.root, error))?;
        let session = dir.to_path_buf();
        create_new_dir_private(&session).map_err(|error| StoreError::io(&session, error))?;
        for sub in [
            dir.join(BLOBS_DIR),
            dir.join(OUTPUTS_DIR),
            dir.join(RUN_DIR),
            dir.join(BIN_DIR),
            dir.join(SESSION_TMP_DIR),
        ] {
            create_new_dir_private(&sub).map_err(|error| StoreError::io(&sub, error))?;
        }
        // The session directory and the folders inside it are entries whose
        // survival a later blob or log depends on.
        sync_dir(dir, self.sync)?;
        sync_dir(&self.root, self.sync)
    }

    /// Take the exclusive lock, or say who has it.
    ///
    /// The pid is written after the lock is held, so a process that reads the
    /// file is reading the current holder's and not a crashed process's, and
    /// [`SessionLock`] clears it before releasing the lock.
    fn lock(&self, id: &SessionId, dir: &Path) -> Result<SessionLock, StoreError> {
        let path = dir.join(LOCK_FILE);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        let file =
            open_private(&path, &mut options).map_err(|error| StoreError::io(&path, error))?;

        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(mut lock) => {
                // The pid lands after the lock, so whatever a reader sees is the
                // holder's, not a stale number from a process that died.
                let _ = lock.set_len(0);
                let _ = write!(lock, "{}", std::process::id());
                let _ = lock.flush();
                Ok(SessionLock(lock))
            }
            Err((_, error)) if error == Errno::EWOULDBLOCK || error == Errno::EAGAIN => {
                Err(StoreError::SessionLocked {
                    id: id.clone(),
                    pid: read_pid(&path),
                })
            }
            Err((_, error)) => Err(StoreError::io(&path, io::Error::from(error))),
        }
    }
}

/// The session's exclusive lock, with the holder's pid in its file.
///
/// The pid is cleared before the lock is released, so a file that is not held
/// names no process. The file itself stays, because removing a lock file races
/// a contender that has already opened it; the lock state is what says whether
/// a session is open.
#[derive(Debug)]
struct SessionLock(Flock<File>);

impl Drop for SessionLock {
    fn drop(&mut self) {
        let _ = self.0.set_len(0);
    }
}

/// The lock on a session, and nothing read from it.
///
/// [`SessionStore::lock_only`] hands one back for a caller that has to act on a
/// session before it can know whether the session is readable: a resume settles
/// the process group a killed servo recorded in `run/`, and an unreadable log
/// must not skip that. [`LockedDir::into_session`] reads the index and carries
/// this lock into the [`OpenSession`], so no other process can open the session
/// between the act and the read.
#[derive(Debug)]
pub struct LockedDir {
    id: SessionId,
    dir: PathBuf,
    /// Dropped last: the lock is released after everything else is gone.
    _lock: SessionLock,
    sync: SyncMode,
}

impl LockedDir {
    /// The session this lock is on.
    #[must_use]
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    /// The session's directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where a killed servo recorded a running command's process group.
    #[must_use]
    pub fn run_dir(&self) -> PathBuf {
        self.dir.join(RUN_DIR)
    }

    /// [`OpenSession::pending_reaped`], on a session that has not been read.
    pub fn pending_reaped(&self) -> Result<Vec<(Reaped, Option<String>)>, StoreError> {
        read_reaped(&self.dir)
    }

    /// [`OpenSession::remember_reaped`], on a session that has not been read.
    pub fn remember_reaped(&self, reaped: &[(Reaped, Option<String>)]) -> Result<(), StoreError> {
        write_reaped(&self.dir, reaped, self.sync)
    }

    /// [`OpenSession::forget_reaped`], on a session that has not been read.
    pub fn forget_reaped(&self) {
        clear_reaped(&self.dir);
    }

    /// Read the index, rebuilding it from the log when it is missing or stale.
    ///
    /// The lock carries over, so the session cannot be opened by another process
    /// between the reconciliation this handle exists for and this read.
    pub fn into_session(self) -> Result<OpenSession, StoreError> {
        match read_meta(&self.dir) {
            Ok(meta) if meta.id == self.id => Ok(OpenSession {
                dir: self.dir,
                meta: Arc::new(Mutex::new(meta)),
                log: None,
                named: AtomicBool::new(false),
                _discard: Discard::kept(),
                _lock: self._lock,
                log_file: Mutex::new(None),
                sync: self.sync,
            }),
            _ => scan(&self.id, self.dir, self._lock, self.sync),
        }
    }
}

/// A session this process may write: the lock is held for as long as this lives.
///
/// [`SessionStore::open_locked`] hands back one that describes the session but
/// has not read its log; [`OpenSession::scan`] finishes the job. Every other
/// constructor returns one that is already complete.
///
/// Dropping the handle of a session that never committed anything leaves nothing
/// behind: see [`Discard`].
#[derive(Debug)]
pub struct OpenSession {
    dir: PathBuf,
    meta: Arc<Mutex<SessionMeta>>,
    /// The log as `open` found it, or `None` between `open_locked` and `scan`.
    log: Option<StoredLog>,
    /// Whether a person has named the session, which a generated name must not
    /// replace. Read from the log at the scan and kept current by the sink.
    named: AtomicBool,
    /// Takes the directory with the handle when the session never started.
    _discard: Discard,
    /// Dropped last: the lock is released after everything else is gone.
    _lock: SessionLock,
    /// The open append descriptor, shared by every log append this session makes.
    log_file: Mutex<Option<File>>,
    /// Sync strength used for log and index writes.
    sync: SyncMode,
}

/// Removes a session's directory when its handle goes and nothing was ever
/// committed to it.
///
/// A directory is made before its first event, so a session that is opened and
/// closed without a message would otherwise leave a lock, a `bin/`, and the
/// system prompt blob behind for a session no listing shows and no resume
/// accepts. Nothing is removed once the log holds a committed event: from then
/// on the session is real, whatever happens to the handle.
///
/// Only a directory this process made is taken back. A session that was already
/// there is one to recover, not one to delete: its blobs and captured outputs are
/// still there after a log that would not read, and the directory that gave them
/// up is the only place a recovery can find them.
///
/// It is a field of its own rather than a [`Drop`] on [`OpenSession`] because
/// [`OpenSession::scan`] hands the directory and the lock to a new handle, and a
/// type that owns a `Drop` cannot be taken apart. It is declared before the lock
/// so it runs while the lock is still held, which is the same on both Unix
/// filesystems servo runs on: unlinking a locked file leaves the lock with this
/// process, and no other process can be inside a directory whose lock it could
/// not take.
#[derive(Debug)]
struct Discard {
    /// The directory, when this process made it and may take it back.
    dir: Option<PathBuf>,
}

impl Discard {
    /// A directory this process has just made for a session nobody has used.
    fn made(dir: PathBuf) -> Self {
        Self { dir: Some(dir) }
    }

    /// A directory that was already there: a session resumed, or one re-read.
    ///
    /// Whatever it holds is the session's, not this process's: a log that
    /// would not read is a session to recover, and taking its directory would
    /// take the blobs and captured outputs a recovery needs.
    const fn kept() -> Self {
        Self { dir: None }
    }
}

impl Drop for Discard {
    fn drop(&mut self) {
        let Some(dir) = &self.dir else {
            return;
        };
        // A directory that cannot even be read is left alone: it says nothing
        // about the session, and this is not a place that can report a failure.
        if matches!(has_committed_event(dir), Ok(false)) {
            fs::remove_dir_all(dir).ok();
        }
    }
}

impl OpenSession {
    /// The session's directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Read and repair the log, then rebuild the index from it.
    ///
    /// A handle from [`SessionStore::open_locked`] needs this before anything
    /// reads the history; on one that is already complete it changes nothing.
    pub fn scan(self) -> Result<Self, StoreError> {
        if self.log.is_some() {
            return Ok(self);
        }
        let id = self.meta().id;
        scan(&id, self.dir, self._lock, self.sync)
    }

    /// The index entry as it stands now.
    #[must_use]
    pub fn meta(&self) -> SessionMeta {
        self.meta
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every committed event the log held when it was scanned.
    ///
    /// Empty on a handle [`SessionStore::open_locked`] returned, which has not
    /// read the log yet.
    #[must_use]
    pub fn events(&self) -> &[Event] {
        self.log
            .as_ref()
            .map_or(&[][..], |log| log.events.as_slice())
    }

    /// Bytes dropped from a torn final line, which the caller tells a person.
    ///
    /// This is every byte the log has lost and no `session.resumed` has
    /// recorded yet, not only what this open dropped: a run that died before it
    /// could record the loss leaves the count in the session directory, and the
    /// next open reports it again rather than letting the warning die with it.
    #[must_use]
    pub fn dropped_bytes(&self) -> u64 {
        self.log.as_ref().map_or(0, |log| log.dropped_bytes)
    }

    /// The log as found, in the shape a resume takes.
    #[must_use]
    pub fn log(&self) -> StoredLog {
        self.log.clone().unwrap_or_default()
    }

    /// What an earlier resume found running in `run/` and did not record.
    ///
    /// The executor deletes the record it settles, so an outcome that reached
    /// only this file is still the only account of that command. An outcome
    /// this process reached itself is not here yet: it goes in with
    /// [`OpenSession::remember_reaped`].
    ///
    /// Each outcome is its verdict and the file name of the `run/` record that
    /// settled it, when the sidecar kept one. The name is the identity: `Gone`
    /// names no process, and a number can belong to something else by the next
    /// resume, so a caller matching this against a fresh verdict has only the
    /// name to tell one record from another. A file written before names were
    /// kept reads back with the verdict and no name.
    ///
    /// A missing file is no outcomes. A file that exists but cannot be read or
    /// parsed is an error: it may hold a verdict about a group that is still
    /// running, so a caller must not treat it as empty and then overwrite it.
    pub fn pending_reaped(&self) -> Result<Vec<(Reaped, Option<String>)>, StoreError> {
        read_reaped(&self.dir)
    }

    /// Keep outcomes where a crash cannot take them, until the log records them.
    ///
    /// Takes the pairs [`OpenSession::pending_reaped`] returns, so a verdict
    /// written back still names the record it settled and the next resume can
    /// match a fresh verdict against it rather than adding a second opinion.
    pub fn remember_reaped(&self, reaped: &[(Reaped, Option<String>)]) -> Result<(), StoreError> {
        write_reaped(&self.dir, reaped, self.sync)
    }

    /// Forget the pending outcomes, once the log records them.
    pub fn forget_reaped(&self) {
        clear_reaped(&self.dir);
    }

    /// The sink the session writes through: append the log, flush it at turn
    /// boundaries, keep the
    /// index current, then hand the event to the frontend.
    ///
    /// The sink holds the session itself, not a copy of its path and metadata:
    /// an emitter that outlives every other handle still owns the lock, so
    /// another process cannot open the same log while this one can append.
    pub fn sink(self: &Arc<Self>, forward: Arc<dyn EventSink>) -> Arc<dyn EventSink> {
        Arc::new(LogSink {
            open: Arc::clone(self),
            forward: Some(forward),
        })
    }

    /// The durable half of [`OpenSession::sink`], with nothing to hand the event
    /// to afterwards.
    ///
    /// What comes between the log and the frontend is not the log's to order: a
    /// fanout that keeps the committed events and broadcasts them has to record
    /// an event the log already has, so it takes the append here and forwards the
    /// event itself after the record is made.
    pub fn append_only(self: &Arc<Self>) -> Arc<dyn EventSink> {
        Arc::new(LogSink {
            open: Arc::clone(self),
            forward: None,
        })
    }

    /// Store a payload under its own hash, and say where it is.
    ///
    /// Writing the same bytes twice is not an error and not a second copy: the
    /// name is the content.
    pub fn write_blob(&self, bytes: &[u8]) -> Result<BlobRef, StoreError> {
        let hash = sha256_hex(bytes);
        let dir = self.dir.join(BLOBS_DIR);
        let path = dir.join(hash.as_str());
        // A name only stands for its content when the file under it hashes to
        // that name. A zero-length, corrupt or replaced blob is written again
        // instead of being trusted because the path exists; an existing valid
        // copy is left alone. Two writers of the same payload each install a
        // complete file under a unique temporary name, so neither sees a
        // partial write.
        if !blob_matches(&path, hash.as_str()) {
            let existed = fs::symlink_metadata(&dir).is_ok();
            ensure_private_dir(&dir).map_err(|error| StoreError::io(&dir, error))?;
            if !existed {
                sync_dir(&self.dir, self.sync)?;
            }
            durable::atomic_write(&path, bytes, self.sync)
                .map_err(|error| StoreError::io(&path, error))?;
        }
        Ok(BlobRef::new(format!("sha256:{}", hash.as_str())))
    }

    /// A payload stored by [`OpenSession::write_blob`].
    pub fn read_blob(&self, blob: &BlobRef) -> Result<Vec<u8>, StoreError> {
        read_blob_in(&self.dir, blob)
    }

    /// Where full command output goes: `outputs/bash-<n>.txt`.
    #[must_use]
    pub fn outputs_dir(&self) -> PathBuf {
        self.dir.join(OUTPUTS_DIR)
    }

    /// Where a running command's process group is recorded, so the next resume can
    /// tell what this process left running.
    #[must_use]
    pub fn run_dir(&self) -> PathBuf {
        self.dir.join(RUN_DIR)
    }

    /// Where the session's command shims live, so its shell finds them first.
    #[must_use]
    pub fn bin_dir(&self) -> PathBuf {
        self.dir.join(BIN_DIR)
    }

    /// A private, host-owned temporary directory for this session.
    #[must_use]
    pub fn temp_dir(&self) -> PathBuf {
        self.dir.join(SESSION_TMP_DIR)
    }

    /// The sync strength this session's store uses.
    #[must_use]
    pub fn sync_mode(&self) -> SyncMode {
        self.sync
    }

    /// Append one complete log line through the session's shared descriptor.
    fn append_log(&self, line: &[u8]) -> io::Result<()> {
        let mut slot = self.log_file.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            let path = self.dir.join(EVENTS_FILE);
            let file = durable::open_log(&path).map_err(|error| {
                io::Error::new(error.kind(), format!("{}: {error}", path.display()))
            })?;
            *slot = Some(file);
        }
        let file = slot.as_mut().expect("just opened");
        file.write_all(line)
    }

    /// Flush the log descriptor, if one is open.
    pub(crate) fn sync_log(&self) -> io::Result<()> {
        let slot = self.log_file.lock().unwrap_or_else(PoisonError::into_inner);
        match slot.as_ref() {
            Some(file) => durable::sync_all(file, self.sync),
            None => Ok(()),
        }
    }

    /// Rewrite the index, for fields a caller owns rather than the log.
    pub fn update_meta(&self, change: impl FnOnce(&mut SessionMeta)) -> Result<(), StoreError> {
        let mut guard = self.meta.lock().unwrap_or_else(PoisonError::into_inner);
        let mut meta = guard.clone();
        change(&mut meta);
        write_meta(&self.dir, &meta, self.sync)?;
        *guard = meta;
        Ok(())
    }
}

/// The store's sink: the log first, whoever is next second.
///
/// The log is the record, so its complete line is handed to the OS before
/// anything else sees the event: a frontend that crashes, or a stdout consumer
/// that goes away, cannot cost the session its history. A turn boundary syncs
/// the log before the frontend is told the turn is over; the index is updated
/// after each write and its failure is not fatal, because it is rebuildable
/// from the log.
struct LogSink {
    /// The session as well as its path and metadata: the lock lives here.
    open: Arc<OpenSession>,
    /// What to hand the event to once the log has it, or nothing for a sink
    /// that is only the append.
    forward: Option<Arc<dyn EventSink>>,
}

impl std::fmt::Debug for LogSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogSink")
            .field("dir", &self.open.dir())
            .finish_non_exhaustive()
    }
}

impl LogSink {
    /// Keep `meta.json` current for the event that was just appended.
    ///
    /// `session.created` is the one that publishes the entry: it is what gives
    /// the session an identity, and before it there is nothing a listing or a
    /// resume could use. Every later event updates the cache through the same
    /// projection a rebuild uses, so the live entry and the log cannot disagree
    /// about a title, a timestamp, or a status.
    fn note(&self, event: &Event) {
        let publish = matches!(event.payload, EventPayload::SessionCreated { .. });
        self.update(publish, event);
    }

    /// Rewrite the index for a change in memory.
    fn update(&self, publish: bool, event: &Event) {
        let mut guard = self
            .open
            .meta
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut meta = guard.clone();
        let mut named = self.open.named.load(Ordering::SeqCst);
        apply(&mut meta, &mut named, event);
        if !publish && meta == *guard {
            self.open.named.store(named, Ordering::SeqCst);
            return;
        }
        // A failed index write costs a rebuild, not the session; the change it
        // carried stays in memory either way, so a later write cannot lose it.
        // The cache is atomically replaced now and synced at the turn boundary.
        let _ = write_meta_cache(self.open.dir(), &meta);
        *guard = meta;
        self.open.named.store(named, Ordering::SeqCst);
    }
}

impl EventSink for LogSink {
    fn sync(&self) -> io::Result<()> {
        self.open.sync_log()?;
        write_meta(self.open.dir(), &self.open.meta(), self.open.sync)
            .map_err(|error| io::Error::other(error.to_string()))
    }

    fn write(&self, event: Event) -> io::Result<()> {
        if event.is_committed() {
            let mut line =
                serde_json::to_vec(&event).map_err(|error| io::Error::other(format!("{error}")))?;
            // The newline is part of the same buffer because it is part of the
            // record: a second `write_all` is a window another writer can land
            // in, and a terminator that arrives after someone else's bytes ends
            // the wrong line.
            line.push(b'\n');
            self.open.append_log(&line)?;
            if matches!(&event.payload, EventPayload::SessionResumed { .. }) {
                // The record now carries the count, so the sidecar is done. It
                // is cleared only here, after the append is durable, so the
                // fact cannot fall between the two writes.
                clear_dropped(self.open.dir());
            }
            self.note(&event);
            // A turn boundary is the record's durability point: the whole
            // turn is in the OS before the frontend hears it is over, and a
            // power loss after this cannot take back a turn already reported.
            if matches!(&event.payload, EventPayload::TurnFinished { .. }) {
                <Self as EventSink>::sync(self)?;
            }
        }
        match &self.forward {
            Some(forward) => forward.write(event),
            None => Ok(()),
        }
    }
}

/// The first line of a message, shortened, or nothing if it is empty.
fn first_text(content: &[ContentPart]) -> Option<String> {
    let text = content.iter().find_map(|part| match part {
        ContentPart::Text { text } => Some(text.as_str()),
        _ => None,
    })?;
    let first = text.lines().find(|line| !line.trim().is_empty())?.trim();
    Some(shorten(first))
}

/// Read and repair the log, then rebuild the index from it.
///
/// The lock comes in already held: [`SessionStore::open`] and
/// [`SessionStore::open_locked`] both take it, and a lock cannot be taken twice
/// in one process.
fn scan(
    id: &SessionId,
    dir: PathBuf,
    lock: SessionLock,
    sync: SyncMode,
) -> Result<OpenSession, StoreError> {
    let read = read_log(&dir)?;
    if !is_initialized(&read.events) {
        return Err(StoreError::NotInitialized(id.clone()));
    }
    ensure_session_tmp(&dir).map_err(|error| StoreError::io(&dir.join(SESSION_TMP_DIR), error))?;
    // The count outlives this process: a resume that died before it could
    // record the loss leaves the number here for the next one to report.
    let previous = read_dropped(&dir);
    // A record naming this exact tail already accounts for it, so a scan
    // retried after a crash adds nothing rather than counting it twice.
    let counted_here = read.dropped > 0 && !previous.counts(read.good, read.dropped);
    let dropped_bytes = previous.total + if counted_here { read.dropped } else { 0 };
    if counted_here {
        // The record goes down before the truncation, because truncating
        // destroys the only evidence of how long the tail was: a crash between
        // the two would otherwise leave a log that lost bytes and a sidecar
        // that never said how many. The recorded tail is what lets a retried
        // scan recognise the same bytes instead of counting them again.
        write_dropped(
            &dir,
            DroppedRecord {
                tail_at: Some(read.good),
                tail_len: read.dropped,
                total: dropped_bytes,
            },
            sync,
        )?;
    }
    let (events, _) = truncate(&dir, read)?;
    if counted_here || previous.tail_at.is_some() {
        // The bytes the record named are gone from the log now, whether this
        // scan truncated them or the scan that wrote the record died before it
        // could. The total has to stay — that is what a resume reports — and
        // the identity has to go: an identity left naming a tail that no longer
        // exists would let the next tear of the same length at that same offset
        // look like the one already counted, and lose it. A record that never
        // knew a tail is already in this shape, which is why this writes the
        // bare total the legacy form uses.
        write_dropped(
            &dir,
            DroppedRecord {
                tail_at: None,
                tail_len: 0,
                total: dropped_bytes,
            },
            sync,
        )?;
    }

    let (meta, named) = rebuild_meta(id, &events);
    let cached = read_meta(&dir).ok().filter(|cached| cached.id == *id);
    if cached.as_ref() != Some(&meta) {
        // A failed write costs nothing here: the rebuilt entry is already the
        // truth, and the next open rebuilds it again.
        let _ = write_meta(&dir, &meta, sync);
    }

    Ok(OpenSession {
        dir,
        meta: Arc::new(Mutex::new(meta)),
        log: Some(StoredLog {
            events,
            dropped_bytes,
        }),
        named: AtomicBool::new(named),
        _discard: Discard::kept(),
        _lock: lock,
        log_file: Mutex::new(None),
        sync,
    })
}

/// Read `meta.json`, if it is there and it parses.
fn read_meta(dir: &Path) -> Result<SessionMeta, StoreError> {
    let path = dir.join(META_FILE);
    let bytes = read_private(&path).map_err(|error| StoreError::io(&path, error))?;
    serde_json::from_slice(&bytes).map_err(|error| StoreError::Corrupt {
        path,
        reason: error.to_string(),
    })
}

/// Write `meta.json` in one step: a reader sees the old file or the new one.
fn write_meta_cache(dir: &Path, meta: &SessionMeta) -> Result<(), StoreError> {
    let path = dir.join(META_FILE);
    let mut bytes = serde_json::to_vec_pretty(meta).map_err(|error| StoreError::Corrupt {
        path: path.clone(),
        reason: error.to_string(),
    })?;
    bytes.push(b'\n');
    durable::atomic_write_unsynced(&path, &bytes).map_err(|error| StoreError::io(&path, error))
}

fn write_meta(dir: &Path, meta: &SessionMeta, sync: SyncMode) -> Result<(), StoreError> {
    let path = dir.join(META_FILE);
    let mut bytes = serde_json::to_vec_pretty(meta).map_err(|error| StoreError::Corrupt {
        path: path.clone(),
        reason: error.to_string(),
    })?;
    bytes.push(b'\n');
    durable::atomic_write(&path, &bytes, sync).map_err(|error| StoreError::io(&path, error))
}

/// Apply one committed event to the index entry a log projects.
///
/// This is the only place metadata is derived from an event: the live cache
/// and [`rebuild_meta`] both call it, so a timestamp, title, or status cannot
/// mean one thing while a session runs and another after a crash. `named`
/// records whether a person has named the session, which keeps a later
/// generated title from replacing their choice.
fn apply(meta: &mut SessionMeta, named: &mut bool, event: &Event) {
    if let Some(ts) = activity_ts(event) {
        meta.updated_at = ts.to_owned();
    }
    if meta.created_at.is_empty()
        && let Some(ts) = event.ts.as_deref()
    {
        meta.created_at = ts.to_owned();
    }
    match &event.payload {
        EventPayload::SessionCreated {
            cwd,
            model,
            provider,
            api,
            parent_id,
            depth,
            forked_from,
            servo_version,
            ..
        } => {
            if let Some(ts) = event.ts.as_deref() {
                meta.created_at = ts.to_owned();
            }
            meta.cwd = safe_string(cwd.clone());
            meta.model = safe_string(model.clone());
            meta.provider = safe_string(provider.clone());
            meta.api = safe_string(api.clone());
            meta.parent_id = parent_id.clone();
            meta.depth = *depth;
            meta.forked_from = forked_from.clone();
            meta.servo_version = safe_string(servo_version.clone());
        }
        EventPayload::SessionResumed {
            model,
            provider,
            servo_version,
            ..
        } => {
            // `-m` and a different endpoint on a resume: the log says what
            // this run uses, so the cache has to say it too or a flag-free
            // resume reads the model it replaced.
            if let Some(model) = model {
                meta.model = safe_string(model.clone());
            }
            if let Some(provider) = provider {
                meta.provider = safe_string(provider.clone());
            }
            meta.servo_version = safe_string(servo_version.clone());
        }
        EventPayload::ModelChanged {
            provider,
            model,
            api,
        } => {
            // The list shows the model a session is on now, not the one it
            // started on.
            meta.model = safe_string(model.clone());
            meta.provider = safe_string(provider.clone());
            meta.api = safe_string(api.clone());
        }
        EventPayload::SessionReloaded { api: Some(api), .. } => {
            meta.api = safe_string(api.clone());
        }
        EventPayload::UserMessage { content, .. } => {
            if meta.title.is_none() {
                meta.title = first_text(content);
            }
        }
        // Not activity: renaming an old session does not make it the one a
        // bare resume picks, so `updated_at` is left where it was. A person's
        // name stays whatever the summarizer says later, and a generated name
        // that lost that race is not the title.
        EventPayload::SessionRenamed { title, generated } => {
            if !*generated {
                *named = true;
                meta.title = Some(title.clone());
            } else if !*named {
                meta.title = Some(title.clone());
            }
        }
        EventPayload::TurnStarted { .. } => {
            meta.status = SessionStatus::Active;
        }
        EventPayload::TurnFinished { reason, .. } => {
            meta.status = match reason {
                TurnReason::Completed | TurnReason::Stopped => SessionStatus::Idle,
                TurnReason::Interrupted => SessionStatus::Interrupted,
                TurnReason::Error => SessionStatus::Error,
                _ => SessionStatus::Error,
            };
        }
        _ => {}
    }
}

/// The timestamp by which an event dates a session, or `None` for a rename or
/// an event recorded without a time.
fn activity_ts(event: &Event) -> Option<&str> {
    if matches!(event.payload, EventPayload::SessionRenamed { .. }) {
        return None;
    }
    event.ts.as_deref()
}

/// The index entry the log implies, for a `meta.json` that is gone or wrong,
/// and whether a person named the session.
fn rebuild_meta(id: &SessionId, events: &[Event]) -> (SessionMeta, bool) {
    let mut meta = SessionMeta::new(
        id.clone(),
        String::new(),
        None,
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        None,
        0,
        None,
        SessionStatus::Idle,
        String::new(),
    );
    let mut named = false;
    for event in events {
        apply(&mut meta, &mut named, event);
    }
    if meta.created_at.is_empty() {
        meta.created_at = utc_now();
    }
    if meta.updated_at.is_empty() {
        meta.updated_at = meta.created_at.clone();
    }
    (meta, named)
}

/// What a log file held, read without changing it.
struct Read {
    /// Every event that parsed, in order, up to the first that did not.
    events: Vec<Event>,
    /// Bytes at the end that were not a complete event.
    dropped: u64,
    /// Bytes that were, which is where a repair truncates to.
    good: u64,
    /// Each parsed record's original bytes without its newline, when the reader
    /// must preserve records it does not rewrite.
    lines: Vec<Vec<u8>>,
}

/// The bytes a blob reference stands for, from a session directory that need not
/// be open.
///
/// Blobs are content-addressed, so this needs no lock and no index: a reader that
/// must not disturb a running session — `servo session inspect request` replaying
/// a prompt the writer still owns — resolves the name the log cites directly.
///
/// The name is checked before it is joined to the directory. A reference can come
/// out of a log a person or a crash wrote, and a path-shaped one would otherwise
/// name a file outside `blobs/` — `/dev/zero`, a FIFO, another session's log —
/// which reading would hang on or exhaust memory with before the content ever
/// got compared with its hash. A content address is sixty-four lowercase hex
/// digits and nothing else, so anything that is not one is refused here.
pub(crate) fn read_blob_in(dir: &Path, blob: &BlobRef) -> Result<Vec<u8>, StoreError> {
    let name = blob
        .as_str()
        .strip_prefix("sha256:")
        .filter(|name| is_blob_name(name))
        .ok_or_else(|| StoreError::InvalidBlob(blob.clone()))?;
    let path = dir.join(BLOBS_DIR).join(name);
    read_private(&path).map_err(|error| StoreError::io(&path, error))
}

/// Whether `name` is the one shape a blob file has: sixty-four lowercase hex
/// digits, the sha256 of the bytes it holds. No separators, no dots, no case
/// variants, so it cannot step outside the directory it is joined to.
fn is_blob_name(name: &str) -> bool {
    name.len() == 64
        && name
            .chars()
            .all(|ch| ch.is_ascii_digit() || ('a'..='f').contains(&ch))
}

/// Read the log, leaving the file alone.
///
/// A crash can leave the last line short of its newline, and nothing in that
/// tail is trustworthy. Dropping it is a write, though, so it is the caller's
/// decision: reading a log is something a listing does to a session someone
/// else may be writing.
///
/// A *complete* record that does not parse is not a torn tail: no crash writes
/// a newline after a half-written line, so the log is corrupt. It is reported
/// and left alone rather than truncated, because dropping it would also drop
/// every valid event behind it.
fn read_log(dir: &Path) -> Result<Read, StoreError> {
    read_log_inner(dir, false)
}

/// Read a log with each parsed record's original line bytes, for a fork that
/// copies untouched records verbatim instead of re-encoding them.
fn read_log_for_fork(dir: &Path) -> Result<Read, StoreError> {
    read_log_inner(dir, true)
}

fn read_log_inner(dir: &Path, keep_lines: bool) -> Result<Read, StoreError> {
    let path = dir.join(EVENTS_FILE);
    let bytes = match read_private(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Read {
                events: Vec::new(),
                dropped: 0,
                good: 0,
                lines: Vec::new(),
            });
        }
        Err(error) => return Err(StoreError::io(&path, error)),
    };
    parse_log(&path, &bytes, keep_lines)
}

/// Parse the bytes of a log, stopping at a torn final line.
///
/// Reading and repairing are separate because a listing or a committed read
/// must not touch what someone else may be writing. Keeping the parser pure
/// lets recovery tests cut a log at every byte without a directory per cut.
fn parse_log(path: &Path, bytes: &[u8], keep_lines: bool) -> Result<Read, StoreError> {
    let mut events = Vec::new();
    let mut lines = Vec::new();
    let mut good = 0;
    for (index, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let Some(text) = line.strip_suffix(b"\n") else {
            // No newline: the write was cut off mid-line.
            break;
        };
        gate_schema_line(path, text, index + 1)?;
        match Logged::parse_line(text) {
            Ok(record) => {
                let expected = events.len() as u64 + 1;
                match record.seq() {
                    Some(seq) if seq == expected => {}
                    Some(seq) => {
                        return Err(StoreError::Corrupt {
                            path: path.to_path_buf(),
                            reason: format!(
                                "line {}: seq {seq} follows {}, expected {expected}",
                                index + 1,
                                expected - 1
                            ),
                        });
                    }
                    None => {
                        return Err(StoreError::Corrupt {
                            path: path.to_path_buf(),
                            reason: format!("line {}: committed record has no seq", index + 1),
                        });
                    }
                }
                events.push(record.into_event());
                if keep_lines {
                    lines.push(text.to_vec());
                }
                good += line.len();
            }
            Err(error) => {
                return Err(StoreError::Corrupt {
                    path: path.to_path_buf(),
                    reason: format!("line {}: {error}", index + 1),
                });
            }
        }
    }

    Ok(Read {
        events,
        dropped: (bytes.len() - good) as u64,
        good: good as u64,
        lines,
    })
}

#[cfg(feature = "fuzz")]
pub(crate) fn fuzz_torn_tail(bytes: &[u8]) -> Result<(usize, u64), String> {
    let read = parse_log(Path::new("events.jsonl"), bytes, false).map_err(|e| e.to_string())?;
    Ok((read.events.len(), read.dropped))
}

/// Gate a log's `session.created` header without reading the rest of the log.
///
/// A listing trusts a cached index for every other field, so the one check it
/// still owes is that the log is one this build can read at all.
fn gate_log_header(dir: &Path) -> Result<(), StoreError> {
    let path = dir.join(EVENTS_FILE);
    let mut options = OpenOptions::new();
    options.read(true);
    // A log that cannot be opened or read has no schema answer; a listing
    // falls back to the cached index for that session as it did before, and
    // the resume that chooses it reads the log and reports the failure.
    let Ok(file) = durable::open_private(&path, &mut options) else {
        return Ok(());
    };
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return Ok(());
    }
    let mut line = Vec::new();
    if BufReader::new(file).read_until(b'\n', &mut line).is_err() {
        return Ok(());
    }
    let Some(text) = line.strip_suffix(b"\n") else {
        return Ok(());
    };
    gate_schema_line(&path, text, 1)
}

/// Refuse a complete log whose `session.created` header names a schema this
/// build cannot read, whether it is too new or older than the migrations kept.
///
/// Only the header is inspected, so a newer log is named as such rather than
/// failing on the first field shape this build does not recognize.
fn gate_log_schema(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    for (index, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let Some(text) = line.strip_suffix(b"\n") else {
            break;
        };
        gate_schema_line(path, text, index + 1)?;
    }
    Ok(())
}

fn gate_schema_line(path: &Path, line: &[u8], number: usize) -> Result<(), StoreError> {
    let Ok(Some(schema)) = servo_agent_sdk::log_schema(line) else {
        return Ok(());
    };
    let version = schema.version;
    if version > EVENT_SCHEMA_VERSION {
        return Err(StoreError::NewerLog {
            schema_version: version,
            written_by: schema.written_by,
        });
    }
    if version < MIN_EVENT_SCHEMA_VERSION {
        return Err(StoreError::Corrupt {
            path: path.to_path_buf(),
            reason: format!("line {number}: unsupported event schema version {version}"),
        });
    }
    Ok(())
}

/// Drop the torn tail of a log this process holds the lock on.
///
/// Only an incomplete final record is dropped; a complete record that does not
/// parse is corruption, which [`read_log`] reports without touching the file.
///
/// The count comes back for the caller to report and to persist: a resumed
/// session that lost its last record says so rather than pretending the log was
/// whole, and the session directory keeps saying it until a resume records it.
fn truncate(dir: &Path, read: Read) -> Result<(Vec<Event>, u64), StoreError> {
    if read.dropped > 0 {
        let path = dir.join(EVENTS_FILE);
        let mut options = OpenOptions::new();
        options.write(true);
        let file =
            open_private(&path, &mut options).map_err(|error| StoreError::io(&path, error))?;
        file.set_len(read.good)
            .map_err(|error| StoreError::io(&path, error))?;
    }
    Ok((read.events, read.dropped))
}

/// The pid the current lock holder wrote, if it wrote one.
fn read_pid(path: &Path) -> Option<u32> {
    String::from_utf8(read_private(path).ok()?)
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// What a `dropped` sidecar holds.
///
/// The offset and length together identify the one torn tail the total already
/// accounts for. The offset alone would not: a log truncated at `at` that then
/// takes a fresh torn tail at that same `at` is byte-for-byte the shape of a
/// scan that never truncated at all, so the length is what tells the two apart.
///
/// The identity lives only as long as the tail it names: a record is written
/// with it before the truncation, so a scan retried after a crash recognises the
/// bytes it already counted, and rewritten without it once the truncation has
/// happened, so the next tear at that offset starts a new count instead of
/// hiding behind this one.
///
/// Both are absent for a record written before the offset was kept, and for one
/// whose tail is gone: such a record knows how much was lost but not which tail
/// it counted, so the next scan counts the tail it finds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DroppedRecord {
    /// Where the already-counted torn tail begins in the log, when known.
    tail_at: Option<u64>,
    /// How long that torn tail was, when known.
    tail_len: u64,
    /// Every dropped byte no resume has recorded yet.
    total: u64,
}

impl DroppedRecord {
    /// Parse the one-line record: `at 128, len 42, total 42` when the counted
    /// tail is known, or a bare `42` for a legacy record.
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if let Ok(total) = text.parse::<u64>() {
            return Some(Self {
                tail_at: None,
                tail_len: 0,
                total,
            });
        }
        let (at, rest) = text.strip_prefix("at ")?.split_once(',')?;
        let (len, total) = rest.trim().strip_prefix("len ")?.split_once(',')?;
        let total = total.trim().strip_prefix("total ")?;
        Some(Self {
            tail_at: Some(at.trim().parse().ok()?),
            tail_len: len.trim().parse().ok()?,
            total: total.trim().parse().ok()?,
        })
    }

    /// Whether this record already accounts for the tail a scan found.
    fn counts(&self, good: u64, dropped: u64) -> bool {
        self.tail_at == Some(good) && self.tail_len == dropped
    }
}

impl std::fmt::Display for DroppedRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.tail_at {
            Some(at) => write!(f, "at {at}, len {}, total {}", self.tail_len, self.total),
            None => write!(f, "{}", self.total),
        }
    }
}

/// What the log has lost to torn tails and no resume has recorded yet.
///
/// A missing or unreadable record reads as nothing dropped: a lost count costs
/// a warning once, while failing here would cost the session.
fn read_dropped(dir: &Path) -> DroppedRecord {
    read_private(&dir.join(DROPPED_FILE))
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| DroppedRecord::parse(&text))
        .unwrap_or_default()
}

/// Write the record in one step, so a crash leaves either the previous one or
/// the new one and never half of either.
fn write_dropped(dir: &Path, record: DroppedRecord, sync: SyncMode) -> Result<(), StoreError> {
    let path = dir.join(DROPPED_FILE);
    durable::atomic_write(&path, format!("{record}\n").as_bytes(), sync)
        .map_err(|error| StoreError::io(&path, error))
}

/// Forget the count once the resume that reports it is committed.
fn clear_dropped(dir: &Path) {
    // A count that outlives its record repeats a warning once; it cannot make
    // the log wrong, so a failed removal is not worth failing an append over.
    let _ = fs::remove_file(dir.join(DROPPED_FILE));
}

/// One outcome from a `run/` record, in the shape this directory stores it.
///
/// A private mirror rather than a `serde` derive on the executor's own type: the
/// plugin contract says how an outcome looks to a plugin, not how servo keeps one
/// on disk, and the two change for different reasons.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum StoredReaped {
    Stopped { pid: u32 },
    Unverified { pid: u32, reason: String },
    Gone,
}

impl From<&Reaped> for StoredReaped {
    fn from(reaped: &Reaped) -> Self {
        match reaped {
            Reaped::Stopped { pid } => Self::Stopped { pid: *pid },
            Reaped::Unverified { pid, reason } => Self::Unverified {
                pid: *pid,
                reason: reason.clone(),
            },
            Reaped::Gone => Self::Gone,
            _ => Self::Gone,
        }
    }
}

impl From<StoredReaped> for Reaped {
    fn from(stored: StoredReaped) -> Self {
        match stored {
            StoredReaped::Stopped { pid } => Self::Stopped { pid },
            StoredReaped::Unverified { pid, reason } => Self::Unverified { pid, reason },
            StoredReaped::Gone => Self::Gone,
        }
    }
}

/// One entry of the `reaped` sidecar: a verdict and the record that settled it.
///
/// The record's file name is what makes a fresh verdict the same fact as a
/// pending one on it. `Gone` names no process, and the number a record names can
/// belong to something else by the next resume, so the name is the only identity
/// that outlives the executor deleting the record.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredOutcome {
    verdict: StoredReaped,
    /// Absent in a file this build wrote for a verdict whose record it could not
    /// name, and in every file written before names were kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    record: Option<String>,
}

/// What the sidecar held before a verdict was kept against its record: a bare
/// verdict. It still parses, because a file left by an earlier build must not
/// fail a resume.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StoredEntry {
    Named(StoredOutcome),
    Bare(StoredReaped),
}

/// Outcomes a resume reached and has not recorded yet.
///
/// A missing file is no outcomes, because there is nothing an earlier resume had
/// to keep. A file that exists and cannot be read or parsed is an error rather
/// than an empty list: it may hold a verdict about a group still running, and a
/// caller that read it as nothing would go on to overwrite the only account of
/// that command.
fn read_reaped(dir: &Path) -> Result<Vec<(Reaped, Option<String>)>, StoreError> {
    let path = dir.join(REAPED_FILE);
    let bytes = match read_private(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(StoreError::io(&path, error)),
    };
    let stored: Vec<StoredEntry> =
        serde_json::from_slice(&bytes).map_err(|error| StoreError::Corrupt {
            path,
            reason: error.to_string(),
        })?;
    Ok(stored
        .into_iter()
        .map(|entry| match entry {
            StoredEntry::Named(outcome) => (Reaped::from(outcome.verdict), outcome.record),
            StoredEntry::Bare(reaped) => (Reaped::from(reaped), None),
        })
        .collect())
}

/// Record the outcomes in one step, so a crash leaves either the previous list
/// or the new one and never a torn file.
fn write_reaped(
    dir: &Path,
    reaped: &[(Reaped, Option<String>)],
    sync: SyncMode,
) -> Result<(), StoreError> {
    let path = dir.join(REAPED_FILE);
    let stored: Vec<StoredOutcome> = reaped
        .iter()
        .map(|(verdict, record)| StoredOutcome {
            verdict: StoredReaped::from(verdict),
            record: record.clone(),
        })
        .collect();
    let bytes = serde_json::to_vec_pretty(&stored).map_err(|error| StoreError::Corrupt {
        path: path.clone(),
        reason: error.to_string(),
    })?;
    durable::atomic_write(&path, &bytes, sync).map_err(|error| StoreError::io(&path, error))
}

/// Forget the outcomes once the log records them.
fn clear_reaped(dir: &Path) {
    // As with `dropped`, an outcome that outlives its record repeats a line and
    // cannot make the log wrong, so a failed removal is not worth a failure.
    let _ = fs::remove_file(dir.join(REAPED_FILE));
}

/// Refuse an id that is not one plain directory name.
///
/// The id is joined onto the store root, so an empty id would name the root
/// itself and one with a separator or a `..` would escape it, letting `open`
/// create an index beside — or truncate the log of — an unrelated file. This
/// runs before anything touches the filesystem.
fn validate_id(id: &SessionId) -> Result<(), StoreError> {
    let text = id.as_str();
    let mut components = Path::new(text).components();
    let plain = matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none();
    if plain {
        Ok(())
    } else {
        Err(StoreError::InvalidId(id.clone()))
    }
}

/// Whether the log has the event that gives a session its identity.
/// Whether a stored `cwd` and the directory a caller asked about are the same
/// place.
///
/// A session records the directory it was started in, and a caller asks with the
/// one it is in: those are the same directory even when one spelling reached it
/// through a symlink. The strings are compared first because that always works,
/// including for a directory that has since been removed; resolving needs both
/// sides to exist and only says what the strings could not.
fn same_workspace(stored: &str, asked: &str, resolved: Option<&Path>) -> bool {
    if stored == asked {
        return true;
    }
    match resolved.map(|asked| fs::canonicalize(stored).map(|stored| stored == asked)) {
        Some(Ok(same)) => same,
        _ => false,
    }
}

fn is_initialized(events: &[Event]) -> bool {
    events
        .iter()
        .any(|event| matches!(event.payload, EventPayload::SessionCreated { .. }))
}

/// Whether the log holds anything at all, without reading it.
///
/// A directory is made before its first event is committed, so an empty or
/// missing log names a session that was never started, and either is `false`.
/// Every other failure to stat it is an error the caller has to report: a
/// directory this process may not search answers `false` to a check that
/// swallows the reason, which would hide the session from the listing and from
/// the resume that promises to warn about what it passes over.
fn has_committed_event(dir: &Path) -> Result<bool, StoreError> {
    let path = dir.join(EVENTS_FILE);
    match fs::metadata(&path) {
        Ok(meta) => Ok(meta.len() > 0),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(StoreError::io(&path, error)),
    }
}

/// The timestamp of the last committed event a log holds, read from its end.
///
/// The selection in [`SessionStore::latest_in`] needs this instead of the cached
/// `updated_at`, and a listing may be looking at a log someone else is still
/// appending to, so the file is read and never opened for writing.
///
/// Only the last [`TAIL_BYTES`] are read: the newest event is at the end, and
/// the log grows without bound. The window can start in the middle of a record,
/// and the final record can be a torn tail a crash left behind or one a listing
/// is not allowed to truncate, so the lines are walked backwards and a line that
/// does not parse is passed over rather than ending the search. `None` when the
/// window holds no readable event, which is the caller's cue to fall back to the
/// cache.
fn last_activity(dir: &Path) -> Option<String> {
    let path = dir.join(EVENTS_FILE);
    let mut options = OpenOptions::new();
    options.read(true);
    let mut file = open_private(&path, &mut options).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))
        .ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;

    for line in bytes.split(|byte| *byte == b'\n').rev() {
        let Ok(record) = Logged::parse_line(line) else {
            continue;
        };
        let event = record.into_event();
        if let Some(ts) = activity_ts(&event) {
            return Some(ts.to_owned());
        }
    }
    None
}

/// Ensure a session's private scratch directory is a real, owner-only directory.
fn ensure_session_tmp(dir: &Path) -> io::Result<()> {
    let path = dir.join(SESSION_TMP_DIR);
    ensure_private_dir(&path)?;
    Ok(())
}

/// Check an existing directory is not a symlink, is owned by this process's
/// user, and is mode 0700; create it privately when it does not exist.
fn ensure_private_dir(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => verify_private_dir(path, &meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            create_dir_private(path)?;
            let meta = fs::symlink_metadata(path)?;
            verify_private_dir(path, &meta)
        }
        Err(error) => Err(error),
    }
}

fn verify_private_dir(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    if !meta.file_type().is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "not a directory",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        if meta.uid() != nix::unistd::Uid::effective().as_raw() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "directory is not owned by the current user",
            ));
        }
        if meta.mode() & 0o777 != 0o700 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// Verify an existing file under a blob name hashes to that name and is a
/// regular, readable file. A missing or invalid file is simply not a copy yet.
fn blob_matches(path: &Path, name: &str) -> bool {
    read_private(path).is_ok_and(|bytes| sha256_hex(&bytes).as_str() == name)
}

/// Create a directory and any missing parents, owner-only on Unix.
///
/// The mode applies only to directories this call creates, so one that exists
/// already keeps whatever permissions it has.
pub(crate) fn create_dir_private(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Make a new directory, owner-only on Unix, and never adopt one already there.
fn create_new_dir_private(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Open a file, creating it owner-only when it is new (Unix only).
///
/// `O_NONBLOCK` makes opening a FIFO in place of the expected file return at
/// once instead of waiting for a writer, which no reader here wants. Other
/// non-regular files are rejected after the open, before any read.
fn open_private(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
        options
            .custom_flags((nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_NONBLOCK).bits());
    }
    options.open(path)
}

/// Read a session-owned file without following a symlink planted in its place.
///
/// Only a regular file no larger than [`MAX_PRIVATE_FILE_BYTES`] is read, and
/// the read itself is bounded even if the file grows after its size is checked.
fn read_private(path: &Path) -> io::Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options.read(true);
    let file = open_private(path, &mut options)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    if meta.len() > MAX_PRIVATE_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file is too large to read",
        ));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_PRIVATE_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PRIVATE_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file grew past the read limit",
        ));
    }
    Ok(bytes)
}

/// The file name of a blob a record cites, checked to be a content address
/// before it is joined to a directory.
fn blob_name(blob: &BlobRef) -> Result<&str, StoreError> {
    blob.as_str()
        .strip_prefix("sha256:")
        .filter(|name| is_blob_name(name))
        .ok_or_else(|| StoreError::InvalidBlob(blob.clone()))
}

/// The name of the saved output a `tool.finished` points at in `session`'s own
/// `outputs/`, when it points at one.
fn spill_name<'a>(payload: &'a EventPayload, session: &SessionId) -> Option<&'a str> {
    match payload {
        EventPayload::ToolFinished {
            outcome:
                servo_agent_sdk::protocol::ExecOutcome {
                    output_path: Some(path),
                    ..
                },
            ..
        }
        | EventPayload::ShellFinished {
            outcome:
                servo_agent_sdk::protocol::ExecOutcome {
                    output_path: Some(path),
                    ..
                },
            ..
        } => spill_file(path, session),
        _ => None,
    }
}

/// The file name of `path` when it is `<session>/outputs/<name>`.
///
/// Matched on the last three components rather than the store's root, because
/// the root may be spelled differently from one run to the next (a symlinked
/// home), and a path that ends anywhere else is not a file this store saved.
fn spill_file<'a>(path: &'a str, session: &SessionId) -> Option<&'a str> {
    let path = Path::new(path);
    let outputs = path.parent()?;
    let owner = outputs.parent()?;
    (outputs.file_name()? == OUTPUTS_DIR && owner.file_name()? == session.as_str())
        .then(|| path.file_name()?.to_str())
        .flatten()
}

/// Copy a session-owned file into another session, owner-only and never over an
/// existing file, without following a symlink at either end.
fn copy_private(from: &Path, to: &Path, sync: SyncMode) -> Result<(), StoreError> {
    let mut read = OpenOptions::new();
    read.read(true);
    let mut source = open_private(from, &mut read).map_err(|error| StoreError::io(from, error))?;
    let mut write = OpenOptions::new();
    write.write(true).create_new(true);
    let mut target = open_private(to, &mut write).map_err(|error| StoreError::io(to, error))?;
    io::copy(&mut source, &mut target).map_err(|error| StoreError::io(to, error))?;
    durable::sync_all(&target, sync).map_err(|error| StoreError::io(to, error))
}

/// Make a directory's entries durable: a file that was synced is only reachable
/// after a crash once the name it is under is on disk as well.
fn sync_dir(path: &Path, sync: SyncMode) -> Result<(), StoreError> {
    durable::sync_dir(path, sync).map_err(|error| StoreError::io(path, error))
}

/// Put a fork's index and log in its directory, the log last.
///
/// The log is what makes the directory a session, and [`Discard`] takes back a
/// directory with none, so every step that can fail comes before it: a failed
/// index write leaves nothing a listing shows and nothing a retry would make a
/// second fork of. The directory is synced after the log is renamed into place.
fn publish_fork(
    dir: &Path,
    meta: &SessionMeta,
    records: &[LogRecord<'_>],
    sync: SyncMode,
) -> Result<(), StoreError> {
    write_meta(dir, meta, sync)?;
    write_log(dir, records, sync)?;
    sync_dir(dir, sync)
}

/// One record when a fork publishes its log: an event it rewrote, serialized
/// canonically, or the source line bytes it left untouched.
enum LogRecord<'a> {
    Event(&'a Event),
    Raw(&'a [u8]),
}

/// Write a whole log at once: synced to a file beside it, then renamed into
/// place, so a crash leaves either no log or all of it. A log cut short would be
/// read as a torn tail and silently repaired into a shorter fork.
fn write_log(dir: &Path, records: &[LogRecord<'_>], sync: SyncMode) -> Result<(), StoreError> {
    let path = dir.join(EVENTS_FILE);
    let mut bytes = Vec::new();
    for record in records {
        match record {
            LogRecord::Event(event) => {
                serde_json::to_writer(&mut bytes, event).map_err(|error| StoreError::Corrupt {
                    path: path.clone(),
                    reason: error.to_string(),
                })?;
            }
            LogRecord::Raw(line) => bytes.extend_from_slice(line),
        }
        bytes.push(b'\n');
    }
    durable::atomic_write(&path, &bytes, sync).map_err(|error| StoreError::io(&path, error))
}

#[cfg(test)]
mod tests;
