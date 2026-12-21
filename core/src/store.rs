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
    BlobRef, ChildKind, ContentPart, EVENT_SCHEMA_VERSION, Event, EventPayload, Forked, ForkedFrom,
    MIN_EVENT_SCHEMA_VERSION, SessionId, SessionMeta, SessionStatus, TurnReason,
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
        let meta = SessionMeta {
            id: id.clone(),
            cwd: new.cwd,
            title: None,
            created_at: now.clone(),
            updated_at: now,
            model: new.model,
            provider: new.provider,
            api: new.api,
            parent_id: parent.as_ref().map(|(id, _)| id.clone()),
            depth: parent.map_or(0, |(_, depth)| depth),
            forked_from: None,
            status: SessionStatus::Idle,
            servo_version: new.servo_version,
        };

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
            EventPayload::SessionRenamed {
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
            .and_then(|first| serde_json::from_slice::<Event>(first).ok())
            .and_then(|event| match event.payload {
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
            let Ok(event) = serde_json::from_slice::<Event>(line) else {
                continue;
            };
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
                output_path: Some(path),
                output_inline,
                ..
            }
            | EventPayload::ShellFinished {
                output_path: Some(path),
                output_inline,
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

        let from = ForkedFrom {
            session_id: source.clone(),
            turn: cut.turn,
            seq: kept.last().and_then(|event| event.seq).unwrap_or_default(),
        };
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
                    output_path: Some(path),
                    ..
                }
                | EventPayload::ShellFinished {
                    output_path: Some(path),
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
                EventPayload::QuestionResolved {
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
    let mut meta = SessionMeta {
        id: id.clone(),
        cwd: String::new(),
        title: None,
        created_at: String::new(),
        updated_at: String::new(),
        model: String::new(),
        provider: String::new(),
        api: String::new(),
        parent_id: None,
        depth: 0,
        forked_from: None,
        status: SessionStatus::Idle,
        servo_version: String::new(),
    };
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

    let mut events = Vec::new();
    let mut lines = Vec::new();
    let mut good = 0;
    for (index, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let Some(text) = line.strip_suffix(b"\n") else {
            // No newline: the write was cut off mid-line.
            break;
        };
        gate_schema_line(&path, text, index + 1)?;
        match serde_json::from_slice::<Event>(text) {
            Ok(event) => {
                let expected = events.len() as u64 + 1;
                match event.seq {
                    Some(seq) if seq == expected => {}
                    Some(seq) => {
                        return Err(StoreError::Corrupt {
                            path,
                            reason: format!(
                                "line {}: seq {seq} follows {}, expected {expected}",
                                index + 1,
                                expected - 1
                            ),
                        });
                    }
                    None => {
                        return Err(StoreError::Corrupt {
                            path,
                            reason: format!("line {}: committed record has no seq", index + 1),
                        });
                    }
                }
                events.push(event);
                if keep_lines {
                    lines.push(text.to_vec());
                }
                good += line.len();
            }
            Err(error) => {
                return Err(StoreError::Corrupt {
                    path,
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
        let Ok(event) = serde_json::from_slice::<Event>(line) else {
            continue;
        };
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
            output_path: Some(path),
            ..
        }
        | EventPayload::ShellFinished {
            output_path: Some(path),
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
mod tests {
    use std::io::Write as _;

    use servo_agent_sdk::{CallId, ContentPart, MsgId};

    use super::*;
    use crate::events::DiscardEvents;
    use crate::title::TITLE_CHARS;

    fn store() -> (tempfile::TempDir, SessionStore) {
        let home = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(home.path());
        (home, store)
    }

    /// A session directory with no handle on it: what a process killed before
    /// its first turn leaves behind, and what `create` no longer leaves — a
    /// handle that commits nothing takes its directory with it when it closes.
    fn leftover(store: &SessionStore) -> (SessionId, PathBuf) {
        let id = crate::id::new_session_id();
        let dir = store.dir(&id).expect("a session path");
        fs::create_dir_all(&dir).expect("a session directory");
        (id, dir)
    }

    fn new_session(cwd: &str) -> NewSession {
        NewSession {
            cwd: cwd.to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat_completions".to_owned(),
            servo_version: "0.0.0".to_owned(),
        }
    }

    fn created(id: &SessionId, cwd: &str) -> Event {
        spawned(id, cwd, None, 0)
    }

    fn spawned(id: &SessionId, cwd: &str, parent: Option<&SessionId>, depth: u8) -> Event {
        Event::committed(
            1,
            "2026-12-09T10:00:00.000Z",
            EventPayload::SessionCreated {
                schema_version: 1,
                session_id: id.clone(),
                parent_id: parent.cloned(),
                depth,
                cwd: cwd.to_owned(),
                model: "m".to_owned(),
                provider: "p".to_owned(),
                api: "chat_completions".to_owned(),
                executor: "none".to_owned(),
                servo_version: "0.0.0".to_owned(),
                plugins: Vec::new(),
                system_prompt_sha256: servo_agent_sdk::Sha256Hex::new("abc"),
                system_prompt_blob: BlobRef::new("sha256:abc"),
                reasoning_effort: None,
                forked_from: None,
            },
        )
    }

    fn user(seq: u64, text: &str) -> Event {
        user_at(seq, "2026-12-09T10:00:01.000Z", text)
    }

    fn user_at(seq: u64, at: &str, text: &str) -> Event {
        Event::committed(
            seq,
            at,
            EventPayload::UserMessage {
                msg_id: MsgId::from(format!("msg_{seq}")),
                content: vec![ContentPart::Text {
                    text: text.to_owned(),
                }],
                steered: false,
            },
        )
    }

    fn append(dir: &Path, lines: &[u8]) {
        let path = dir.join(EVENTS_FILE);
        let mut file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&path)
            .expect("open log");
        file.write_all(lines).expect("write log");
    }

    fn jsonl(events: &[Event]) -> Vec<u8> {
        let mut out = Vec::new();
        for event in events {
            out.extend_from_slice(serde_json::to_string(event).expect("encode").as_bytes());
            out.push(b'\n');
        }
        out
    }

    fn child_spawned(seq: u64, child: &SessionId, kind: servo_agent_sdk::ChildKind) -> Event {
        Event::committed(
            seq,
            "2026-12-09T10:00:02.000Z",
            EventPayload::ChildSpawned {
                child_id: child.clone(),
                kind,
                spec: serde_json::json!({"task": "look around"}),
            },
        )
    }

    fn named(name: &str) -> SessionId {
        SessionId::from(name.to_owned())
    }

    /// The parent's log is the only place the link to a child is written down, so
    /// a resume that has to settle what the child left running reads it from here,
    /// in the order the children were started.
    #[test]
    fn a_session_names_the_children_it_started_in_the_order_it_started_them() {
        use servo_agent_sdk::ChildKind::Child;
        let (_home, store) = store();
        let (id, dir) = leftover(&store);
        append(
            &dir,
            &jsonl(&[
                created(&id, "/work"),
                child_spawned(2, &named("child_b"), Child),
                user(3, "carry on"),
                child_spawned(4, &named("child_a"), Child),
            ]),
        );

        assert_eq!(
            store.children_of(&id).expect("the log reads"),
            [named("child_b"), named("child_a")]
        );
    }

    /// A fork is an independent session seeded from a transcript, not work the
    /// parent is waiting on, so no resume of the parent settles it.
    #[test]
    fn a_fork_is_not_one_of_the_children() {
        use servo_agent_sdk::ChildKind::{Child, Fork};
        let (_home, store) = store();
        let (id, dir) = leftover(&store);
        append(
            &dir,
            &jsonl(&[
                created(&id, "/work"),
                child_spawned(2, &named("forked"), Fork),
                child_spawned(3, &named("child_a"), Child),
            ]),
        );

        assert_eq!(
            store.children_of(&id).expect("the log reads"),
            [named("child_a")]
        );
    }

    /// A user fork copies its source's log, `child.spawned` records included, and
    /// they stay history: the sessions they name belong to the source, so they are
    /// the source's to settle. A fork that claimed them would stop what the
    /// source's children left running and write the verdict into a log that was
    /// never waiting on them.
    #[test]
    fn a_fork_does_not_claim_the_children_its_source_started() {
        use servo_agent_sdk::ChildKind::Child;
        let (_home, store) = store();
        let (source, dir) = forkable(&store);
        append(&dir, &jsonl(&[child_spawned(11, &named("child_a"), Child)]));
        let forked = store.fork(&source, None).expect("a fork of the whole log");

        assert_eq!(
            store.children_of(&source).expect("the source's log reads"),
            [named("child_a")]
        );
        assert_eq!(
            store.children_of(&forked.id).expect("the fork's log reads"),
            []
        );
    }

    /// What the fork spawns after the cut is its own: the cut is where its history
    /// ends, not where its children stop counting.
    #[test]
    fn a_fork_names_the_children_it_started_itself() {
        use servo_agent_sdk::ChildKind::Child;
        let (_home, store) = store();
        let (source, dir) = forkable(&store);
        append(&dir, &jsonl(&[child_spawned(11, &named("child_a"), Child)]));
        let forked = store.fork(&source, None).expect("a fork of the whole log");
        let own = store.dir(&forked.id).expect("the fork's directory");
        append(&own, &jsonl(&[child_spawned(12, &named("child_b"), Child)]));

        assert_eq!(
            store.children_of(&forked.id).expect("the fork's log reads"),
            [named("child_b")]
        );
    }

    /// A log whose first record will not read cannot say it was a fork, and
    /// leaving a running child unsettled costs more than looking at one twice, so
    /// it keeps naming every child it can read.
    #[test]
    fn a_log_whose_first_record_will_not_read_names_every_child() {
        use servo_agent_sdk::ChildKind::Child;
        let (_home, store) = store();
        let (id, dir) = leftover(&store);
        append(&dir, b"not json at all\n");
        append(&dir, &jsonl(&[child_spawned(2, &named("child_a"), Child)]));

        assert_eq!(
            store.children_of(&id).expect("the log reads"),
            [named("child_a")]
        );
    }

    /// A hand-edited or doubly written log can name one child twice, and a child
    /// settled twice would be locked twice by the same process.
    #[test]
    fn a_child_named_twice_is_listed_once() {
        use servo_agent_sdk::ChildKind::Child;
        let (_home, store) = store();
        let (id, dir) = leftover(&store);
        append(
            &dir,
            &jsonl(&[
                created(&id, "/work"),
                child_spawned(2, &named("child_a"), Child),
                child_spawned(3, &named("child_b"), Child),
                child_spawned(4, &named("child_a"), Child),
            ]),
        );

        assert_eq!(
            store.children_of(&id).expect("the log reads"),
            [named("child_a"), named("child_b")]
        );
    }

    /// The session a crash killed is the one whose log ends in a half-written
    /// line, and its children are exactly what a resume has to find.
    #[test]
    fn a_torn_last_line_does_not_hide_the_children_before_it() {
        use servo_agent_sdk::ChildKind::Child;
        let (_home, store) = store();
        let (id, dir) = leftover(&store);
        append(
            &dir,
            &jsonl(&[
                created(&id, "/work"),
                child_spawned(2, &named("child_a"), Child),
            ]),
        );
        append(
            &dir,
            b"{\"seq\":3,\"type\":\"child.spawned\",\"child_id\":\"child_b",
        );

        assert_eq!(
            store.children_of(&id).expect("the log reads"),
            [named("child_a")]
        );
    }

    /// A complete line that does not parse fails an `open`, but it says nothing
    /// about the children around it, which may be the ones still running.
    #[test]
    fn a_corrupt_line_does_not_hide_the_children_after_it() {
        use servo_agent_sdk::ChildKind::Child;
        let (_home, store) = store();
        let (id, dir) = leftover(&store);
        append(&dir, &jsonl(&[created(&id, "/work")]));
        append(
            &dir,
            b"{\"seq\":2,\"type\":\"user.message\"}\nnot json at all\n",
        );
        append(&dir, &jsonl(&[child_spawned(5, &named("child_a"), Child)]));

        assert_eq!(
            store.children_of(&id).expect("the log reads"),
            [named("child_a")]
        );
    }

    /// A session that never wrote a log started nothing, which is an answer and
    /// not a failure.
    #[test]
    fn a_session_with_no_log_has_no_children() {
        let (_home, store) = store();
        let (id, _dir) = leftover(&store);

        assert_eq!(store.children_of(&id).expect("no log is no children"), []);
    }

    /// An id that is not a plain directory name names nothing the store may
    /// read, the same as it does everywhere else.
    #[test]
    fn an_id_that_is_not_a_plain_name_has_no_children_to_read() {
        let (_home, store) = store();

        assert!(matches!(
            store.children_of(&named("../elsewhere")),
            Err(StoreError::InvalidId(_))
        ));
    }

    /// A log that exists and cannot be read is not the same as no log: saying
    /// there were no children would let a resume skip work it could not see.
    #[test]
    fn a_log_that_cannot_be_read_is_an_error_and_not_no_children() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);
        fs::create_dir(dir.join(EVENTS_FILE)).expect("a log that is a directory");

        assert!(matches!(store.children_of(&id), Err(StoreError::Io { .. })));
    }

    /// A resume that holds only a directory still has to say which session it is
    /// about to read the children of.
    #[test]
    fn a_locked_directory_says_which_session_it_holds() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        let locked = store.lock_only(&id).expect("the lock");

        assert_eq!(locked.id(), &id);
        assert_eq!(locked.dir(), dir.as_path());
    }

    #[test]
    fn a_prefix_names_the_one_session_it_starts() {
        let (_home, store) = store();
        let (id, _dir) = leftover(&store);
        let prefix = &id.as_str()[..8];
        assert_eq!(store.resolve(prefix).expect("one match"), id);
    }

    #[test]
    fn a_prefix_that_names_two_sessions_is_refused() {
        let (_home, store) = store();
        fs::create_dir_all(store.root()).expect("a store root");
        for name in ["01A-first", "01A-second"] {
            fs::create_dir(store.root().join(name)).expect("a session directory");
        }
        assert!(
            matches!(store.resolve("01A"), Err(StoreError::Ambiguous { .. })),
            "an ambiguous prefix names no session"
        );
        assert!(matches!(store.resolve("01B"), Err(StoreError::NotFound(_))));
    }

    #[test]
    fn an_unstarted_session_is_neither_listed_nor_resumable() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();

        // Nothing is published until the session commits `session.created`: a
        // crash or a failed provider here must not leave an empty session that
        // a flag-free resume would pick over the real latest one.
        assert!(!dir.join(META_FILE).exists());
        assert!(!dir.join(EVENTS_FILE).exists());
        assert!(store.list(None).expect("list").entries.is_empty());
        assert!(matches!(
            store.latest_in("/work"),
            Err(StoreError::NothingToResume { .. })
        ));

        // Closing it leaves nothing behind: no directory to list, nothing to
        // resume, and no debris for `session ls` to explain away later.
        drop(open);
        assert!(!dir.exists());
        assert!(matches!(store.open(&id), Err(StoreError::NotFound(_))));

        // A directory a killed process left with no log at all is the same
        // thing, and resume says so instead of reporting it as missing.
        let (id, dir) = leftover(&store);
        match store.open(&id) {
            Err(StoreError::NotInitialized(not_initialized)) => assert_eq!(not_initialized, id),
            other => panic!("expected NotInitialized, got {other:?}"),
        }
        assert!(store.list(None).expect("list").entries.is_empty());
        assert!(!dir.join(META_FILE).exists());
    }

    /// A session a resume opened and could not read is one to recover, not one
    /// to delete: the log is what is missing, and the blobs and captured outputs
    /// beside it are still there to be found.
    #[test]
    fn a_session_a_resume_opened_survives_a_log_that_will_not_read() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        drop(events);
        drop(open);

        // What a capture leaves: the log is gone, what it referred to is not.
        let kept = dir.join("captured.txt");
        fs::write(&kept, b"the output").expect("a captured file");
        fs::remove_file(dir.join(EVENTS_FILE)).expect("lose the log");

        // The index is enough to describe the session, so this handle comes back
        // with the directory already there — the one a discard must not take.
        let session = store
            .open_locked(&id)
            .expect("the cached index describes the session");
        assert_eq!(session.dir(), dir.as_path());
        drop(session);
        assert!(kept.exists(), "an existing session kept its files");

        // The scan is where the missing log surfaces, and the handle that found
        // it takes nothing with it either.
        let locked = store.lock_only(&id).expect("the lock comes back");
        let scanned = locked.into_session().and_then(OpenSession::scan);
        assert!(
            matches!(scanned, Err(StoreError::NotInitialized(_))),
            "{scanned:?}"
        );
        assert!(kept.exists(), "the failure took no directory");
    }

    #[test]
    fn a_created_session_is_readable_once_its_created_event_is_logged() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");

        // The first committed event is what makes the session discoverable.
        let listed = store.list(None).expect("list");
        assert_eq!(listed.entries.len(), 1);
        assert_eq!(listed.entries[0].id, id);
        assert_eq!(store.latest_in("/work").expect("latest").0, id);

        drop(events);
        drop(open);
        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.meta().cwd, "/work");
        assert_eq!(reopened.meta().model, "m");
        assert_eq!(reopened.events().len(), 1);
        assert_eq!(reopened.dropped_bytes(), 0);
    }

    #[test]
    fn a_missing_session_is_not_found() {
        let (_home, store) = store();
        match store.open(&SessionId::from("nope")) {
            Err(StoreError::NotFound(id)) => assert_eq!(id.as_str(), "nope"),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[test]
    fn a_second_writer_is_told_who_has_the_session() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");

        match store.open(&id) {
            Err(StoreError::SessionLocked { pid, .. }) => {
                assert_eq!(pid, Some(std::process::id()));
            }
            other => panic!("expected Locked, got {other:?}"),
        }
        // The sink still appends, so it holds the lock: releasing every other
        // handle is not enough for a second process to open the log.
        drop(open);
        assert!(matches!(
            store.open(&id),
            Err(StoreError::SessionLocked { .. })
        ));
        // The lock is not sticky: closing the sink frees it.
        drop(events);
        store.open(&id).expect("open after release");
    }

    #[test]
    fn the_holder_of_an_open_session_is_named_and_a_closed_one_has_none() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        assert_eq!(store.holder(&id).expect("probe"), Some(std::process::id()));
        // The probe takes nothing, so a second probe answers the same.
        assert_eq!(store.holder(&id).expect("probe"), Some(std::process::id()));
        drop(open);
        drop(events);
        assert_eq!(store.holder(&id).expect("probe"), None);
        // Nor does a probe of a free session leave it locked behind itself.
        store.open(&id).expect("open after probe");
    }

    #[test]
    fn releasing_a_session_clears_the_pid_from_its_lock() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        let dir = store.dir(&id).expect("dir");
        let lock = dir.join(LOCK_FILE);
        assert_eq!(
            fs::read_to_string(&lock).expect("pid while held").trim(),
            std::process::id().to_string()
        );

        drop(open);
        drop(events);
        assert_eq!(fs::read_to_string(&lock).expect("cleared lock"), "");
        assert_eq!(store.holder(&id).expect("probe"), None);

        // A pid left behind by a crash is replaced while the next holder owns
        // the lock and cleared again when that holder lets it go.
        fs::write(&lock, "999999").expect("stale pid");
        let reopened = Arc::new(store.open(&id).expect("open"));
        assert_eq!(store.holder(&id).expect("probe"), Some(std::process::id()));
        drop(reopened);
        assert_eq!(fs::read_to_string(&lock).expect("cleared lock"), "");
    }

    #[test]
    fn the_holder_of_a_session_that_does_not_exist_is_an_error() {
        let (_home, store) = store();
        match store.holder(&SessionId::from("nope")) {
            Err(StoreError::NotFound(id)) => assert_eq!(id.as_str(), "nope"),
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[test]
    fn a_session_whose_lock_file_is_gone_has_no_holder() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        let dir = store.dir(&id).expect("dir");
        drop(open);
        drop(events);
        std::fs::remove_file(dir.join(LOCK_FILE)).expect("remove lock");
        assert_eq!(store.holder(&id).expect("probe"), None);
    }

    #[test]
    fn an_id_that_is_not_a_plain_name_is_rejected() {
        let (home, store) = store();
        // A directory the store must not touch, reachable through `..`.
        let outside = home.path().join("outside");
        fs::create_dir_all(&outside).expect("outside dir");
        fs::write(outside.join(EVENTS_FILE), b"precious\n").expect("outside log");

        let absolute = outside.display().to_string();
        for id in ["", ".", "..", "../outside", &absolute, "a/b"] {
            match store.open(&SessionId::from(id)) {
                Err(StoreError::InvalidId(rejected)) => assert_eq!(rejected.as_str(), id),
                other => panic!("expected InvalidId for {id:?}, got {other:?}"),
            }
        }
        // Rejected before the filesystem was touched.
        assert_eq!(
            fs::read(outside.join(EVENTS_FILE)).expect("outside log"),
            b"precious\n"
        );
        assert!(!outside.join(META_FILE).exists());
        assert!(!store.root().join("outside").exists());
    }

    #[test]
    fn a_torn_final_line_is_dropped_and_counted() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        let good = jsonl(&[created(&id, "/work"), user(2, "hello")]);
        let torn = br#"{"seq":3,"ts":"2026-12-09T10:00:02.000Z","type":"user.mess"#;
        append(&dir, &good);
        append(&dir, torn);

        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.events().len(), 2);
        assert_eq!(reopened.dropped_bytes(), torn.len() as u64);
        drop(reopened);

        // The torn bytes are gone from the file, not merely ignored.
        let log = fs::read_to_string(dir.join(EVENTS_FILE)).expect("read log");
        assert_eq!(log.len(), good.len());
    }

    #[test]
    fn a_truncated_tail_is_recorded_in_the_session_directory() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        let good = jsonl(&[created(&id, "/work")]);
        let torn = br#"{"seq":2,"ts":"2026-12-09T10:00:01.000Z","type":"user.mess"#;
        append(&dir, &good);
        append(&dir, torn);
        assert!(!dir.join(DROPPED_FILE).exists());

        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.dropped_bytes(), torn.len() as u64);
        // The tail is truncated away, so the record keeps the cost and drops
        // the identity: a second tear at the same offset has to count again.
        let recorded = fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar");
        assert_eq!(recorded, format!("{}\n", torn.len()));
        drop(reopened);

        // The warning outlives the process that made it: an open that drops
        // nothing new still reports what the log has lost.
        let again = Arc::new(store.open(&id).expect("open"));
        assert_eq!(again.dropped_bytes(), torn.len() as u64);

        // The count goes away once the resume that reports it is in the log.
        let events = again.sink(Arc::new(DiscardEvents));
        events
            .write(Event::committed(
                2,
                "2026-12-09T10:00:02.000Z",
                EventPayload::SessionResumed {
                    schema_version: servo_agent_sdk::EVENT_SCHEMA_VERSION,
                    recovered_events: 1,
                    dropped_bytes: torn.len() as u64,
                    servo_version: "0.0.0".to_owned(),
                    system_prompt_sha256: servo_agent_sdk::Sha256Hex::new("abc"),
                    system_prompt_blob: BlobRef::new("sha256:abc"),
                    model: None,
                    provider: None,
                    reasoning_effort: None,
                },
            ))
            .expect("write");
        assert!(!dir.join(DROPPED_FILE).exists());
        drop(events);
        drop(again);

        let third = store.open(&id).expect("open");
        assert_eq!(third.dropped_bytes(), 0);
    }

    #[test]
    fn drops_from_two_opens_add_up_without_double_counting() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        let good = jsonl(&[created(&id, "/work")]);
        append(&dir, &good);
        let first = br#"{"seq":2,"ts":"2026-12-09T10:00:01.000Z","type":"user.mess"#;
        append(&dir, first);
        let opened = store.open(&id).expect("open");
        assert_eq!(opened.dropped_bytes(), first.len() as u64);
        // A process that dies here leaves the first count behind.
        drop(opened);

        let second = br#"{"seq":3,"ts":"2026-12-09T10:00:02.000Z","type":"turn.st"#;
        append(&dir, second);
        let reopened = store.open(&id).expect("open");
        let total = (first.len() + second.len()) as u64;
        assert_eq!(reopened.dropped_bytes(), total);
        assert_eq!(
            fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar"),
            format!("{total}\n")
        );
        drop(reopened);

        // Reopening adds nothing, so it reports the same total rather than the
        // sidecar plus what it dropped again.
        let last = store.open(&id).expect("open");
        assert_eq!(last.dropped_bytes(), total);
    }

    #[test]
    fn a_truncated_tail_leaves_a_total_and_no_identity_behind() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        let good = jsonl(&[created(&id, "/work")]);
        let torn = br#"{"seq":2,"ts":"2026-12-09T10:00:01.000Z","type":"user.mess"#;
        append(&dir, &good);
        append(&dir, torn);

        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.dropped_bytes(), torn.len() as u64);
        // The truncated log still explains what it cost, but the record no
        // longer names a tail: this one is gone from the file, and an identity
        // left naming it would swallow the next tear of the same size.
        let recorded = fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar");
        assert_eq!(recorded, format!("{}\n", torn.len()));
        assert_eq!(
            fs::metadata(dir.join(EVENTS_FILE)).expect("stat").len(),
            good.len() as u64
        );
        drop(reopened);

        // The tail is gone, so this scan drops nothing, yet it still reports
        // what the truncation cost.
        let again = store.open(&id).expect("open");
        assert_eq!(again.dropped_bytes(), torn.len() as u64);
    }

    #[test]
    fn a_scan_retried_after_its_record_does_not_count_the_same_tail_twice() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        let good = jsonl(&[created(&id, "/work")]);
        let torn = br#"{"seq":2,"ts":"2026-12-09T10:00:01.000Z","type":"user.mess"#;
        append(&dir, &good);
        append(&dir, torn);

        // What a scan writes before truncating, left behind by a process that
        // died before it could truncate.
        write_dropped(
            &dir,
            DroppedRecord {
                tail_at: Some(good.len() as u64),
                tail_len: torn.len() as u64,
                total: torn.len() as u64,
            },
            SyncMode::Data,
        )
        .expect("record the tail");

        // The tail is still there, but the record already accounts for it.
        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.dropped_bytes(), torn.len() as u64);
        // The retry still finishes the truncation the first scan never reached.
        assert_eq!(
            fs::metadata(dir.join(EVENTS_FILE)).expect("stat").len(),
            good.len() as u64
        );
        drop(reopened);

        let again = store.open(&id).expect("open");
        assert_eq!(again.dropped_bytes(), torn.len() as u64);
        // The retried scan truncated the tail it recognised, so the record it
        // leaves no longer names it either.
        assert_eq!(
            fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar"),
            format!("{}\n", torn.len())
        );
    }

    #[test]
    fn a_second_tear_of_the_same_length_at_the_same_offset_still_counts() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        // Two different torn writes that are the same 26 bytes long: after the
        // first is truncated, the second lands at the same offset with the same
        // length, which is exactly the shape a record still naming the first
        // would mistake for it.
        let first = br#"{"seq":2,"torn":"aaaaaaaaa"#;
        let second = br#"{"seq":3,"torn":"bbbbbbbbb"#;
        assert_eq!(first.len(), 26);
        assert_eq!(second.len(), 26);

        let good = jsonl(&[created(&id, "/work")]);
        append(&dir, &good);
        append(&dir, first);
        let opened = store.open(&id).expect("open");
        assert_eq!(opened.dropped_bytes(), 26);
        drop(opened);

        assert_eq!(
            fs::metadata(dir.join(EVENTS_FILE)).expect("stat").len(),
            good.len() as u64
        );
        append(&dir, second);
        let reopened = store.open(&id).expect("open");
        // Two separate 26-byte losses, not one counted twice.
        assert_eq!(reopened.dropped_bytes(), 52);
        assert_eq!(
            fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar"),
            "52\n"
        );
    }

    #[test]
    fn a_stale_tail_identity_does_not_hide_the_tear_it_would_name() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        let good = jsonl(&[created(&id, "/work")]);
        append(&dir, &good);
        // What an earlier build, or a scan that died after truncating, can
        // leave: a record naming a tail the log no longer holds.
        write_dropped(
            &dir,
            DroppedRecord {
                tail_at: Some(good.len() as u64),
                tail_len: 26,
                total: 26,
            },
            SyncMode::Data,
        )
        .expect("stale record");

        // Nothing was dropped here, but the identity names a tail that is not
        // there, so it is cleared while the total stays.
        let opened = store.open(&id).expect("open");
        assert_eq!(opened.dropped_bytes(), 26);
        assert_eq!(
            fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar"),
            "26\n"
        );
        drop(opened);

        // A genuinely new tear of that length at that offset now counts.
        append(&dir, br#"{"seq":2,"torn":"aaaaaaaaa"#);
        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.dropped_bytes(), 52);
    }

    #[test]
    fn a_legacy_dropped_record_counts_its_own_total_and_the_tail_it_finds() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        let good = jsonl(&[created(&id, "/work")]);
        let torn = br#"{"seq":2,"ts":"2026-12-09T10:00:01.000Z","type":"user.mess"#;
        append(&dir, &good);
        append(&dir, torn);
        // A record from before the tail was named: it knows how much was lost
        // but not which tail it counted, so this scan's tail is new to it.
        fs::write(dir.join(DROPPED_FILE), "7\n").expect("legacy record");

        let total = 7 + torn.len() as u64;
        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.dropped_bytes(), total);
        // Its total is carried forward; the tail it just truncated is not named
        // any more, for the same reason a record this build writes is not.
        let recorded = fs::read_to_string(dir.join(DROPPED_FILE)).expect("sidecar");
        assert_eq!(recorded, format!("{total}\n"));
    }

    #[test]
    fn a_corrupt_dropped_record_reads_as_nothing_dropped() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        append(&dir, &jsonl(&[created(&id, "/work")]));
        fs::write(dir.join(DROPPED_FILE), "not a count\n").expect("corrupt record");
        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.dropped_bytes(), 0);
        drop(reopened);

        // The lost count costs the old total, not the tail this scan can still
        // measure for itself.
        let torn = br#"{"seq":2,"ts":"2026-12-09T10:00:01.000Z","type":"user.mess"#;
        append(&dir, torn);
        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.dropped_bytes(), torn.len() as u64);
    }

    #[test]
    fn an_parsable_prefix_at_eof_is_dropped_too() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        // A whole event with no newline: the write that finished early.
        let line = jsonl(&[created(&id, "/work")]);
        let trimmed = line.len() - 1;
        append(&dir, &line);
        append(&dir, &line[..trimmed]);

        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.events().len(), 1);
        assert_eq!(reopened.dropped_bytes(), trimmed as u64);
    }

    #[test]
    fn duplicate_or_missing_sequence_numbers_are_corrupt() {
        let (_home, store) = store();
        for (label, events, expected) in [
            (
                "duplicate",
                vec![
                    created(&SessionId::from("dup"), "/work"),
                    user(2, "one"),
                    user(2, "two"),
                ],
                "line 3: seq 2 follows 2, expected 3",
            ),
            (
                "gap",
                vec![
                    created(&SessionId::from("gap"), "/work"),
                    user(3, "skipped"),
                ],
                "line 2: seq 3 follows 1, expected 2",
            ),
        ] {
            let id = SessionId::from(label);
            let dir = store.dir(&id).expect("a session path");
            fs::create_dir_all(&dir).expect("session dir");
            append(&dir, &jsonl(&events));
            match store.open(&id) {
                Err(StoreError::Corrupt { reason, .. }) => assert_eq!(reason, expected, "{label}"),
                other => panic!("expected Corrupt for {label}, got {other:?}"),
            }
        }

        let id = SessionId::from("missing");
        let dir = store.dir(&id).expect("a session path");
        fs::create_dir_all(&dir).expect("session dir");
        let mut missing = serde_json::to_value(created(&id, "/work")).expect("event");
        missing.as_object_mut().expect("object").remove("seq");
        let mut log = serde_json::to_vec(&missing).expect("encode");
        log.push(b'\n');
        append(&dir, &log);
        match store.open(&id) {
            Err(StoreError::Corrupt { reason, .. }) => {
                assert_eq!(reason, "line 1: committed record has no seq");
            }
            other => panic!("expected Corrupt for missing seq, got {other:?}"),
        }
    }

    #[test]
    fn a_log_cut_at_any_byte_keeps_only_the_whole_events_before_it() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        let events = [created(&id, "/work"), user(2, "hello"), user(3, "again")];
        let log = jsonl(&events);
        // Where each event's line ends, so a byte offset maps to a count.
        let mut ends = Vec::new();
        let mut at = 0;
        for event in &events {
            at += serde_json::to_string(event).expect("encode").len() + 1;
            ends.push(at);
        }

        // Every cut a crash could leave behind, not a sample of them.
        for cut in 0..=log.len() {
            let path = dir.join(EVENTS_FILE);
            fs::write(&path, &log[..cut]).expect("write the cut log");

            let (read, dropped) = truncate(&dir, read_log(&dir).expect("read")).expect("scan");
            let whole = ends.iter().filter(|end| **end <= cut).count();
            let kept = if whole == 0 { 0 } else { ends[whole - 1] };
            assert_eq!(read.len(), whole, "cut at {cut}");
            assert_eq!(dropped as usize, cut - kept, "cut at {cut}");
            // The torn tail is gone from the file, so the next reader agrees.
            let len = fs::metadata(&path).expect("stat the log").len() as usize;
            assert_eq!(len, kept, "cut at {cut}");
        }
    }

    #[test]
    fn a_listing_leaves_a_torn_log_alone() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        // A session whose log ends mid-line, which is what a listing sees when
        // a process died before its first index write. It holds no lock, so the
        // writer may still be there; dropping the tail is the lock holder's job.
        let torn = jsonl(&[created(&id, "/work"), user(2, "hello")]);
        let cut = torn.len() - 5;
        append(&dir, &torn[..cut]);

        let listed = store.list(None).expect("list");
        assert_eq!(listed.entries.len(), 1);
        assert_eq!(listed.entries[0].cwd, "/work");
        assert!(listed.skipped.is_empty());
        assert_eq!(
            fs::metadata(dir.join(EVENTS_FILE)).expect("stat").len(),
            cut as u64
        );
        // A listing writes nothing, not even the entry it reconstructed.
        assert!(!dir.join(META_FILE).exists());

        // Opening it does repair it, and says what the repair cost: the whole
        // unparsable line, not just the bytes the crash swallowed.
        let second = serde_json::to_string(&user(2, "hello"))
            .expect("encode")
            .len()
            + 1;
        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.events().len(), 1);
        assert_eq!(reopened.dropped_bytes(), (second - 5) as u64);
    }

    #[test]
    fn a_listing_skips_a_session_it_cannot_read() {
        let (_home, store) = store();

        let (good_id, good_dir) = leftover(&store);
        append(
            &good_dir,
            &jsonl(&[created(&good_id, "/work"), user(2, "the readable one")]),
        );

        let (broken_id, broken_dir) = leftover(&store);
        // A complete line no reader understands, with no cache to read instead:
        // the one shape a listing has to read and cannot.
        append(&broken_dir, b"{\"seq\":1,\"type\":\"user.message\"}\n");

        let listed = store.list(None).expect("list");
        assert_eq!(listed.entries.len(), 1);
        assert_eq!(listed.entries[0].id, good_id);
        assert_eq!(listed.skipped.len(), 1);
        assert_eq!(listed.skipped[0].id, broken_id);
        assert!(matches!(
            listed.skipped[0].error,
            StoreError::Corrupt { .. }
        ));
        assert!(
            listed.skipped[0].to_string().contains(broken_id.as_str()),
            "{}",
            listed.skipped[0]
        );

        // The newest session `--resume` can actually continue is what it gets,
        // together with the one it had to pass over: the pair is what lets the
        // caller warn that the newest session may have been bypassed.
        let (latest, bypassed) = store.latest_in("/work").expect("latest");
        assert_eq!(latest, good_id);
        assert_eq!(bypassed.len(), 1);
        assert_eq!(bypassed[0].id, broken_id);
        assert!(matches!(bypassed[0].error, StoreError::Corrupt { .. }));

        // Opening the broken one is still a hard error, not a silent skip.
        assert!(matches!(
            store.open(&broken_id),
            Err(StoreError::Corrupt { .. })
        ));
    }

    /// The checked-in v0.9.0 log still opens, rebuilds the same metadata, and
    /// forks with every untouched record copied byte-for-byte.
    #[test]
    fn a_golden_log_from_a_shipped_release_reads_and_forks() {
        let (_home, store) = store();
        let (id, _dir) = golden_session(&store);
        let opened = store.open(&id).expect("open the golden log");
        assert_eq!(opened.meta().cwd, "/work");
        assert_eq!(opened.meta().title.as_deref(), Some("Golden log"));
        assert_eq!(opened.meta().status, SessionStatus::Idle);
        assert_eq!(opened.events().len(), 7);

        let forked = store.fork(&id, None).expect("fork the golden log");
        let fork_dir = store.dir(&forked.id).expect("fork path");
        let source_lines: Vec<&[u8]> = GOLDEN_V0_9_0.split_inclusive(|b| *b == b'\n').collect();
        let fork_log = fs::read(fork_dir.join(EVENTS_FILE)).expect("fork log");
        let fork_records: Vec<&[u8]> = fork_log.split_inclusive(|b| *b == b'\n').collect();
        assert_eq!(fork_records.len(), source_lines.len());
        assert_ne!(
            fork_records[0], source_lines[0],
            "only session.created is rewritten"
        );
        assert_eq!(
            &fork_records[1..],
            &source_lines[1..],
            "untouched records stay verbatim"
        );
        assert_eq!(
            fork_log[fork_records[0].len()..].to_vec(),
            GOLDEN_V0_9_0[source_lines[0].len()..].to_vec()
        );
        let fork_meta = store.open(&forked.id).expect("open fork").meta().clone();
        assert_eq!(fork_meta.forked_from.as_ref(), Some(&forked.from));
        assert_eq!(forked.from.turn, 1);
        assert_eq!(forked.from.seq, 7);
        assert_eq!(forked.from.session_id, id);
        assert!(
            fork_dir.join(BLOBS_DIR).join("a".repeat(64)).is_file(),
            "the blob the copied header cites is in the fork"
        );
    }

    /// A future additive event is unknown to this build: it stays readable,
    /// does not break metadata, and a fork copies its exact bytes rather than
    /// re-serializing fields this build does not model.
    #[test]
    fn a_fork_preserves_an_unknown_future_event_verbatim() {
        let (_home, store) = store();
        let (id, dir) = golden_session(&store);
        let unknown = br#"{"seq": 8, "ts": "2026-09-01T10:00:07.000Z", "type": "future.widget", "detail": {"z": 1, "a": [true, null]}, "kept": "yes"}"#;
        append(&dir, unknown);
        append(&dir, b"\n");

        let read = read_log(&dir).expect("read unknown event");
        let EventPayload::Unknown { r#type, raw } = &read.events[7].payload else {
            panic!("expected Unknown, got {:?}", read.events[7].payload);
        };
        assert_eq!(r#type, "future.widget");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(raw.get()).expect("raw payload"),
            serde_json::json!({
                "type": "future.widget",
                "detail": {"z": 1, "a": [true, null]},
                "kept": "yes",
            })
        );

        let opened = store.open(&id).expect("open with unknown event");
        assert_eq!(opened.events().len(), 8);
        assert_eq!(opened.meta().title.as_deref(), Some("Golden log"));
        let forked = store.fork(&id, None).expect("fork with unknown event");
        let fork_log = fs::read(store.dir(&forked.id).expect("fork path").join(EVENTS_FILE))
            .expect("fork log");
        let mut expected_tail = b"\n".to_vec();
        expected_tail.extend_from_slice(unknown);
        expected_tail.push(b'\n');
        assert!(
            fork_log.ends_with(&expected_tail),
            "the unknown line's whitespace, key order, and fields are copied byte-for-byte"
        );
        let fork_events = store.committed(&forked.id).expect("read fork");
        assert!(matches!(
            &fork_events.last().expect("unknown survives").payload,
            EventPayload::Unknown { r#type, .. } if r#type == "future.widget"
        ));
    }

    /// A complete newer log is refused by every whole-log reader with a clear
    /// upgrade error before its unfamiliar fields are called corruption.
    #[test]
    fn a_newer_schema_log_is_reported_as_newer() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);
        append(
            &dir,
            b"{\"seq\":1,\"ts\":\"2026-09-01T10:00:00.000Z\",\"type\":\"session.created\",\"schema_version\":2,\"servo_version\":\"9.9.9\",\"future_field\":true}\n",
        );

        let check = |error: &StoreError| {
            assert!(
                matches!(
                    error,
                    StoreError::NewerLog {
                        schema_version: 2,
                        written_by: Some(by),
                    } if by == "9.9.9"
                ),
                "{error:?}"
            );
            let text = error.to_string();
            assert!(text.contains("newer Servo"), "{text}");
            assert!(text.contains("9.9.9"), "{text}");
            assert!(text.contains("version 2"), "{text}");
        };
        check(&store.committed(&id).expect_err("committed refuses newer"));
        check(&store.open(&id).expect_err("open refuses newer"));
        check(&store.children_of(&id).expect_err("children refuses newer"));
        check(&store.fork(&id, None).expect_err("fork refuses newer"));
        let listed = store.list(None).expect("list");
        assert!(listed.entries.is_empty());
        check(&listed.skipped[0].error);
        assert!(matches!(
            listed.skipped[0].error,
            StoreError::NewerLog { .. }
        ));

        // A valid cached index does not make the newer log listable.
        let (cached_id, cached_dir) = golden_session(&store);
        let cached_meta = store.open(&cached_id).expect("golden open").meta().clone();
        write_meta(&cached_dir, &cached_meta, SyncMode::Data).expect("seed cached meta");
        fs::write(
            cached_dir.join(EVENTS_FILE),
            b"{\"seq\":1,\"ts\":\"2026-09-01T10:00:00.000Z\",\"type\":\"session.created\",\"schema_version\":2,\"servo_version\":\"9.9.9\"}\n",
        )
        .expect("newer cached log");
        let listed = store.list(None).expect("list with cache");
        assert!(
            listed.entries.is_empty(),
            "cached meta must not hide a newer log"
        );
        check(
            &listed
                .skipped
                .iter()
                .find(|skipped| skipped.id == cached_id)
                .expect("newer skipped")
                .error,
        );
    }

    /// A torn newer header has no newline and is not a record any reader
    /// recognizes yet. It stays ignored rather than becoming a version error.
    #[test]
    fn a_torn_newer_header_is_not_a_schema_error() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);
        append(
            &dir,
            b"{\"type\":\"session.created\",\"schema_version\":2,\"servo_version\":\"9.9.9\"",
        );
        assert!(store.committed(&id).expect("torn tail ignored").is_empty());
    }

    /// A version below the oldest supported one is corruption naming the line,
    /// while a malformed known record remains ordinary line corruption.
    #[test]
    fn an_unsupported_old_schema_is_corrupt() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);
        append(
            &dir,
            b"{\"type\":\"session.created\",\"schema_version\":0}\n",
        );
        match store.committed(&id).expect_err("unsupported old log") {
            StoreError::Corrupt { reason, .. } => {
                assert!(reason.contains("line 1"), "{reason}");
                assert!(
                    reason.contains("unsupported event schema version 0"),
                    "{reason}"
                );
            }
            other => panic!("expected Corrupt, got {other:?}"),
        }
    }

    #[test]
    fn a_malformed_known_record_in_an_older_log_stays_corrupt() {
        let (_home, store) = store();
        let (id, dir) = golden_session(&store);
        append(&dir, b"{\"seq\":8,\"type\":\"user.message\"}\n");
        match store.committed(&id).expect_err("malformed known record") {
            StoreError::Corrupt { reason, .. } => {
                assert!(reason.contains("line 8"), "{reason}");
                assert!(reason.contains("msg_id"), "{reason}");
            }
            other => panic!("expected Corrupt, got {other:?}"),
        }
    }

    #[test]
    fn resuming_refuses_to_hide_a_session_it_cannot_read() {
        let (_home, store) = store();
        let (_broken, dir) = leftover(&store);
        append(&dir, b"{\"seq\":1,\"type\":\"user.message\"}\n");

        // Nothing readable is here, and the one candidate is the broken one:
        // say so rather than "nothing to resume".
        match store.latest_in("/work") {
            Err(StoreError::Corrupt { .. }) => {}
            other => panic!("expected Corrupt, got {other:?}"),
        }
    }

    #[test]
    fn a_session_with_no_log_is_not_reported_as_skipped() {
        let (_home, store) = store();
        let (_id, dir) = leftover(&store);

        // No log at all: a directory made before its first event.
        let listed = store.list(None).expect("list");
        assert!(listed.entries.is_empty());
        assert!(listed.skipped.is_empty(), "{:?}", listed.skipped);

        // An empty one is the same session: a crash before the first byte is
        // nothing that started, and not something to warn about either.
        append(&dir, b"");
        let listed = store.list(None).expect("list");
        assert!(listed.entries.is_empty());
        assert!(listed.skipped.is_empty(), "{:?}", listed.skipped);
    }

    #[cfg(unix)]
    #[test]
    fn a_session_whose_log_cannot_be_stated_is_reported_rather_than_hidden() {
        use std::os::unix::fs::PermissionsExt as _;

        let (_home, store) = store();

        let readable = Arc::new(store.create(new_session("/work")).expect("create"));
        let readable_id = readable.meta().id.clone();
        let events = readable.sink(Arc::new(DiscardEvents));
        events.write(created(&readable_id, "/work")).expect("write");
        drop(events);
        drop(readable);

        let hidden = Arc::new(store.create(new_session("/work")).expect("create"));
        let hidden_id = hidden.meta().id.clone();
        let hidden_dir = hidden.dir().to_path_buf();
        let hidden_log = hidden_dir.join(EVENTS_FILE);
        let events = hidden.sink(Arc::new(DiscardEvents));
        events.write(created(&hidden_id, "/work")).expect("write");
        drop(events);
        drop(hidden);

        // Without search permission on the directory, the log cannot be stat'ed
        // at all: not missing, not empty, so the session is owed a diagnostic.
        fs::set_permissions(&hidden_dir, fs::Permissions::from_mode(0o000))
            .expect("remove search permission");
        if fs::metadata(&hidden_log).is_ok() {
            // A process that ignores the mode (root) cannot stage this.
            fs::set_permissions(&hidden_dir, fs::Permissions::from_mode(0o700)).expect("restore");
            return;
        }

        let listed = store.list(None).expect("list");
        let latest = store.latest_in("/work");
        // Restore before the temp directory drops: it cannot remove a directory
        // it may not search.
        fs::set_permissions(&hidden_dir, fs::Permissions::from_mode(0o700)).expect("restore");

        assert_eq!(listed.entries.len(), 1);
        assert_eq!(listed.entries[0].id, readable_id);
        assert_eq!(listed.skipped.len(), 1);
        assert_eq!(listed.skipped[0].id, hidden_id);
        match &listed.skipped[0].error {
            StoreError::Io { path, source } => {
                assert_eq!(path, &hidden_log);
                assert_eq!(source.kind(), io::ErrorKind::PermissionDenied);
            }
            other => panic!("expected an io failure, got {other:?}"),
        }
        // The warning names the session and the file that stopped it.
        let line = listed.skipped[0].to_string();
        assert!(line.contains(hidden_id.as_str()), "{line}");
        assert!(line.contains(&hidden_log.display().to_string()), "{line}");

        // And a resume of the readable one has to say it passed this over.
        let (latest, bypassed) = latest.expect("a resume still has a session");
        assert_eq!(latest, readable_id);
        assert_eq!(bypassed.len(), 1);
        assert_eq!(bypassed[0].id, hidden_id);
    }

    #[test]
    fn a_lost_index_is_rebuilt_from_the_log() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        append(
            &dir,
            &jsonl(&[created(&id, "/work"), user(2, "first line\nsecond")]),
        );
        assert!(!dir.join(META_FILE).exists(), "no index was ever written");

        let reopened = store.open(&id).expect("open");
        let meta = reopened.meta();
        assert_eq!(meta.cwd, "/work");
        assert_eq!(meta.model, "m");
        assert_eq!(meta.title.as_deref(), Some("first line"));
        assert_eq!(meta.created_at, "2026-12-09T10:00:00.000Z");
        assert_eq!(meta.updated_at, "2026-12-09T10:00:01.000Z");
        drop(reopened);

        // Rebuilding writes the index back, so the next read does not have to.
        assert!(dir.join(META_FILE).is_file());
    }

    #[test]
    fn a_title_is_the_first_line_trimmed_and_shortened() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        let long = format!("  {}  \nmore", "x".repeat(80));
        append(&dir, &jsonl(&[created(&id, "/work"), user(2, &long)]));

        let meta = store.open(&id).expect("open").meta();
        let title = meta.title.expect("title");
        assert_eq!(title.chars().count(), TITLE_CHARS);
        assert!(title.starts_with('x'));
        assert!(title.ends_with('…'), "{title}");
    }

    #[test]
    fn listing_puts_recent_activity_first_and_filters_by_directory() {
        let (_home, store) = store();
        let (here_id, dir) = leftover(&store);

        // A second session with a cached entry that claims to be newer than
        // its log, and a first one whose entry only exists in its log: the
        // listing sorts by the logs, not by the cache, and does not stop
        // reading one because an index is there.
        let there = store.create(new_session("/there")).expect("create");
        let there_id = there.meta().id.clone();
        append(there.dir(), &jsonl(&[created(&there_id, "/there")]));
        there
            .update_meta(|meta| meta.updated_at = "2026-12-09T12:00:00.000Z".to_owned())
            .expect("update");
        drop(there);

        append(
            &dir,
            &jsonl(&[created(&here_id, "/here"), user(2, "later")]),
        );
        // The log's timestamp is what a rebuilt index uses.
        assert!(!dir.join(META_FILE).exists());

        let all = store.list(None).expect("list").entries;
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].cwd, "/here");

        let only_here = store.list(Some("/here")).expect("list").entries;
        assert_eq!(only_here.len(), 1);
        assert_eq!(only_here[0].id, here_id);
        assert_eq!(only_here[0].title.as_deref(), Some("later"));
        assert_eq!(store.latest_in("/here").expect("latest").0, here_id);
    }

    #[test]
    fn a_session_started_through_a_symlink_is_listed_where_its_directory_is() {
        let (_home, store) = store();
        let base = std::env::temp_dir().join(format!("servo-store-symlink-{}", std::process::id()));
        let real = base.join("real");
        std::fs::create_dir_all(&real).expect("a directory");
        let link = base.join("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&real, &link).expect("a symlink");
        let spelled = real.display().to_string();

        let session = Arc::new(store.create(new_session(&spelled)).expect("create"));
        let id = session.meta().id.clone();
        let events = session.sink(Arc::new(DiscardEvents));
        events.write(created(&id, &spelled)).expect("write");
        drop(events);
        drop(session);

        // The session recorded the directory it was started in; a caller in the
        // same directory through the other name is asking about the same place.
        let asked = link.display().to_string();
        let listed = store.list(Some(&asked)).expect("list").entries;
        assert_eq!(listed.len(), 1, "the listing found the session");
        assert_eq!(listed[0].id, id);
        assert_eq!(store.latest_in(&asked).expect("latest").0, id);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_resume_dates_a_session_by_its_log_not_by_a_stale_index() {
        let (_home, store) = store();

        // The session that was used last, and the index write that would have
        // said so never landed: its cache still names an hour earlier.
        let used_last = Arc::new(store.create(new_session("/work")).expect("create"));
        let used_last_id = used_last.meta().id.clone();
        let used_last_dir = used_last.dir().to_path_buf();
        let events = used_last.sink(Arc::new(DiscardEvents));
        events
            .write(created(&used_last_id, "/work"))
            .expect("write");
        events
            .write(user(2, "the one that moved on"))
            .expect("write");
        drop(events);
        used_last
            .update_meta(|meta| meta.updated_at = "2026-12-09T09:00:00.000Z".to_owned())
            .expect("stale index");
        drop(used_last);

        // A session the cache says is newer, whose log stops an event earlier.
        let listed_first = Arc::new(store.create(new_session("/work")).expect("create"));
        let listed_first_id = listed_first.meta().id.clone();
        let events = listed_first.sink(Arc::new(DiscardEvents));
        events
            .write(created(&listed_first_id, "/work"))
            .expect("write");
        drop(events);
        drop(listed_first);

        // A listing and a resume both read the log, so the stale cache cannot
        // put the wrong session first.
        let listed = store.list(Some("/work")).expect("list");
        assert_eq!(listed.entries[0].id, used_last_id);
        let (latest, skipped) = store.latest_in("/work").expect("latest");
        assert_eq!(latest, used_last_id);
        assert!(skipped.is_empty());
        // Reading wrote nothing: the stale entry is still there for the next
        // scan to repair, with its lock, instead of being rewritten here.
        assert_eq!(
            read_meta(&used_last_dir).expect("index").updated_at,
            "2026-12-09T09:00:00.000Z"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_session_whose_log_cannot_be_read_still_lets_a_resume_choose() {
        let (_home, store) = store();

        let readable = Arc::new(store.create(new_session("/work")).expect("create"));
        let readable_id = readable.meta().id.clone();
        let events = readable.sink(Arc::new(DiscardEvents));
        events.write(created(&readable_id, "/work")).expect("write");
        drop(events);
        drop(readable);

        // Something that is not a log where the log should be: opening it fails
        // for every process, so this session's time has to come from its index.
        let unreadable = store.create(new_session("/work")).expect("create");
        let unreadable_id = unreadable.meta().id.clone();
        let dir = unreadable.dir().to_path_buf();
        unreadable
            .update_meta(|meta| meta.updated_at = "2026-12-09T11:00:00.000Z".to_owned())
            .expect("index");
        // Planted while the handle is open, because a handle that closes on a
        // directory with no committed event takes the directory with it.
        fs::create_dir(dir.join(EVENTS_FILE)).expect("a directory in the log's place");
        drop(unreadable);
        assert!(has_committed_event(&dir).expect("stat the log"));

        let (latest, skipped) = store.latest_in("/work").expect("latest");
        assert_eq!(latest, unreadable_id);
        assert!(skipped.is_empty(), "{skipped:?}");
    }

    /// A session started in `cwd` whose log ends at `last`: a child of the
    /// session and depth in `parent` when one is named.
    fn stored_until(
        store: &SessionStore,
        cwd: &str,
        parent: Option<(&SessionId, u8)>,
        last: &str,
    ) -> SessionId {
        let open = match parent {
            Some((parent, depth)) => store.create_child(parent, depth, new_session(cwd)),
            None => store.create(new_session(cwd)),
        };
        let open = Arc::new(open.expect("create"));
        let id = open.meta().id.clone();
        let events = open.sink(Arc::new(DiscardEvents));
        let (parent_id, depth) = parent.map_or((None, 0), |(parent, depth)| (Some(parent), depth));
        events
            .write(spawned(&id, cwd, parent_id, depth))
            .expect("write");
        events.write(user_at(2, last, "the work")).expect("write");
        id
    }

    /// The crash this guards: servo dies inside `delegate`, so the child holds
    /// the newest log in the directory while the parent is the conversation a
    /// person left unfinished. Resuming the child would never settle the parent.
    #[test]
    fn a_resume_takes_the_newest_session_a_person_started_not_a_newer_child() {
        let (_home, store) = store();
        let parent = stored_until(&store, "/work", None, "2026-12-09T10:30:00.000Z");
        let child = stored_until(
            &store,
            "/work",
            Some((&parent, 1)),
            "2026-12-09T11:00:00.000Z",
        );

        let (latest, skipped) = store.latest_in("/work").expect("latest");
        assert_eq!(
            latest, parent,
            "the child is not a conversation a person began"
        );
        assert!(skipped.is_empty(), "{skipped:?}");

        // A listing is where a child is still found: it is listed, newest first,
        // and a resume by its id still names it.
        let listed: Vec<SessionId> = store
            .list(Some("/work"))
            .expect("list")
            .entries
            .into_iter()
            .map(|meta| meta.id)
            .collect();
        assert_eq!(listed, vec![child.clone(), parent]);
        assert_eq!(store.resolve(child.as_str()).expect("by id"), child);
    }

    #[test]
    fn a_grandchild_is_passed_over_as_a_child_is() {
        let (_home, store) = store();
        let parent = stored_until(&store, "/work", None, "2026-12-09T10:30:00.000Z");
        let child = stored_until(
            &store,
            "/work",
            Some((&parent, 1)),
            "2026-12-09T11:00:00.000Z",
        );
        stored_until(
            &store,
            "/work",
            Some((&child, 2)),
            "2026-12-09T12:00:00.000Z",
        );

        assert_eq!(store.latest_in("/work").expect("latest").0, parent);
    }

    #[test]
    fn a_session_in_another_directory_does_not_decide_the_latest_here() {
        let (_home, store) = store();
        let here = stored_until(&store, "/work", None, "2026-12-09T10:30:00.000Z");
        stored_until(
            &store,
            "/work",
            Some((&here, 1)),
            "2026-12-09T11:00:00.000Z",
        );
        let there = stored_until(&store, "/other", None, "2026-12-09T12:00:00.000Z");

        assert_eq!(store.latest_in("/work").expect("latest").0, here);
        assert_eq!(store.latest_in("/other").expect("latest").0, there);
    }

    /// A directory whose log cannot be read has no parentage to read, so it may
    /// be the one a person started: it stays a candidate, and with nothing else
    /// to resume its error is the answer instead of a claim that only children
    /// are stored.
    #[test]
    fn an_unreadable_session_is_still_a_candidate_beside_children() {
        let (_home, store) = store();
        let parent = crate::id::new_session_id();
        stored_until(
            &store,
            "/work",
            Some((&parent, 1)),
            "2026-12-09T11:00:00.000Z",
        );
        let (_broken, dir) = leftover(&store);
        append(&dir, b"{\"seq\":1,\"type\":\"user.message\"}\n");

        match store.latest_in("/work") {
            Err(StoreError::Corrupt { .. }) => {}
            other => panic!("expected Corrupt, got {other:?}"),
        }
    }

    /// Children are skipped, so a directory that holds nothing else has nothing
    /// to resume; saying "no stored session" would be false, because `session ls`
    /// lists them, and a person told so would have nowhere to go.
    #[test]
    fn a_directory_holding_only_children_has_nothing_to_resume_and_says_why() {
        let (_home, store) = store();
        let parent = crate::id::new_session_id();
        stored_until(
            &store,
            "/work",
            Some((&parent, 1)),
            "2026-12-09T11:00:00.000Z",
        );

        let error = store
            .latest_in("/work")
            .expect_err("a child is not what latest resumes");
        assert!(
            matches!(error, StoreError::NothingToResume { .. }),
            "{error:?}"
        );
        let said = error.to_string();
        assert!(said.contains("/work"), "{said}");
        assert!(
            said.contains("child"),
            "it says what was passed over: {said}"
        );
    }

    #[test]
    fn a_directory_that_was_never_used_has_no_session_to_resume() {
        let (_home, store) = store();
        match store.latest_in("/nowhere") {
            Err(StoreError::NothingToResume { cwd, only_children }) => {
                assert_eq!(cwd, "/nowhere");
                assert!(!only_children, "nothing is stored, so nothing was skipped");
            }
            other => panic!("expected NothingToResume, got {other:?}"),
        }
    }

    #[test]
    fn a_developer_message_updates_time_without_deriving_the_title() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        let developer = Event::committed(
            2,
            "2026-12-09T10:00:01.000Z",
            EventPayload::DeveloperMessage {
                msg_id: MsgId::from("msg_1"),
                content: "a background job settled".to_owned(),
                trigger: Some(servo_agent_sdk::WakeTrigger::BackgroundJobs { count: 1 }),
            },
        );
        events.write(developer).expect("write");
        let meta = open.meta();
        assert_eq!(meta.title, None);
        assert_eq!(meta.updated_at, "2026-12-09T10:00:01.000Z");
    }

    #[test]
    fn the_log_is_what_the_sink_writes() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        events.write(user(2, "hello")).expect("write");

        // The index follows the log as it is written, without reopening: the
        // created event publishes it, and the message adds a title.
        let meta = open.meta();
        assert_eq!(meta.title.as_deref(), Some("hello"));
        assert_eq!(meta.updated_at, "2026-12-09T10:00:01.000Z");
        assert!(open.dir().join(META_FILE).is_file());

        drop(events);
        drop(open);
        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.events().len(), 2);
        assert_eq!(reopened.meta().title.as_deref(), Some("hello"));
    }

    #[test]
    fn open_replaces_a_stale_index_with_what_the_log_says() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        drop(events);
        drop(open);

        // What a crash, an ignored cache write, or a half-finished resume can
        // leave behind: a valid index naming the wrong model and title.
        let mut stale = read_meta(&dir).expect("read index");
        stale.model = "wrong-model".to_owned();
        stale.provider = "wrong-provider".to_owned();
        stale.title = Some("wrong title".to_owned());
        stale.status = SessionStatus::Active;
        write_meta(&dir, &stale, SyncMode::Data).expect("write stale index");

        let reopened = store.open(&id).expect("open");
        let meta = reopened.meta();
        assert_eq!(meta.model, "m");
        assert_eq!(meta.provider, "p");
        assert_eq!(meta.title, None);
        assert_eq!(meta.status, SessionStatus::Idle);
        drop(reopened);

        // The repaired entry is on disk, so the next listing reads the truth.
        assert_eq!(read_meta(&dir).expect("read index"), meta);
    }

    #[test]
    fn a_rebuilt_cache_keeps_an_unfinished_turn_active() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        events
            .write(Event::committed(
                2,
                "2026-12-09T10:00:01.000Z",
                EventPayload::TurnStarted {
                    turn_id: servo_agent_sdk::TurnId::from("turn_1"),
                },
            ))
            .expect("write");
        // What the incremental path decided about this log.
        let incremental = open.meta().status;
        assert_eq!(incremental, SessionStatus::Active);
        drop(events);
        drop(open);

        // The cache a crash lost, rebuilt from the same log: the turn the
        // process died in is still in flight, not a session sitting idle.
        fs::remove_file(dir.join(META_FILE)).expect("drop the cache");
        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.meta().status, SessionStatus::Active);
        assert_eq!(reopened.meta().status, incremental);
        drop(reopened);

        // A listing rebuilds it the same way.
        fs::remove_file(dir.join(META_FILE)).expect("drop the cache");
        let listed = store.list(None).expect("list");
        assert_eq!(listed.entries.len(), 1);
        assert_eq!(listed.entries[0].status, SessionStatus::Active);
    }

    #[test]
    fn a_child_keeps_its_parent_in_the_index_after_a_rebuild() {
        let (_home, store) = store();
        let parent = Arc::new(store.create(new_session("/work")).expect("create"));
        let parent_id = parent.meta().id.clone();
        let open = Arc::new(
            store
                .create_child(&parent_id, 1, new_session("/work/child"))
                .expect("create"),
        );
        let id = open.meta().id.clone();
        assert_eq!(open.meta().parent_id, Some(parent_id.clone()));
        assert_eq!(open.meta().depth, 1);

        // `session.created` says the same thing, so the index and the log agree.
        let events = open.sink(Arc::new(DiscardEvents));
        events
            .write(spawned(&id, "/work/child", Some(&parent_id), 1))
            .expect("write");
        drop(events);
        drop(open);
        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.meta().parent_id, Some(parent_id.clone()));
        assert_eq!(reopened.meta().depth, 1);
        drop(reopened);

        // A crashed index is rebuilt from the log alone, and the log has it.
        fs::remove_file(store.dir(&id).expect("dir").join(META_FILE)).expect("drop the cache");
        let rebuilt = store.open(&id).expect("open");
        assert_eq!(rebuilt.meta().parent_id, Some(parent_id));
        assert_eq!(rebuilt.meta().depth, 1);
    }

    #[test]
    fn a_resume_override_reaches_the_index() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        events
            .write(Event::committed(
                2,
                "2026-12-09T10:00:01.000Z",
                EventPayload::SessionResumed {
                    schema_version: servo_agent_sdk::EVENT_SCHEMA_VERSION,
                    recovered_events: 1,
                    dropped_bytes: 0,
                    servo_version: "0.1.0".to_owned(),
                    system_prompt_sha256: servo_agent_sdk::Sha256Hex::new("abc"),
                    system_prompt_blob: BlobRef::new("sha256:abc"),
                    model: Some("b/model".to_owned()),
                    provider: Some("b".to_owned()),
                    reasoning_effort: None,
                },
            ))
            .expect("write");

        // `-m b/model` on a resume has to stick, or the next flag-free resume
        // reads the model the log says was replaced.
        let meta = open.meta();
        assert_eq!(meta.model, "b/model");
        assert_eq!(meta.provider, "b");
        assert_eq!(meta.servo_version, "0.1.0");
        drop(events);
        drop(open);

        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.meta().model, "b/model");
        assert_eq!(reopened.meta().provider, "b");
        assert_eq!(reopened.meta().servo_version, "0.1.0");
    }

    #[test]
    fn a_complete_unparsable_record_is_corruption_not_a_torn_tail() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);

        // A complete line no reader understands, with valid history after it.
        let before = jsonl(&[created(&id, "/work")]);
        let corrupt = b"{\"seq\":2,\"type\":\"user.message\"}\n";
        let after = jsonl(&[user(3, "hello")]);
        let mut log = before.clone();
        log.extend_from_slice(corrupt);
        log.extend_from_slice(&after);
        append(&dir, &log);

        match store.open(&id) {
            Err(StoreError::Corrupt { path, .. }) => {
                assert_eq!(path, dir.join(EVENTS_FILE));
            }
            other => panic!("expected Corrupt, got {other:?}"),
        }
        // Nothing was truncated: the events behind the bad line are still there.
        assert_eq!(fs::read(dir.join(EVENTS_FILE)).expect("read log"), log);
        // A listing does not delete it either, and it names the one session it
        // could not read instead of failing outright.
        let listed = store.list(None).expect("list");
        assert!(listed.entries.is_empty());
        assert_eq!(listed.skipped.len(), 1);
        assert!(
            matches!(listed.skipped[0].error, StoreError::Corrupt { .. }),
            "{:?}",
            listed.skipped[0]
        );
        assert_eq!(fs::read(dir.join(EVENTS_FILE)).expect("read log"), log);
    }

    #[test]
    fn a_session_is_locked_and_described_before_its_log_is_read() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        drop(events);
        drop(open);

        // A complete line no reader understands, which `open` refuses outright.
        append(&dir, b"{\"seq\":2,\"type\":\"user.message\"}\n");
        assert!(matches!(store.open(&id), Err(StoreError::Corrupt { .. })));

        // The lock and the index still come back, so the caller has a directory
        // to reconcile `run/` in before it has to report the unreadable log.
        let locked = store
            .open_locked(&id)
            .expect("an index is enough to describe a session");
        assert_eq!(locked.dir(), dir.as_path());
        assert_eq!(locked.meta().cwd, "/work");
        assert!(locked.events().is_empty(), "the log has not been read yet");

        // And the scan is where the corruption surfaces, after that work is done.
        assert!(matches!(locked.scan(), Err(StoreError::Corrupt { .. })));
    }

    #[test]
    fn the_outcomes_a_resume_reached_stay_until_they_are_recorded() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        assert!(open.pending_reaped().expect("no outcomes").is_empty());

        let reaped = vec![
            (Reaped::Stopped { pid: 4242 }, Some("99-0.guard".to_owned())),
            (
                Reaped::Unverified {
                    pid: 4243,
                    reason: "ps could not be read".to_owned(),
                },
                Some("99-1.guard".to_owned()),
            ),
            (Reaped::Gone, None),
        ];
        open.remember_reaped(&reaped).expect("remember");
        // Reading is not what clears them, and a second process reads the same
        // list: the records the executor settled are gone from `run/` for good.
        assert_eq!(open.pending_reaped().expect("the outcomes"), reaped);
        assert_eq!(open.pending_reaped().expect("the outcomes"), reaped);

        open.forget_reaped();
        assert!(open.pending_reaped().expect("no outcomes").is_empty());
    }

    /// A sidecar this build writes keeps the record beside the verdict, and a
    /// sidecar an earlier build wrote — a bare verdict with no record — still
    /// parses: it lives between a kill and the resume that applies it, so one
    /// left by an older binary must not fail the resume.
    #[test]
    fn an_outcome_file_from_before_records_were_named_still_reads() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let path = open.dir().join(REAPED_FILE);
        fs::write(
            &path,
            br#"[{"stopped":{"pid":4242}}, "gone", {"unverified":{"pid":4243,"reason":"ps could not be read"}}]"#,
        )
        .expect("write the older shape");

        assert_eq!(
            open.pending_reaped().expect("the old outcomes"),
            [
                (Reaped::Stopped { pid: 4242 }, None),
                (Reaped::Gone, None),
                (
                    Reaped::Unverified {
                        pid: 4243,
                        reason: "ps could not be read".to_owned(),
                    },
                    None,
                ),
            ]
        );
    }

    /// The name is written only when there is one, so a verdict whose record this
    /// build could not name reads back exactly as an older file does.
    #[test]
    fn a_stored_outcome_keeps_the_record_that_settled_it() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let reaped = vec![
            (Reaped::Stopped { pid: 4242 }, Some("99-0.guard".to_owned())),
            (Reaped::Gone, None),
        ];
        open.remember_reaped(&reaped).expect("remember");
        assert_eq!(open.pending_reaped().expect("the outcomes"), reaped);

        let stored: serde_json::Value =
            serde_json::from_slice(&fs::read(open.dir().join(REAPED_FILE)).expect("the sidecar"))
                .expect("the sidecar is json");
        assert_eq!(stored[0]["record"], "99-0.guard");
        assert!(
            stored[1].get("record").is_none(),
            "an unknown record is left out rather than written as null: {stored}"
        );
    }

    #[test]
    fn an_outcome_file_a_crash_tore_is_reported_rather_than_read_as_nothing() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let path = open.dir().join(REAPED_FILE);
        fs::write(&path, b"[{\"stopped\":").expect("write");

        // The file may hold a verdict about a group that is still running. Reading
        // it as nothing would let the caller overwrite what it cannot interpret,
        // so the failure is what comes back and the file is left alone.
        match open.pending_reaped() {
            Err(StoreError::Corrupt { path: reported, .. }) => assert_eq!(reported, path),
            other => panic!("expected Corrupt, got {other:?}"),
        }
        assert_eq!(fs::read(&path).expect("read"), b"[{\"stopped\":");
    }

    #[test]
    fn an_outcome_file_that_cannot_be_read_at_all_is_also_reported() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let path = open.dir().join(REAPED_FILE);
        // A directory where the file should be: the read fails for a reason other
        // than absence, which is not the same thing as no outcomes.
        fs::create_dir(&path).expect("a directory in the file's place");

        match open.pending_reaped() {
            Err(StoreError::Io { path: reported, .. }) => assert_eq!(reported, path),
            other => panic!("expected an io failure, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_outcome_file_is_private_and_written_in_one_step() {
        use std::os::unix::fs::PermissionsExt as _;

        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        open.remember_reaped(&[(Reaped::Stopped { pid: 1 }, None)])
            .expect("remember");

        let path = open.dir().join(REAPED_FILE);
        let mode = fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "outcome file");
        assert!(
            !open.dir().join(format!("{REAPED_FILE}.tmp")).exists(),
            "the temporary file is renamed, not left behind"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_fresh_session_is_private_to_its_owner() {
        use std::os::unix::fs::PermissionsExt as _;

        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        let blob = open.write_blob(b"the prompt").expect("write blob");
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        drop(events);
        drop(open);

        let mode = |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700, "session directory");
        assert_eq!(mode(&dir.join(BLOBS_DIR)), 0o700, "blobs");
        assert_eq!(mode(&dir.join(OUTPUTS_DIR)), 0o700, "outputs");
        assert_eq!(mode(&dir.join(RUN_DIR)), 0o700, "run");
        assert_eq!(mode(&dir.join(META_FILE)), 0o600, "index");
        assert_eq!(mode(&dir.join(EVENTS_FILE)), 0o600, "log");
        assert_eq!(mode(&dir.join(LOCK_FILE)), 0o600, "lock");
        assert_eq!(
            mode(
                &dir.join(BLOBS_DIR)
                    .join(blob.as_str().trim_start_matches("sha256:"))
            ),
            0o600,
            "blob"
        );
    }

    #[test]
    fn a_transient_event_stays_out_of_the_log() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let events = open.sink(Arc::new(DiscardEvents));
        events
            .write(Event::transient(EventPayload::ToolStarted {
                call_id: CallId::from("call_1"),
                description: "list".to_owned(),
                command: "ls".to_owned(),
                timeout_s: 30,
                shell: None,
            }))
            .expect("write");

        let log = fs::read_to_string(open.dir().join(EVENTS_FILE)).unwrap_or_default();
        assert!(log.is_empty(), "{log}");
    }

    #[test]
    fn writing_the_same_blob_twice_keeps_one_copy() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let first = open.write_blob(b"the prompt").expect("write");
        let second = open.write_blob(b"the prompt").expect("write");

        assert_eq!(first, second);
        assert_eq!(open.read_blob(&first).expect("read"), b"the prompt");
        let count = fs::read_dir(open.dir().join(BLOBS_DIR))
            .expect("read blobs")
            .count();
        assert_eq!(count, 1);
    }

    #[test]
    fn concurrent_writes_of_one_blob_leave_one_complete_copy() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let payload = vec![b'x'; 256 * 1024];
        let barrier = std::sync::Barrier::new(8);
        let refs = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let open = Arc::clone(&open);
                    let payload = &payload;
                    let barrier = &barrier;
                    scope.spawn(move || {
                        barrier.wait();
                        open.write_blob(payload).expect("write blob")
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("writer"))
                .collect::<Vec<_>>()
        });
        assert!(refs.windows(2).all(|pair| pair[0] == pair[1]));
        assert_eq!(open.read_blob(&refs[0]).expect("read"), payload);
        let names: Vec<_> = fs::read_dir(open.dir().join(BLOBS_DIR))
            .expect("read blobs")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
        let name = names[0].to_string_lossy();
        assert!(!name.contains(".tmp"), "{names:?}");
    }

    #[test]
    fn a_zero_length_or_corrupt_blob_is_written_again() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let payload = b"the prompt";
        let hash = sha256_hex(payload);
        let path = open.dir().join(BLOBS_DIR).join(hash.as_str());
        fs::write(&path, b"").expect("seed empty blob");
        open.write_blob(payload).expect("heal empty blob");
        assert_eq!(fs::read(&path).expect("read"), payload);

        fs::write(&path, b"tampered").expect("corrupt blob");
        open.write_blob(payload).expect("heal corrupt blob");
        assert_eq!(fs::read(&path).expect("read"), payload);
        assert_eq!(
            read_private(&path).expect("read private"),
            payload,
            "the healed blob is a regular file"
        );
    }

    #[test]
    fn a_failed_blob_install_keeps_no_temporary_file() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let payload = b"the prompt";
        let hash = sha256_hex(payload);
        let blobs = open.dir().join(BLOBS_DIR);
        let path = blobs.join(hash.as_str());
        fs::create_dir(&path).expect("block the blob path with a directory");
        assert!(open.write_blob(payload).is_err());

        let names: Vec<_> = fs::read_dir(&blobs)
            .expect("read blobs")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, vec![hash.as_str().to_owned()], "{names:?}");

        fs::remove_dir(&path).expect("unblock the blob path");
        open.write_blob(payload)
            .expect("write after failed install");
        assert_eq!(
            open.read_blob(&BlobRef::new(format!("sha256:{hash}")))
                .expect("read"),
            payload
        );
    }

    #[cfg(unix)]
    #[test]
    fn writing_a_blob_replaces_a_symlink_instead_of_following_it() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let payload = b"the prompt";
        let hash = sha256_hex(payload);
        let path = open.dir().join(BLOBS_DIR).join(hash.as_str());
        let outside = _home.path().join("outside");
        fs::write(&outside, b"keep").expect("seed outside file");
        std::os::unix::fs::symlink(&outside, &path).expect("symlink blob");

        open.write_blob(payload).expect("write blob");
        assert_eq!(fs::read(&outside).expect("outside intact"), b"keep");
        assert_eq!(fs::read(&path).expect("blob is a file"), payload);
        let meta = fs::symlink_metadata(&path).expect("metadata");
        assert!(meta.file_type().is_file(), "not a symlink");
    }

    #[test]
    fn oversized_private_files_are_refused_without_reading_them() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let path = open.dir().join(META_FILE);
        let file = File::create(&path).expect("create oversized index");
        file.set_len(MAX_PRIVATE_FILE_BYTES + 1)
            .expect("sparse file");
        let error = read_private(&path).expect_err("refuse oversized file");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_in_a_session_file_is_refused_without_waiting() {
        use std::time::{Duration, Instant};

        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write created");
        drop(events);
        drop(open);

        let path = store.root().join(id.as_str()).join(META_FILE);
        fs::remove_file(&path).expect("remove index");
        nix::unistd::mkfifo(&path, nix::sys::stat::Mode::from_bits_truncate(0o600))
            .expect("fifo in place of index");
        let started = Instant::now();
        let listed = store.list(None).expect("list");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "listing did not wait"
        );
        assert_eq!(listed.entries.len(), 1, "the log still lists the session");
        let error = read_private(&path).expect_err("refuse fifo");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn making_a_session_directory_refuses_one_already_there() {
        let (_home, store) = store();
        let id = crate::id::new_session_id();
        let dir = store.dir(&id).expect("session path");
        fs::create_dir_all(&dir).expect("existing directory");
        let error = store
            .make_dirs(&dir)
            .expect_err("do not adopt existing directory");
        match error {
            StoreError::Io { source, .. } => {
                assert_eq!(source.kind(), io::ErrorKind::AlreadyExists);
            }
            other => panic!("expected an AlreadyExists io error, got {other:?}"),
        }
        assert!(
            !dir.join(BLOBS_DIR).exists(),
            "nothing was created inside it"
        );
    }

    /// A blob reference is a content address or it names nothing. A path-shaped
    /// one out of a hand-edited record must not reach the filesystem at all:
    /// `fs::read` on `/dev/zero` or a FIFO never returns, and on a large file it
    /// copies the whole thing into memory before any hash could reject it.
    #[test]
    fn a_reference_that_is_not_a_content_address_names_no_blob() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let dir = open.dir().to_path_buf();
        let real = open.write_blob(b"the prompt").expect("write blob");

        // Everything that is not sixty-four lowercase hex digits: a traversal,
        // an absolute path, a device, a directory, the wrong length, the wrong
        // case, an embedded separator, and the empty string.
        let hex = real.as_str().trim_start_matches("sha256:");
        let hostile = [
            "../escape",
            "../../etc/passwd",
            "/dev/zero",
            "/dev/urandom",
            ".",
            "..",
            "",
            "sha256:",
            "a",
            &hex.to_ascii_uppercase(),
            &format!("{hex}/extra"),
            &format!("{hex} "),
            &format!("0{hex}"),
        ];
        for name in hostile {
            let blob = BlobRef::new(format!("sha256:{name}"));
            match open.read_blob(&blob) {
                Err(StoreError::InvalidBlob(reported)) => assert_eq!(reported, blob),
                other => panic!("expected InvalidBlob for {name:?}, got {other:?}"),
            }
        }
        // A prefix other than `sha256:` is not a content address either, and the
        // real blob still reads: the check refuses the shape, not the caller.
        assert!(matches!(
            open.read_blob(&BlobRef::new(format!("md5:{hex}"))),
            Err(StoreError::InvalidBlob(_))
        ));
        assert!(matches!(
            open.read_blob(&BlobRef::new(hex)),
            Err(StoreError::InvalidBlob(_))
        ));
        assert_eq!(open.read_blob(&real).expect("read"), b"the prompt");
        // A directory in the blob's place is an io failure, not a content address
        // the store happily hands back.
        fs::remove_file(dir.join(BLOBS_DIR).join(hex)).expect("remove the blob");
        fs::create_dir(dir.join(BLOBS_DIR).join(hex)).expect("a directory in its place");
        assert!(matches!(open.read_blob(&real), Err(StoreError::Io { .. })));
    }

    #[test]
    fn the_index_moves_status_with_the_turn() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let events = open.sink(Arc::new(DiscardEvents));

        events
            .write(Event::committed(
                2,
                "2026-12-09T10:00:01.000Z",
                EventPayload::TurnStarted {
                    turn_id: servo_agent_sdk::TurnId::from("turn_1"),
                },
            ))
            .expect("write");
        assert_eq!(open.meta().status, SessionStatus::Active);

        events
            .write(Event::committed(
                3,
                "2026-12-09T10:00:02.000Z",
                EventPayload::TurnFinished {
                    turn_id: servo_agent_sdk::TurnId::from("turn_1"),
                    reason: TurnReason::Interrupted,
                    stopped_by: None,
                },
            ))
            .expect("write");
        assert_eq!(open.meta().status, SessionStatus::Interrupted);
    }

    #[derive(Default)]
    struct RecordingSink(Mutex<Vec<Event>>);

    impl RecordingSink {
        fn events(&self) -> Vec<Event> {
            self.0.lock().expect("no test poisons the lock").clone()
        }
    }

    impl EventSink for RecordingSink {
        fn write(&self, event: Event) -> io::Result<()> {
            self.0.lock().expect("no test poisons the lock").push(event);
            Ok(())
        }
    }

    /// A turn is not handed to the frontend until the log and index are synced:
    /// a boundary that cannot sync fails the write and stops at the record.
    #[test]
    fn a_boundary_that_cannot_sync_is_not_broadcast() {
        let sink = Arc::new(RecordingSink::default());
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let events = open.sink(sink.clone());
        events
            .write(Event::committed(
                1,
                "2026-12-09T10:00:00.000Z",
                EventPayload::UserMessage {
                    msg_id: MsgId::from("msg_1"),
                    content: Vec::new(),
                    steered: false,
                },
            ))
            .expect("write before the boundary");

        let meta = open.dir().join(META_FILE);
        fs::remove_file(&meta).expect("remove the cache");
        fs::create_dir(&meta).expect("a directory where the index goes");
        let error = events
            .write(Event::committed(
                2,
                "2026-12-09T10:00:01.000Z",
                EventPayload::TurnFinished {
                    turn_id: servo_agent_sdk::TurnId::from("turn_1"),
                    reason: TurnReason::Completed,
                    stopped_by: None,
                },
            ))
            .expect_err("a failed boundary sync is an error");
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(
            sink.events().len(),
            1,
            "the turn is not announced before its boundary is durable"
        );
    }

    /// Every way the store can refuse a caller says what went wrong in one line,
    /// and only the failure that wraps the operating system's own keeps it as its
    /// source: everything else is the store's own answer.
    #[test]
    fn every_failure_the_store_reports_says_what_went_wrong() {
        let id = SessionId::from("01J0000000000000000000000A");
        let other = SessionId::from("01J0000000000000000000000B");
        let path = PathBuf::from("/work/sessions/01J/events.jsonl");
        let cases = [
            (StoreError::NotFound(id.clone()), id.as_str()),
            (StoreError::InvalidId(id.clone()), "is not a session id"),
            (
                StoreError::InvalidBlob(BlobRef::new("sha256:../elsewhere")),
                "is not a content address",
            ),
            (
                StoreError::SessionLocked {
                    id: id.clone(),
                    pid: Some(4242),
                },
                "is open in another servo process (pid 4242)",
            ),
            (
                StoreError::SessionLocked {
                    id: id.clone(),
                    pid: None,
                },
                "is open in another servo process",
            ),
            (
                StoreError::NotInitialized(id.clone()),
                "was never started: its log has no session.created",
            ),
            (
                StoreError::NothingToResume {
                    cwd: "/work".to_owned(),
                    only_children: false,
                },
                "no stored session in /work",
            ),
            (
                StoreError::NothingToResume {
                    cwd: "/work".to_owned(),
                    only_children: true,
                },
                "only child sessions are stored there",
            ),
            (
                StoreError::Ambiguous {
                    prefix: "01J".to_owned(),
                    matches: vec![id.clone(), other.clone()],
                },
                "names more than one session",
            ),
            (
                StoreError::Corrupt {
                    path: path.clone(),
                    reason: "a torn line".to_owned(),
                },
                "a torn line",
            ),
        ];
        for (error, expected) in cases {
            let said = error.to_string();
            assert!(
                said.contains(expected),
                "{said:?} does not say {expected:?}"
            );
            assert!(
                std::error::Error::source(&error).is_none(),
                "{said} is the store's own answer"
            );
        }
        assert!(
            StoreError::Ambiguous {
                prefix: "01J".to_owned(),
                matches: vec![id.clone(), other.clone()],
            }
            .to_string()
            .contains(&format!("{id}, {other}")),
            "a person is told every id the prefix could mean"
        );

        let wrapped = StoreError::io(&path, io::Error::from(io::ErrorKind::PermissionDenied));
        assert!(
            wrapped.to_string().contains(&path.display().to_string()),
            "{wrapped} names the file it could not touch"
        );
        assert!(
            std::error::Error::source(&wrapped).is_some(),
            "the operating system's reason is kept rather than flattened"
        );
    }

    /// A prefix is answered from the directory names alone, so a file that starts
    /// the same way is not a session and does not make the prefix ambiguous.
    #[test]
    fn a_prefix_names_a_directory_and_ignores_a_file_beside_it() {
        let (home, store) = store();
        match store.resolve("01J") {
            Err(StoreError::NotFound(id)) => assert_eq!(id.as_str(), "01J"),
            other => panic!("expected NotFound, got {other:?}"),
        }

        let (id, _dir) = leftover(&store);
        let prefix = &id.as_str()[..8];
        assert_eq!(
            store
                .resolve(prefix)
                .expect("the one session it starts")
                .as_str(),
            id.as_str()
        );

        // A file whose name starts with the same prefix is skipped rather than
        // counted, so the prefix still names exactly one session.
        fs::write(store.root().join(format!("{id}zzz")), b"not a session").expect("write");
        assert_eq!(
            store.resolve(prefix).expect("still one session").as_str(),
            id.as_str()
        );
        assert!(home.path().exists());
    }

    /// A session says where it keeps everything it owns, and the outcomes a
    /// resume reached can be read, written and forgotten before the log is.
    #[test]
    fn a_session_says_where_it_keeps_what_it_owns() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        assert_eq!(open.outputs_dir(), dir.join(OUTPUTS_DIR));
        assert_eq!(open.run_dir(), dir.join(RUN_DIR));
        assert_eq!(open.bin_dir(), dir.join(BIN_DIR));

        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        drop(events);
        assert_eq!(
            store.committed(&id).expect("read without the lock").len(),
            1,
            "a reader that must not disturb the session reads the log it wrote"
        );

        assert!(
            open.log().events == open.events(),
            "the handle can say what a resume would be given"
        );

        // The append half of the sink records without handing the event on.
        let only = Arc::clone(&open).append_only();
        only.write(user(2, "kept")).expect("write");
        assert_eq!(
            store.committed(&id).expect("read").len(),
            2,
            "the log took it"
        );
        drop(only);
        drop(open);

        // The same questions asked of a session that has not been read yet.
        let locked = store.lock_only(&id).expect("lock");
        assert_eq!(locked.dir(), dir.as_path());
        assert_eq!(locked.run_dir(), dir.join(RUN_DIR));
        assert!(
            locked.pending_reaped().expect("read").is_empty(),
            "nothing has been left running yet"
        );
        locked
            .remember_reaped(&[(Reaped::Gone, None)])
            .expect("remember");
        let remembered = locked.pending_reaped().expect("read");
        assert!(
            matches!(remembered.as_slice(), [(Reaped::Gone, None)]),
            "what this process reached is written where the next resume looks: {remembered:?}"
        );
        locked.forget_reaped();
        assert!(
            locked.pending_reaped().expect("read").is_empty(),
            "and is forgotten once it has been recorded"
        );
    }

    /// Every reason a turn ends moves the index, and a model switch replaces the
    /// one the session started on: a listing shows where the session is now.
    #[test]
    fn every_turn_outcome_and_model_switch_reaches_the_index() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let events = open.sink(Arc::new(DiscardEvents));
        let turn = || servo_agent_sdk::TurnId::from("turn_1");

        for (seq, reason, expected) in [
            (2, TurnReason::Completed, SessionStatus::Idle),
            (4, TurnReason::Stopped, SessionStatus::Idle),
            (6, TurnReason::Interrupted, SessionStatus::Interrupted),
            (8, TurnReason::Error, SessionStatus::Error),
        ] {
            events
                .write(Event::committed(
                    seq,
                    "2026-12-09T10:00:01.000Z",
                    EventPayload::TurnStarted { turn_id: turn() },
                ))
                .expect("write");
            events
                .write(Event::committed(
                    seq + 1,
                    "2026-12-09T10:00:02.000Z",
                    EventPayload::TurnFinished {
                        turn_id: turn(),
                        reason,
                        stopped_by: None,
                    },
                ))
                .expect("write");
            assert_eq!(open.meta().status, expected, "after a turn that {reason:?}");
        }

        events
            .write(Event::committed(
                10,
                "2026-12-09T10:00:03.000Z",
                EventPayload::ModelChanged {
                    api: "chat_completions".to_owned(),
                    provider: "other".to_owned(),
                    model: "other/model".to_owned(),
                },
            ))
            .expect("write");
        assert_eq!(
            open.meta().model,
            "other/model",
            "the list shows the model the session is on, not the one it started on"
        );
        assert_eq!(open.meta().provider, "other");
    }

    #[test]
    fn a_reload_reaches_the_index_with_the_api_it_moved_to_and_dates_the_session() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        let reloaded = |seq, ts, api: Option<&str>| {
            Event::committed(
                seq,
                ts,
                EventPayload::SessionReloaded {
                    system_prompt_sha256: servo_agent_sdk::Sha256Hex::new("abc"),
                    system_prompt_blob: servo_agent_sdk::BlobRef::new("sha256:abc"),
                    plugins: Vec::new(),
                    api: api.map(str::to_owned),
                    executor: None,
                    reasoning_effort_cleared: false,
                },
            )
        };

        events
            .write(reloaded(2, "2026-12-09T10:00:01.000Z", Some("other_api")))
            .expect("write");
        assert_eq!(open.meta().api, "other_api");
        assert_eq!(open.meta().updated_at, "2026-12-09T10:00:01.000Z");

        // A record that names no api leaves what the index holds, but it is
        // still activity and moves the date.
        events
            .write(reloaded(3, "2026-12-09T10:00:02.000Z", None))
            .expect("write");
        let live = open.meta();
        assert_eq!(live.api, "other_api");
        assert_eq!(live.updated_at, "2026-12-09T10:00:02.000Z");
        drop(events);
        drop(open);

        fs::remove_file(dir.join(META_FILE)).expect("remove the index");
        assert_eq!(store.open(&id).expect("open").meta(), live, "rebuilt");
    }

    /// A cache rebuilt from a log whose last turn was cut short reads the same way
    /// the incremental path left it: the ending the turn recorded is the status.
    #[test]
    fn a_rebuilt_cache_says_how_the_last_turn_ended() {
        for (reason, expected) in [
            (TurnReason::Interrupted, SessionStatus::Interrupted),
            (TurnReason::Error, SessionStatus::Error),
        ] {
            let (_home, store) = store();
            let (id, dir) = leftover(&store);

            append(
                &dir,
                &jsonl(&[
                    created(&id, "/work"),
                    Event::committed(
                        2,
                        "2026-12-09T10:00:01.000Z",
                        EventPayload::TurnStarted {
                            turn_id: servo_agent_sdk::TurnId::from("turn_1"),
                        },
                    ),
                    Event::committed(
                        3,
                        "2026-12-09T10:00:02.000Z",
                        EventPayload::TurnFinished {
                            turn_id: servo_agent_sdk::TurnId::from("turn_1"),
                            reason,
                            stopped_by: None,
                        },
                    ),
                ]),
            );

            let rebuilt = store.open(&id).expect("open");
            assert_eq!(
                rebuilt.meta().status,
                expected,
                "a turn that ended {reason:?}"
            );
        }
    }

    #[test]
    fn session_file_access_refuses_symlinks() {
        let (home, store) = store();
        let outside = home.path().join("outside.txt");
        fs::write(&outside, b"precious\n").expect("outside file");

        let (id, dir) = leftover(&store);
        std::os::unix::fs::symlink(&outside, dir.join(EVENTS_FILE)).expect("events symlink");
        match store.open(&id) {
            Err(StoreError::Io { path, .. }) => assert_eq!(path, dir.join(EVENTS_FILE)),
            other => panic!("expected the events symlink to be refused, got {other:?}"),
        }
        assert_eq!(fs::read(&outside).expect("outside file"), b"precious\n");

        let (id, dir) = leftover(&store);
        std::os::unix::fs::symlink(&outside, dir.join(LOCK_FILE)).expect("lock symlink");
        match store.open(&id) {
            Err(StoreError::Io { path, .. }) => assert_eq!(path, dir.join(LOCK_FILE)),
            other => panic!("expected the lock symlink to be refused, got {other:?}"),
        }
        assert_eq!(fs::read(&outside).expect("outside file"), b"precious\n");

        let session = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = session.meta().id.clone();
        let dir = session.dir().to_path_buf();
        std::os::unix::fs::symlink(&outside, dir.join(EVENTS_FILE)).expect("events symlink");
        let sink = session.append_only();
        sink.write(created(&id, "/work"))
            .expect_err("the log sink refuses a symlink");
        assert_eq!(fs::read(&outside).expect("outside file"), b"precious\n");
    }

    /// The event log a v0.9.0 build writes. Each shipped release contributes
    /// one file under `tests/fixtures/logs/`; adding a schema version must keep
    /// every earlier release readable through the store's public reads.
    const GOLDEN_V0_9_0: &[u8] = include_bytes!("../tests/fixtures/logs/0.9.0.jsonl");

    /// Seed a session directory with a release's log and the one blob its
    /// `session.created` cites.
    fn golden_session(store: &SessionStore) -> (SessionId, PathBuf) {
        let id = SessionId::from("01J00000000000000000000000");
        let dir = store.dir(&id).expect("a session path");
        fs::create_dir_all(dir.join(BLOBS_DIR)).expect("blobs dir");
        fs::write(dir.join(BLOBS_DIR).join("a".repeat(64)), "the prompt").expect("a blob");
        fs::write(dir.join(EVENTS_FILE), GOLDEN_V0_9_0).expect("a log");
        (id, dir)
    }

    /// A blob the fixtures cite: content-addressed, as every real one is.
    fn blob(dir: &Path, text: &str) -> String {
        let name = sha256_hex(text.as_bytes()).as_str().to_owned();
        fs::create_dir_all(dir.join(BLOBS_DIR)).expect("blobs");
        fs::write(dir.join(BLOBS_DIR).join(&name), text).expect("a blob");
        format!("sha256:{name}")
    }

    /// A stored session with two finished turns: the first ran a command whose
    /// output was saved under its old `call_` name, the second answered with a
    /// reply blob, and a model change sits between them.
    fn forkable(store: &SessionStore) -> (SessionId, PathBuf) {
        let (id, dir) = leftover(store);
        let prompt = blob(&dir, "the prompt");
        let reply = blob(&dir, "the reply");
        fs::create_dir_all(dir.join(OUTPUTS_DIR)).expect("outputs");
        fs::write(dir.join(OUTPUTS_DIR).join("call_1.txt"), "full output").expect("a spill");
        let spill = dir.join(OUTPUTS_DIR).join("call_1.txt");
        let records = [
            serde_json::json!({"type": "session.created", "schema_version": 1,
                "session_id": id, "depth": 0, "cwd": "/work", "model": "m", "provider": "p",
                "api": "chat_completions", "executor": "none", "servo_version": "0.0.0",
                "plugins": [], "system_prompt_sha256": "abc", "system_prompt_blob": prompt}),
            serde_json::json!({"type": "user.message", "msg_id": "msg_1",
                "content": [{"type": "text", "text": "first"}]}),
            serde_json::json!({"type": "turn.started", "turn_id": "turn_2"}),
            serde_json::json!({"type": "tool.finished", "call_id": "call_1", "exit_code": 0,
                "timed_out": false, "interrupted": false, "shell_reset": false,
                "duration_ms": 1, "output_inline": "full; full output: $SESSION/outputs/call_1.txt",
                "output_path": spill.display().to_string(), "output_bytes": 11,
                "output_lines": 1, "binary": false}),
            serde_json::json!({"type": "turn.finished", "turn_id": "turn_2", "reason": "completed"}),
            serde_json::json!({"type": "model.changed", "provider": "p", "model": "other",
                "api": "chat_completions"}),
            serde_json::json!({"type": "user.message", "msg_id": "msg_3",
                "content": [{"type": "text", "text": "second"}]}),
            serde_json::json!({"type": "turn.started", "turn_id": "turn_4"}),
            serde_json::json!({"type": "model.response", "req_id": "req_5", "msg_id": "msg_6",
                "text": "done", "tool_calls": [], "finish_reason": "stop",
                "usage": {"input_tokens": 1, "output_tokens": 1}, "latency_ms": 1,
                "raw_blob": reply, "interrupted": false}),
            serde_json::json!({"type": "turn.finished", "turn_id": "turn_4", "reason": "completed"}),
        ];
        let events: Vec<Event> = records
            .into_iter()
            .enumerate()
            .map(|(index, mut record)| {
                record["seq"] = serde_json::json!(index + 1);
                record["ts"] = serde_json::json!(format!("2026-12-18T10:00:{index:02}.000Z"));
                serde_json::from_value(record).expect("a record")
            })
            .collect();
        append(&dir, &jsonl(&events));
        (id, dir)
    }

    fn last_kind(dir: &Path) -> String {
        let log = fs::read_to_string(dir.join(EVENTS_FILE)).expect("the log");
        let last = log.lines().last().expect("a record");
        let record: serde_json::Value = serde_json::from_str(last).expect("a record");
        record["type"].as_str().expect("a type").to_owned()
    }

    #[test]
    fn a_rename_is_the_title_a_listing_shows_and_a_resume_reads() {
        let (_home, store) = store();
        let (id, dir) = forkable(&store);

        let title = store.rename(&id, "  fix the parser \n").expect("a rename");
        assert_eq!(title, "fix the parser");
        assert_eq!(last_kind(&dir), "session.renamed");
        let events = store.committed(&id).expect("the log");
        assert_eq!(events.len(), 11, "one record, numbered after the last");
        assert_eq!(events[10].seq, Some(11));

        let listed = store.list(None).expect("a listing");
        assert_eq!(listed.entries[0].title.as_deref(), Some("fix the parser"));
        assert_eq!(
            read_meta(&dir).expect("the index").title.as_deref(),
            Some("fix the parser")
        );
        // The log is the record: an index that is gone is rebuilt to the same name.
        fs::remove_file(dir.join(META_FILE)).expect("remove the index");
        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.meta().title.as_deref(), Some("fix the parser"));
    }

    #[test]
    fn the_latest_name_wins() {
        let (_home, store) = store();
        let (id, _dir) = forkable(&store);
        store.rename(&id, "first name").expect("a rename");
        store.rename(&id, "second name").expect("a rename");
        let meta = store.open(&id).expect("open").meta();
        assert_eq!(meta.title.as_deref(), Some("second name"));
    }

    #[test]
    fn a_long_name_is_cut_to_the_length_a_title_is_shown_at() {
        let (_home, store) = store();
        let (id, _dir) = forkable(&store);
        let title = store
            .rename(&id, &"n".repeat(TITLE_CHARS + 20))
            .expect("a rename");
        assert_eq!(title.chars().count(), TITLE_CHARS);
        assert!(title.ends_with('…'), "{title}");
    }

    #[test]
    fn a_name_is_not_activity() {
        let (_home, store) = store();
        let (id, dir) = forkable(&store);
        let before = store.open(&id).expect("open").meta().updated_at;
        assert_eq!(before, "2026-12-18T10:00:09.000Z");

        store.rename(&id, "an old session").expect("a rename");

        assert_eq!(
            store.open(&id).expect("open").meta().updated_at,
            before,
            "the session keeps the date of its last turn"
        );
        assert_eq!(
            last_activity(&dir).as_deref(),
            Some("2026-12-18T10:00:09.000Z"),
            "and a bare resume still dates it by the turn, not the name"
        );
    }

    #[test]
    fn a_live_session_that_is_renamed_updates_its_index_and_not_its_date() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        events
            .write(user(2, "the first thing said"))
            .expect("write");
        let dated = open.meta().updated_at;

        events
            .write(Event::committed(
                3,
                "2026-12-20T10:00:00.000Z",
                EventPayload::SessionRenamed {
                    title: "a name".to_owned(),
                    generated: false,
                },
            ))
            .expect("write");

        let meta = open.meta();
        assert_eq!(meta.title.as_deref(), Some("a name"));
        assert_eq!(meta.updated_at, dated);
    }

    fn renamed(seq: u64, title: &str, generated: bool) -> Event {
        Event::committed(
            seq,
            "2026-12-20T10:00:00.000Z",
            EventPayload::SessionRenamed {
                title: title.to_owned(),
                generated,
            },
        )
    }

    /// A session with its first message, written through the sink the way a live
    /// one is, followed by `after`.
    fn titled_live(store: &SessionStore, after: &[Event]) -> (SessionId, SessionMeta, PathBuf) {
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let sink = open.sink(Arc::new(DiscardEvents));
        sink.write(created(&id, "/work")).expect("write");
        sink.write(user(2, "the first thing said")).expect("write");
        for event in after {
            sink.write(event.clone()).expect("write");
        }
        let meta = open.meta();
        let dir = open.dir().to_path_buf();
        drop(sink);
        drop(open);
        (id, meta, dir)
    }

    /// A command a person ran is activity, unlike a rename: the session the
    /// listing shows as newest is the one they last did something in.
    #[test]
    fn a_persons_command_dates_the_session_live_and_after_a_rebuild() {
        let (_home, store) = store();
        let ran = Event::committed(
            3,
            "2026-12-21T10:00:00.000Z",
            EventPayload::ShellFinished {
                shell_id: CallId::from("shell_3"),
                msg_id: MsgId::from("msg_4"),
                command: "make".to_owned(),
                exit_code: Some(0),
                signal: None,
                timed_out: false,
                interrupted: false,
                duration_ms: 1,
                output_inline: String::new(),
                output_path: None,
                output_bytes: 0,
                output_lines: 0,
                binary: false,
            },
        );
        let (id, live, dir) = titled_live(&store, &[ran]);
        assert_eq!(live.updated_at, "2026-12-21T10:00:00.000Z", "live");

        fs::remove_file(dir.join(META_FILE)).expect("remove the index");
        assert_eq!(
            store.open(&id).expect("open").meta().updated_at,
            "2026-12-21T10:00:00.000Z",
            "rebuilt"
        );
    }

    /// The live cache and a rebuild run the same projection, including for the
    /// events the live path used to ignore, and for a rename that is not
    /// activity.
    #[test]
    fn live_metadata_matches_a_rebuild_across_every_projection_rule() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        let sink = open.sink(Arc::new(DiscardEvents));
        let at = |seq, seconds| {
            Event::committed(
                seq,
                format!("2026-12-09T10:00:{seconds:02}.000Z"),
                EventPayload::ReasoningChanged {
                    reasoning_effort: None,
                },
            )
        };
        let turn = |seq, seconds, payload| {
            Event::committed(seq, format!("2026-12-09T10:00:{seconds:02}.000Z"), payload)
        };

        sink.write(created(&id, "/work")).expect("write");
        sink.write(turn(
            2,
            1,
            EventPayload::SessionResumed {
                schema_version: servo_agent_sdk::EVENT_SCHEMA_VERSION,
                recovered_events: 1,
                dropped_bytes: 0,
                servo_version: "1.2.3".to_owned(),
                system_prompt_sha256: servo_agent_sdk::Sha256Hex::new("abc"),
                system_prompt_blob: servo_agent_sdk::BlobRef::new("sha256:abc"),
                model: Some("m2".to_owned()),
                provider: Some("p2".to_owned()),
                reasoning_effort: None,
            },
        ))
        .expect("write");
        sink.write(turn(
            3,
            2,
            EventPayload::ModelChanged {
                api: "api3".to_owned(),
                provider: "p3".to_owned(),
                model: "m3".to_owned(),
            },
        ))
        .expect("write");
        sink.write(turn(
            4,
            3,
            EventPayload::SessionReloaded {
                system_prompt_sha256: servo_agent_sdk::Sha256Hex::new("abc"),
                system_prompt_blob: servo_agent_sdk::BlobRef::new("sha256:abc"),
                plugins: Vec::new(),
                api: Some("api4".to_owned()),
                executor: None,
                reasoning_effort_cleared: false,
            },
        ))
        .expect("write");
        sink.write(turn(
            5,
            4,
            EventPayload::TurnStarted {
                turn_id: servo_agent_sdk::TurnId::from("turn_1"),
            },
        ))
        .expect("write");
        sink.write(turn(
            6,
            5,
            EventPayload::TurnFinished {
                turn_id: servo_agent_sdk::TurnId::from("turn_1"),
                reason: TurnReason::Error,
                stopped_by: None,
            },
        ))
        .expect("write");
        sink.write(turn(
            7,
            6,
            EventPayload::UserMessage {
                msg_id: MsgId::from("msg_7"),
                content: vec![ContentPart::Text {
                    text: "first thing said".to_owned(),
                }],
                steered: false,
            },
        ))
        .expect("write");
        sink.write(renamed(8, "Generated", true)).expect("write");
        sink.write(renamed(9, "mine", false)).expect("write");
        sink.write(renamed(10, "Later generated", true))
            .expect("write");
        sink.write(turn(
            11,
            7,
            EventPayload::SessionReloaded {
                system_prompt_sha256: servo_agent_sdk::Sha256Hex::new("abc"),
                system_prompt_blob: servo_agent_sdk::BlobRef::new("sha256:abc"),
                plugins: Vec::new(),
                api: None,
                executor: None,
                reasoning_effort_cleared: false,
            },
        ))
        .expect("write");
        sink.write(at(12, 8)).expect("write");
        sink.write(turn(
            13,
            9,
            EventPayload::TurnStarted {
                turn_id: servo_agent_sdk::TurnId::from("turn_2"),
            },
        ))
        .expect("write");
        sink.write(turn(
            14,
            10,
            EventPayload::TurnFinished {
                turn_id: servo_agent_sdk::TurnId::from("turn_2"),
                reason: TurnReason::Interrupted,
                stopped_by: None,
            },
        ))
        .expect("write");

        let live = open.meta();
        assert_eq!(live.api, "api4", "a reload without an api keeps it");
        assert_eq!(live.title.as_deref(), Some("mine"));
        assert_eq!(live.status, SessionStatus::Interrupted);
        assert_eq!(live.updated_at, "2026-12-09T10:00:10.000Z");
        assert_eq!(live.model, "m3");
        assert_eq!(live.provider, "p3");
        assert_eq!(live.servo_version, "1.2.3");
        drop(sink);
        drop(open);

        fs::remove_file(dir.join(META_FILE)).expect("remove the index");
        assert_eq!(
            store.open(&id).expect("open").meta(),
            live,
            "the rebuilt entry is the projection the live cache applied"
        );
    }

    #[test]
    fn a_generated_title_replaces_the_first_message_and_survives_a_rebuild() {
        let (_home, store) = store();
        let (id, live, dir) = titled_live(&store, &[renamed(3, "Parser rewrite", true)]);
        assert_eq!(live.title.as_deref(), Some("Parser rewrite"));
        assert_eq!(live.updated_at, "2026-12-09T10:00:01.000Z", "not activity");

        fs::remove_file(dir.join(META_FILE)).expect("remove the index");
        let rebuilt = store.open(&id).expect("open").meta();
        assert_eq!(rebuilt.title.as_deref(), Some("Parser rewrite"));
    }

    #[test]
    fn a_generated_title_never_replaces_a_name_a_person_gave() {
        let (_home, store) = store();
        // The person's name lands first and the summarizer answers after it.
        let (id, live, dir) = titled_live(
            &store,
            &[renamed(3, "mine", false), renamed(4, "Generated", true)],
        );
        assert_eq!(live.title.as_deref(), Some("mine"), "live");
        fs::remove_file(dir.join(META_FILE)).expect("remove the index");
        assert_eq!(
            store.open(&id).expect("open").meta().title.as_deref(),
            Some("mine"),
            "rebuilt"
        );
    }

    #[test]
    fn a_name_a_person_gives_after_a_generated_one_replaces_it() {
        let (_home, store) = store();
        let (id, live, dir) = titled_live(
            &store,
            &[renamed(3, "Generated", true), renamed(4, "mine", false)],
        );
        assert_eq!(live.title.as_deref(), Some("mine"));
        fs::remove_file(dir.join(META_FILE)).expect("remove the index");
        assert_eq!(
            store.open(&id).expect("open").meta().title.as_deref(),
            Some("mine")
        );
    }

    #[test]
    fn a_resumed_session_remembers_that_a_person_named_it() {
        let (_home, store) = store();
        let (id, _live, _dir) = titled_live(&store, &[renamed(3, "mine", false)]);
        // A later generated record, written by another process into the log,
        // does not replace the name once the session is opened again.
        let open = Arc::new(store.open(&id).expect("open"));
        open.append_only()
            .write(renamed(4, "Generated", true))
            .expect("write");
        assert_eq!(open.meta().title.as_deref(), Some("mine"));
    }

    #[test]
    fn a_bad_name_is_refused_before_the_session_is_touched() {
        let (_home, store) = store();
        let (id, dir) = forkable(&store);
        let before = fs::read(dir.join(EVENTS_FILE)).expect("the log");

        assert!(matches!(
            store.rename(&id, "  "),
            Err(StoreError::Name(NameRefusal::Empty))
        ));
        assert!(matches!(
            store.rename(&id, "two\nlines"),
            Err(StoreError::Name(NameRefusal::Control))
        ));
        assert_eq!(fs::read(dir.join(EVENTS_FILE)).expect("the log"), before);
        store.open(&id).expect("the session was never locked");
    }

    #[test]
    fn a_session_another_process_holds_is_not_renamed() {
        let (_home, store) = store();
        let (id, dir) = forkable(&store);
        let held = store.open(&id).expect("open");
        let before = fs::read(dir.join(EVENTS_FILE)).expect("the log");

        assert!(matches!(
            store.rename(&id, "a name"),
            Err(StoreError::SessionLocked { .. })
        ));
        assert_eq!(fs::read(dir.join(EVENTS_FILE)).expect("the log"), before);
        drop(held);
    }

    #[test]
    fn a_session_that_never_started_is_not_renamed() {
        let (_home, store) = store();
        let (id, dir) = leftover(&store);
        assert!(matches!(
            store.rename(&id, "a name"),
            Err(StoreError::NotInitialized(_))
        ));
        assert!(!dir.join(EVENTS_FILE).exists(), "nothing was written");
        assert!(matches!(
            store.rename(&SessionId::from("nope"), "a name"),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn a_torn_tail_is_repaired_before_a_rename_follows_it() {
        let (_home, store) = store();
        let (id, dir) = forkable(&store);
        append(&dir, br#"{"seq":11,"type":"user.mess"#);

        store.rename(&id, "after the tear").expect("a rename");

        let events = store.committed(&id).expect("a log that parses");
        assert_eq!(events.len(), 11);
        assert_eq!(events[10].seq, Some(11));
        assert!(matches!(
            events[10].payload,
            EventPayload::SessionRenamed { .. }
        ));
    }

    #[test]
    fn a_fork_keeps_the_name_its_source_had_at_the_turn() {
        let (_home, store) = store();
        let (id, _dir) = forkable(&store);
        store.rename(&id, "the name").expect("a rename");

        let forked = store.fork(&id, None).expect("a fork");

        let meta = store.open(&forked.id).expect("open the fork").meta();
        assert_eq!(meta.title.as_deref(), Some("the name"));
        assert!(meta.forked_from.is_some());
    }

    /// A session that opened with one prompt and then sent a request with another,
    /// the way a hook that replaces the prompt leaves it: the second is named only
    /// by the hash on the request.
    fn hooked(store: &SessionStore, store_the_prompt: bool) -> SessionId {
        let (id, dir) = leftover(store);
        let opening = blob(&dir, "the opening prompt");
        let sent = if store_the_prompt {
            blob(&dir, "the prompt a hook put there")
        } else {
            format!("sha256:{}", sha256_hex(b"the prompt a hook put there"))
        };
        let records = [
            serde_json::json!({"type": "session.created", "schema_version": 1,
                "session_id": id, "depth": 0, "cwd": "/work", "model": "m", "provider": "p",
                "api": "chat_completions", "executor": "none", "servo_version": "0.0.0",
                "plugins": [], "system_prompt_sha256": "abc", "system_prompt_blob": opening}),
            serde_json::json!({"type": "user.message", "msg_id": "msg_1",
                "content": [{"type": "text", "text": "ask"}]}),
            serde_json::json!({"type": "turn.started", "turn_id": "turn_2"}),
            serde_json::json!({"type": "model.request", "turn_id": "turn_2", "req_id": "req_3",
                "attempt": 1, "provider": "p", "api": "chat_completions",
                "encoder_version": 1, "model": "m", "message_ids": ["msg_1"], "params": {},
                "system_prompt_sha256": sent.trim_start_matches("sha256:"),
                "body_sha256": "def", "body_len": 1}),
            serde_json::json!({"type": "turn.finished", "turn_id": "turn_2", "reason": "completed"}),
        ];
        let events: Vec<Event> = records
            .into_iter()
            .enumerate()
            .map(|(index, mut record)| {
                record["seq"] = serde_json::json!(index + 1);
                record["ts"] = serde_json::json!("2026-12-18T10:00:00.000Z");
                serde_json::from_value(record).expect("a record")
            })
            .collect();
        append(&dir, &jsonl(&events));
        id
    }

    /// A session whose first result named its saved output by the whole path into
    /// the session, the way a log from before `$SESSION` naming does.
    fn absolute_spill(store: &SessionStore, inline: impl Fn(&Path) -> String) -> SessionId {
        let (id, dir) = leftover(store);
        let prompt = blob(&dir, "the prompt");
        fs::create_dir_all(dir.join(OUTPUTS_DIR)).expect("outputs");
        let spill = dir.join(OUTPUTS_DIR).join("call_1.txt");
        fs::write(&spill, "full output").expect("a spill");
        let records = [
            serde_json::json!({"type": "session.created", "schema_version": 1,
                "session_id": id, "depth": 0, "cwd": "/work", "model": "m", "provider": "p",
                "api": "chat_completions", "executor": "none", "servo_version": "0.0.0",
                "plugins": [], "system_prompt_sha256": "abc", "system_prompt_blob": prompt}),
            serde_json::json!({"type": "user.message", "msg_id": "msg_1",
                "content": [{"type": "text", "text": "first"}]}),
            serde_json::json!({"type": "turn.started", "turn_id": "turn_2"}),
            serde_json::json!({"type": "tool.finished", "call_id": "call_1", "exit_code": 0,
                "timed_out": false, "interrupted": false, "shell_reset": false,
                "duration_ms": 1, "output_inline": inline(&spill),
                "output_path": spill.display().to_string(), "output_bytes": 11,
                "output_lines": 1, "binary": false}),
            serde_json::json!({"type": "turn.finished", "turn_id": "turn_2", "reason": "completed"}),
        ];
        let events: Vec<Event> = records
            .into_iter()
            .enumerate()
            .map(|(index, mut record)| {
                record["seq"] = serde_json::json!(index + 1);
                record["ts"] = serde_json::json!("2026-12-18T10:00:00.000Z");
                serde_json::from_value(record).expect("a record")
            })
            .collect();
        append(&dir, &jsonl(&events));
        id
    }

    /// The words the model read name the source's file, and they cannot be changed
    /// without changing the request they were sent in, so a fork would copy the file
    /// and still send the model to the source's. It is refused, and nothing is made.
    #[test]
    fn a_log_that_names_its_saved_output_by_full_path_is_not_forked() {
        let (_home, store) = store();
        let source = absolute_spill(&store, |spill| {
            format!("output omitted; full output: {}", spill.display())
        });
        let before = fs::read_dir(store.root()).expect("the store").count();

        match store.fork(&source, None) {
            Err(StoreError::Fork {
                refusal: ForkRefusal::AbsoluteSpill { path },
                ..
            }) => assert!(path.ends_with("outputs/call_1.txt"), "{path:?}"),
            other => panic!("expected the full path to be refused, got {other:?}"),
        }
        assert_eq!(
            fs::read_dir(store.root()).expect("the store").count(),
            before,
            "no directory was made"
        );
    }

    /// The same result named through `$SESSION`, as every current log does, forks.
    #[test]
    fn a_log_that_names_its_saved_output_through_session_is_forked() {
        let (_home, store) = store();
        let source = absolute_spill(&store, |_| {
            "output omitted; full output: $SESSION/outputs/call_1.txt".to_owned()
        });

        let forked = store.fork(&source, None).expect("a fork");

        assert!(
            store
                .dir(&forked.id)
                .expect("the fork's directory")
                .join(OUTPUTS_DIR)
                .join("call_1.txt")
                .is_file()
        );
    }

    #[test]
    fn a_fork_holds_the_prompt_a_request_names_by_its_hash() {
        let (_home, store) = store();
        let source = hooked(&store, true);

        let forked = store.fork(&source, None).expect("a fork");

        let hash = sha256_hex(b"the prompt a hook put there");
        let copied = store
            .dir(&forked.id)
            .expect("the fork's directory")
            .join(BLOBS_DIR)
            .join(hash.as_str());
        assert_eq!(
            fs::read(copied).expect("the prompt is in the fork"),
            b"the prompt a hook put there"
        );
    }

    #[test]
    fn a_request_whose_prompt_is_gone_makes_no_fork() {
        let (_home, store) = store();
        let source = hooked(&store, false);
        let before = fs::read_dir(store.root()).expect("the store").count();

        match store.fork(&source, None) {
            Err(StoreError::Fork {
                refusal: ForkRefusal::Missing { path },
                ..
            }) => assert!(path.ends_with(sha256_hex(b"the prompt a hook put there").as_str())),
            other => panic!("expected a missing prompt, got {other:?}"),
        }
        assert_eq!(
            fs::read_dir(store.root()).expect("the store").count(),
            before,
            "no directory was made"
        );
    }

    /// The index goes first: whatever can fail there leaves a directory with no log,
    /// which is what a discard takes back, and not a session nobody was told of.
    #[test]
    fn a_fork_whose_index_cannot_be_written_has_no_log() {
        let dir = tempfile::tempdir().expect("a directory");
        fs::create_dir(dir.path().join(META_FILE)).expect("a blocker");
        let id = SessionId::from("fork");
        let events = vec![created(&id, "/work")];

        let records = events.iter().map(LogRecord::Event).collect::<Vec<_>>();
        let failed = publish_fork(
            dir.path(),
            &rebuild_meta(&id, &events).0,
            &records,
            SyncMode::Data,
        );

        assert!(failed.is_err());
        assert!(
            !dir.path().join(EVENTS_FILE).exists(),
            "the log was not published"
        );
    }

    #[test]
    fn a_published_fork_has_its_index_and_its_log() {
        let dir = tempfile::tempdir().expect("a directory");
        let id = SessionId::from("fork");
        let events = vec![created(&id, "/work"), user(2, "hello")];

        let records = events.iter().map(LogRecord::Event).collect::<Vec<_>>();
        publish_fork(
            dir.path(),
            &rebuild_meta(&id, &events).0,
            &records,
            SyncMode::Data,
        )
        .expect("published");

        assert!(dir.path().join(META_FILE).is_file());
        assert_eq!(
            fs::read(dir.path().join(EVENTS_FILE)).expect("the log"),
            jsonl(&events)
        );
    }

    #[test]
    fn a_fork_cancels_only_the_questions_its_source_left_pending() {
        let (_home, store) = store();
        let (source, dir) = forkable(&store);
        let open = EventPayload::QuestionRequested {
            question_id: servo_agent_sdk::QuestionId::from("q_1"),
            call_id: CallId::from("call_1"),
            question: "which branch?".to_owned(),
            title: None,
            choices: Vec::new(),
            multiple: false,
        };
        let settled = EventPayload::QuestionResolved {
            question_id: servo_agent_sdk::QuestionId::from("q_2"),
            outcome: servo_agent_sdk::QuestionOutcome::Declined,
        };
        let asked = EventPayload::QuestionRequested {
            question_id: servo_agent_sdk::QuestionId::from("q_2"),
            call_id: CallId::from("call_1"),
            question: "which port?".to_owned(),
            title: None,
            choices: Vec::new(),
            multiple: false,
        };
        let extra = [
            Event::committed(11, "2026-12-18T10:00:11.000Z", open),
            Event::committed(12, "2026-12-18T10:00:12.000Z", asked),
            Event::committed(13, "2026-12-18T10:00:13.000Z", settled),
        ];
        append(&dir, &jsonl(&extra));

        let forked = store.fork(&source, None).expect("a fork");
        let events = store.committed(&forked.id).expect("the fork's log");
        let (last, earlier) = events.split_last().expect("records");
        assert!(matches!(
            &earlier.last().expect("a copied record").payload,
            EventPayload::QuestionResolved {
                question_id,
                outcome: servo_agent_sdk::QuestionOutcome::Declined,
            } if question_id.as_str() == "q_2"
        ));
        assert!(matches!(
            &last.payload,
            EventPayload::QuestionResolved {
                question_id,
                outcome: servo_agent_sdk::QuestionOutcome::Cancelled,
            } if question_id.as_str() == "q_1"
        ));
        assert_eq!(last.seq, Some(14), "the fork numbers its own repair next");
        let source_events = store.committed(&source).expect("the source's log");
        assert_eq!(source_events.len(), 13, "the source stays as it was");
    }

    #[test]
    fn a_fork_copies_the_log_up_to_a_turn_and_leaves_the_source_alone() {
        let (_home, store) = store();
        let (source, from_dir) = forkable(&store);
        let before = fs::read(from_dir.join(EVENTS_FILE)).expect("the source log");

        let forked = store.fork(&source, Some(1)).expect("a fork");
        assert_eq!(
            fs::read(from_dir.join(EVENTS_FILE)).expect("the source log"),
            before,
            "the source's log is not written"
        );
        assert_eq!(forked.reason, TurnReason::Completed);
        assert_eq!(
            forked.from,
            ForkedFrom {
                session_id: source.clone(),
                turn: 1,
                seq: 6,
            },
            "the model change after turn 1 is kept, the second question is not"
        );

        let dir = store.dir(&forked.id).expect("the fork's directory");
        let source_events = store.committed(&source).expect("the source");
        let events = store.committed(&forked.id).expect("the fork");
        assert_eq!(events.len(), 6);
        match &events[0].payload {
            EventPayload::SessionCreated {
                session_id,
                forked_from,
                parent_id,
                depth,
                ..
            } => {
                assert_eq!(session_id, &forked.id);
                assert_eq!(forked_from.as_ref(), Some(&forked.from));
                assert_eq!((parent_id, *depth), (&None, 0));
            }
            other => panic!("the fork starts with {other:?}"),
        }
        assert_eq!(events[0].seq, source_events[0].seq);
        assert_eq!(events[0].ts, source_events[0].ts);
        let spill = dir.join(OUTPUTS_DIR).join("call_1.txt");
        for (copy, original) in events.iter().zip(&source_events).skip(1) {
            match (&copy.payload, &original.payload) {
                (
                    EventPayload::ToolFinished {
                        output_path: Some(copied),
                        ..
                    },
                    EventPayload::ToolFinished { .. },
                ) => assert_eq!(copied, &spill.display().to_string()),
                _ => assert_eq!(copy, original, "kept as it was"),
            }
        }
        assert_eq!(
            fs::read_to_string(&spill).expect("the spill"),
            "full output"
        );
        let prompt = events[0].payload.clone();
        let EventPayload::SessionCreated {
            system_prompt_blob, ..
        } = prompt
        else {
            unreachable!()
        };
        assert_eq!(
            read_blob_in(&dir, &system_prompt_blob).expect("the prompt blob"),
            b"the prompt"
        );
        assert!(
            !dir.join(BLOBS_DIR)
                .join(sha256_hex(b"the reply").as_str())
                .exists(),
            "a blob only a later turn cites is not copied"
        );
        for file in [
            dir.join(BLOBS_DIR).join(sha256_hex(b"the prompt").as_str()),
            spill,
        ] {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&file).expect("a copy").permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", file.display());
        }
        assert!(!dir.join(format!("{EVENTS_FILE}.tmp")).exists());
    }

    /// A source whose person ran a command between two turns: the first turn's
    /// fork keeps that command's records, and its saved output is a file the
    /// result names.
    fn forkable_with_a_persons_command(store: &SessionStore) -> (SessionId, PathBuf, PathBuf) {
        let (id, dir) = leftover(store);
        let prompt = blob(&dir, "the prompt");
        fs::create_dir_all(dir.join(OUTPUTS_DIR)).expect("outputs");
        let spill = dir.join(OUTPUTS_DIR).join("bash-1.txt");
        fs::write(&spill, "everything the command printed").expect("a spill");
        let records = [
            serde_json::json!({"type": "session.created", "schema_version": 1,
                "session_id": id, "depth": 0, "cwd": "/work", "model": "m", "provider": "p",
                "api": "chat_completions", "executor": "none", "servo_version": "0.0.0",
                "plugins": [], "system_prompt_sha256": "abc", "system_prompt_blob": prompt}),
            serde_json::json!({"type": "user.message", "msg_id": "msg_1",
                "content": [{"type": "text", "text": "first"}]}),
            serde_json::json!({"type": "turn.started", "turn_id": "turn_2"}),
            serde_json::json!({"type": "turn.finished", "turn_id": "turn_2", "reason": "completed"}),
            serde_json::json!({"type": "shell.started", "shell_id": "shell_3",
                "command": "make", "timeout_s": 120}),
            serde_json::json!({"type": "shell.finished", "shell_id": "shell_3", "msg_id": "msg_4",
                "command": "make", "exit_code": 0, "timed_out": false, "interrupted": false,
                "duration_ms": 1, "output_inline": "cut; full output: $SESSION/outputs/bash-1.txt",
                "output_path": spill.display().to_string(), "output_bytes": 30,
                "output_lines": 1, "binary": false}),
            serde_json::json!({"type": "user.message", "msg_id": "msg_5",
                "content": [{"type": "text", "text": "second"}]}),
        ];
        let events: Vec<Event> = records
            .into_iter()
            .enumerate()
            .map(|(index, mut record)| {
                record["seq"] = serde_json::json!(index + 1);
                record["ts"] = serde_json::json!(format!("2026-12-18T10:00:{index:02}.000Z"));
                serde_json::from_value(record).expect("a record")
            })
            .collect();
        append(&dir, &jsonl(&events));
        (id, dir, spill)
    }

    /// The command's records go with the turn they follow, and so does the file its
    /// result tells the model to read: the fork holds its own copy and the record
    /// names it, or the fork's model would be sent to a file that is not there.
    #[test]
    fn a_fork_copies_the_saved_output_of_a_persons_command() {
        let (_home, store) = store();
        let (source, _dir, _spill) = forkable_with_a_persons_command(&store);

        let forked = store.fork(&source, Some(1)).expect("a fork");
        let events = store.committed(&forked.id).expect("the fork");
        let copy = store
            .dir(&forked.id)
            .expect("the fork's directory")
            .join(OUTPUTS_DIR)
            .join("bash-1.txt");
        assert_eq!(events.len(), 6, "the command's two records are kept");
        assert!(
            matches!(
                &events[5].payload,
                EventPayload::ShellFinished { output_path: Some(path), .. }
                    if path == &copy.display().to_string()
            ),
            "the record names the fork's copy: {:?}",
            events[5]
        );
        assert_eq!(
            fs::read_to_string(&copy).expect("the copy"),
            "everything the command printed"
        );
    }

    /// A source that lost the file its result cites cannot be copied whole, for a
    /// person's command as for a model's.
    #[test]
    fn a_fork_is_refused_when_a_persons_command_lost_its_saved_output() {
        let (_home, store) = store();
        let (source, _dir, spill) = forkable_with_a_persons_command(&store);
        fs::remove_file(&spill).expect("lose the spill");
        assert!(matches!(
            store.fork(&source, Some(1)),
            Err(StoreError::Fork {
                refusal: ForkRefusal::Missing { .. },
                ..
            })
        ));
    }

    #[test]
    fn a_fork_is_listed_with_its_lineage_and_opens_on_its_own() {
        let (_home, store) = store();
        let (source, _) = forkable(&store);
        let forked = store.fork(&source, None).expect("a fork");
        assert_eq!(forked.from.turn, 2);

        let meta = read_meta(&store.dir(&forked.id).expect("dir")).expect("the index");
        assert_eq!(meta.forked_from.as_ref(), Some(&forked.from));
        assert_eq!(meta.title.as_deref(), Some("first"));
        assert_eq!(meta.model, "other");
        assert_eq!(meta.status, SessionStatus::Idle);

        let open = store.open(&forked.id).expect("the fork opens");
        assert_eq!(open.meta().forked_from.as_ref(), Some(&forked.from));
        drop(open);
        fs::remove_file(store.dir(&forked.id).expect("dir").join(META_FILE)).expect("drop meta");
        let rebuilt = store.open(&forked.id).expect("the fork opens");
        assert_eq!(
            rebuilt.meta().forked_from.as_ref(),
            Some(&forked.from),
            "the lineage is rebuilt from the fork's own log"
        );
        let listed = store.list(None).expect("a listing");
        assert_eq!(listed.entries.len(), 2);
    }

    #[test]
    fn a_running_source_is_forked_without_waiting_for_its_lock() {
        let (_home, store) = store();
        let (source, _) = forkable(&store);
        let held = store.open(&source).expect("the source is open elsewhere");
        let forked = store.fork(&source, None).expect("forked while locked");
        let open = store.open(&forked.id).expect("the fork takes its own lock");
        assert!(matches!(
            store.open(&source),
            Err(StoreError::SessionLocked { .. })
        ));
        drop((held, open));
    }

    #[test]
    fn a_fork_of_a_fork_names_its_own_source() {
        let (_home, store) = store();
        let (source, _) = forkable(&store);
        let first = store.fork(&source, None).expect("a fork");
        let second = store.fork(&first.id, Some(1)).expect("a fork of the fork");
        assert_eq!(second.from.session_id, first.id);
        let events = store.committed(&second.id).expect("the second fork");
        let spill = store
            .dir(&second.id)
            .expect("dir")
            .join(OUTPUTS_DIR)
            .join("call_1.txt");
        assert!(events.iter().any(|event| matches!(
            &event.payload,
            EventPayload::ToolFinished { output_path: Some(path), .. }
                if path == &spill.display().to_string()
        )));
    }

    #[test]
    fn a_child_is_not_forked() {
        let (_home, store) = store();
        let (parent, _) = forkable(&store);
        let (child, dir) = leftover(&store);
        append(
            &dir,
            &jsonl(&[spawned(&child, "/work", Some(&parent), 1), user(2, "task")]),
        );
        assert!(matches!(
            store.fork(&child, None),
            Err(StoreError::Fork {
                refusal: ForkRefusal::Child,
                ..
            })
        ));
        assert_eq!(store.list(None).expect("a listing").entries.len(), 2);
    }

    #[test]
    fn a_source_missing_a_cited_file_makes_no_fork() {
        let (_home, store) = store();
        let (source, dir) = forkable(&store);
        fs::remove_file(dir.join(OUTPUTS_DIR).join("call_1.txt")).expect("lose the spill");
        match store.fork(&source, None) {
            Err(
                error @ StoreError::Fork {
                    refusal: ForkRefusal::Missing { .. },
                    ..
                },
            ) => assert!(
                error.to_string().contains("call_1.txt is missing"),
                "{error}"
            ),
            other => panic!("expected a refusal, got {other:?}"),
        }
        let sessions = fs::read_dir(store.root()).expect("the store").count();
        assert_eq!(sessions, 1, "no directory was made for the fork");
    }

    #[test]
    fn sources_that_cannot_be_forked_are_refused() {
        let (_home, store) = store();
        assert!(matches!(
            store.fork(&SessionId::from("01NOPE"), None),
            Err(StoreError::NotFound(_))
        ));
        assert!(matches!(
            store.fork(&SessionId::from("../x"), None),
            Err(StoreError::InvalidId(_))
        ));
        let (never, _) = leftover(&store);
        assert!(matches!(
            store.fork(&never, None),
            Err(StoreError::NotInitialized(_))
        ));
        let (corrupt, dir) = leftover(&store);
        append(&dir, b"{not json}\n");
        assert!(matches!(
            store.fork(&corrupt, None),
            Err(StoreError::Corrupt { .. })
        ));
        let (idle, dir) = leftover(&store);
        append(&dir, &jsonl(&[created(&idle, "/work"), user(2, "hi")]));
        match store.fork(&idle, None) {
            Err(
                error @ StoreError::Fork {
                    refusal: ForkRefusal::NoFinishedTurn,
                    ..
                },
            ) => assert_eq!(
                error.to_string(),
                format!("cannot fork {idle}: it has no finished turn to fork")
            ),
            other => panic!("expected a refusal, got {other:?}"),
        }
        let (bad_blob, dir) = forkable(&store);
        let mut events = store.committed(&bad_blob).expect("a log");
        if let EventPayload::SessionCreated {
            system_prompt_blob, ..
        } = &mut events[0].payload
        {
            *system_prompt_blob = BlobRef::new("sha256:../../x");
        }
        fs::write(dir.join(EVENTS_FILE), jsonl(&events)).expect("rewrite");
        assert!(matches!(
            store.fork(&bad_blob, None),
            Err(StoreError::InvalidBlob(_))
        ));
    }

    #[test]
    fn a_symlink_in_place_of_a_cited_file_is_missing() {
        let (home, store) = store();
        let (source, dir) = forkable(&store);
        let spill = dir.join(OUTPUTS_DIR).join("call_1.txt");
        fs::remove_file(&spill).expect("remove");
        let outside = home.path().join("outside.txt");
        fs::write(&outside, "elsewhere").expect("outside");
        std::os::unix::fs::symlink(&outside, &spill).expect("a symlink");
        assert!(
            matches!(
                store.fork(&source, None),
                Err(StoreError::Fork {
                    refusal: ForkRefusal::Missing { .. },
                    ..
                })
            ),
            "a symlink is not a file the source saved"
        );
        assert_eq!(fs::read_dir(store.root()).expect("the store").count(), 1);
    }

    #[test]
    fn a_copy_that_fails_takes_the_new_directory_with_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_home, store) = store();
        let (source, dir) = forkable(&store);
        // A file that is there but cannot be read fails the copy, which comes
        // after the fork's directory is made.
        let spill = dir.join(OUTPUTS_DIR).join("call_1.txt");
        fs::set_permissions(&spill, fs::Permissions::from_mode(0o000)).expect("chmod");
        let result = store.fork(&source, None);
        fs::set_permissions(&spill, fs::Permissions::from_mode(0o600)).expect("chmod back");
        assert!(matches!(result, Err(StoreError::Io { .. })), "{result:?}");
        assert_eq!(
            fs::read_dir(store.root()).expect("the store").count(),
            1,
            "the half-made fork is gone"
        );
    }

    #[test]
    fn only_a_path_into_the_sources_own_outputs_is_a_spill() {
        let id = SessionId::from("01S");
        assert_eq!(
            spill_file("/h/sessions/01S/outputs/bash-1.txt", &id),
            Some("bash-1.txt")
        );
        assert_eq!(
            spill_file("/other/01S/outputs/bash-1.txt", &id),
            Some("bash-1.txt")
        );
        assert_eq!(spill_file("/h/sessions/01T/outputs/bash-1.txt", &id), None);
        assert_eq!(spill_file("/h/sessions/01S/blobs/bash-1.txt", &id), None);
        assert_eq!(spill_file("bash-1.txt", &id), None);
        assert_eq!(spill_file("/", &id), None);
    }
}
