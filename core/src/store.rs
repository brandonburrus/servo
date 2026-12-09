//! The session store: one directory per session, on disk, shared by every
//! surface.
//!
//! The layout is in `spec/tech-spec.md`:
//!
//! ```text
//! <home>/sessions/<ulid>/
//!   meta.json              # the index: what `session ls` reads
//!   events.jsonl           # append-only event log, the source of truth
//!   lock                   # flock held by the one process that may write
//!   blobs/<sha256>         # content-addressed payloads
//!   outputs/<call_id>.txt  # full bash output the log truncated
//! ```
//!
//! Two rules shape everything here. The log is authoritative, so `meta.json` is
//! rebuilt from it whenever it is missing or unreadable. And a session has one
//! writer, so the lock is taken before anything is read or repaired: a second
//! process opening the session learns who has it instead of interleaving with it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use servo_protocol::{
    BlobRef, ContentPart, Event, EventPayload, SessionId, SessionMeta, SessionStatus, TurnReason,
};

use crate::clock::utc_now;
use crate::events::EventSink;
use crate::fold::fold;
use crate::hash::sha256_hex;
use crate::recover::StoredLog;

/// The index file, rewritten atomically as a session's title or status changes.
pub const META_FILE: &str = "meta.json";
/// The append-only log: one committed event per line.
pub const EVENTS_FILE: &str = "events.jsonl";
/// The file holding the writer's pid, and the `flock` that makes it exclusive.
pub const LOCK_FILE: &str = "lock";
/// Content-addressed payloads, one file per sha256.
pub const BLOBS_DIR: &str = "blobs";
/// Full command output, one file per call.
pub const OUTPUTS_DIR: &str = "outputs";

/// The longest title a listing shows, in characters.
const TITLE_CHARS: usize = 60;

/// What went wrong reaching a session's directory.
#[derive(Debug)]
pub enum StoreError {
    /// There is no directory for this id.
    NotFound(SessionId),
    /// Another process holds the lock.
    SessionLocked {
        id: SessionId,
        /// Who held it, when the holder had written its pid.
        pid: Option<u32>,
    },
    /// Nothing in this directory to resume.
    NothingToResume(String),
    /// A file exists but does not say what it should.
    Corrupt { path: PathBuf, reason: String },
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
            Self::SessionLocked { id, pid: Some(pid) } => {
                write!(
                    f,
                    "session {id} is open in another servo process (pid {pid})"
                )
            }
            Self::SessionLocked { id, pid: None } => {
                write!(f, "session {id} is open in another servo process")
            }
            Self::NothingToResume(cwd) => write!(f, "no stored session in {cwd}"),
            Self::Corrupt { path, reason } => write!(f, "{}: {reason}", path.display()),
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

impl SessionStore {
    /// A store at `<home>/sessions`, the layout `SERVO_HOME` names.
    #[must_use]
    pub fn new(home: impl AsRef<Path>) -> Self {
        Self::at(home.as_ref().join("sessions"))
    }

    /// A store whose root is the sessions directory itself.
    #[must_use]
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The directory holding every session.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The directory for one session, whether or not it exists.
    #[must_use]
    pub fn dir(&self, id: &SessionId) -> PathBuf {
        self.root.join(id.as_str())
    }

    /// Make a session directory and take its lock.
    pub fn create(&self, new: NewSession) -> Result<OpenSession, StoreError> {
        let id = crate::id::new_session_id();
        let dir = self.dir(&id);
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
            parent_id: None,
            status: SessionStatus::Idle,
            servo_version: new.servo_version,
        };
        write_meta(&dir, &meta)?;

        Ok(OpenSession {
            dir,
            meta: Arc::new(Mutex::new(meta)),
            events: Vec::new(),
            dropped_bytes: 0,
            _lock: lock,
        })
    }

    /// Take the lock on an existing session and read its log.
    ///
    /// The tail of the log is repaired here, before anyone can append to it: a
    /// half-written final line is dropped rather than folded into the session.
    pub fn open(&self, id: &SessionId) -> Result<OpenSession, StoreError> {
        let dir = self.dir(id);
        if !dir.is_dir() {
            return Err(StoreError::NotFound(id.clone()));
        }

        let lock = self.lock(id, &dir)?;
        let (events, dropped_bytes) = scan(&dir)?;

        let meta = match read_meta(&dir) {
            Ok(meta) if meta.id == *id => meta,
            // Missing or unreadable: the log is the truth, so rebuild from it.
            _ => {
                let meta = rebuild_meta(id, &events);
                write_meta(&dir, &meta)?;
                meta
            }
        };

        Ok(OpenSession {
            dir,
            meta: Arc::new(Mutex::new(meta)),
            events,
            dropped_bytes,
            _lock: lock,
        })
    }

    /// The newest session started in `cwd`, which is what `--resume` means.
    pub fn latest_in(&self, cwd: &str) -> Result<SessionId, StoreError> {
        self.list(Some(cwd))?
            .into_iter()
            .next()
            .map(|meta| meta.id)
            .ok_or_else(|| StoreError::NothingToResume(cwd.to_owned()))
    }

    /// Every session, newest activity first.
    ///
    /// `cwd` restricts the listing to sessions started in that directory. A
    /// session whose `meta.json` is unreadable is rebuilt from its log rather
    /// than left out, because a listing is where a person goes to find it.
    pub fn list(&self, cwd: Option<&str>) -> Result<Vec<SessionMeta>, StoreError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(StoreError::io(&self.root, error)),
        };

        let mut metas = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| StoreError::io(&self.root, error))?;
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let id = SessionId::from(entry.file_name().to_string_lossy().into_owned());
            let meta = match read_meta(&dir) {
                Ok(meta) if meta.id == id => meta,
                _ => {
                    // Rebuilding here also repairs the index, so the next
                    // listing does not have to read the log again. The log
                    // itself is only read: this listing holds no lock, and the
                    // session may be one another process is still writing to.
                    let events = read_log(&dir)?.events;
                    let meta = rebuild_meta(&id, &events);
                    if !events.is_empty() {
                        let _ = write_meta(&dir, &meta);
                    }
                    meta
                }
            };
            if cwd.is_none_or(|cwd| meta.cwd == cwd) {
                metas.push(meta);
            }
        }

        metas.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(b.id.cmp(&a.id)));
        Ok(metas)
    }

    fn make_dirs(&self, dir: &Path) -> Result<(), StoreError> {
        for sub in [
            dir.to_path_buf(),
            dir.join(BLOBS_DIR),
            dir.join(OUTPUTS_DIR),
        ] {
            fs::create_dir_all(&sub).map_err(|error| StoreError::io(&sub, error))?;
        }
        Ok(())
    }

    /// Take the exclusive lock, or say who has it.
    ///
    /// The pid is written after the lock is held, so a process that reads the
    /// file is reading the current holder's and not a crashed process's.
    fn lock(&self, id: &SessionId, dir: &Path) -> Result<Flock<File>, StoreError> {
        let path = dir.join(LOCK_FILE);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|error| StoreError::io(&path, error))?;

        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(mut lock) => {
                // The pid lands after the lock, so whatever a reader sees is the
                // holder's, not a stale number from a process that died.
                let _ = lock.set_len(0);
                let _ = write!(lock, "{}", std::process::id());
                let _ = lock.flush();
                Ok(lock)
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

/// A session this process may write: the lock is held for as long as this lives.
#[derive(Debug)]
pub struct OpenSession {
    dir: PathBuf,
    meta: Arc<Mutex<SessionMeta>>,
    events: Vec<Event>,
    dropped_bytes: u64,
    /// Dropped last: the lock is released after everything else is gone.
    _lock: Flock<File>,
}

impl OpenSession {
    /// The session's directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The index entry as it stands now.
    #[must_use]
    pub fn meta(&self) -> SessionMeta {
        self.meta
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every committed event the log held when it was opened.
    #[must_use]
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// Bytes dropped from a torn final line, which the caller tells a person.
    #[must_use]
    pub fn dropped_bytes(&self) -> u64 {
        self.dropped_bytes
    }

    /// The log as found, in the shape a resume takes.
    #[must_use]
    pub fn log(&self) -> StoredLog {
        StoredLog {
            events: self.events.clone(),
            dropped_bytes: self.dropped_bytes,
        }
    }

    /// The sink the session writes through: append and fsync the log, keep the
    /// index current, then hand the event to the frontend.
    pub fn sink(self: &Arc<Self>, forward: Arc<dyn EventSink>) -> Arc<dyn EventSink> {
        Arc::new(LogSink {
            dir: self.dir.clone(),
            meta: Arc::clone(&self.meta),
            forward,
        })
    }

    /// Store a payload under its own hash, and say where it is.
    ///
    /// Writing the same bytes twice is not an error and not a second copy: the
    /// name is the content.
    pub fn write_blob(&self, bytes: &[u8]) -> Result<BlobRef, StoreError> {
        let hash = sha256_hex(bytes);
        let path = self.dir.join(BLOBS_DIR).join(hash.as_str());
        if !path.exists() {
            let dir = self.dir.join(BLOBS_DIR);
            fs::create_dir_all(&dir).map_err(|error| StoreError::io(&dir, error))?;
            let temp = path.with_extension("tmp");
            fs::write(&temp, bytes).map_err(|error| StoreError::io(&temp, error))?;
            fs::rename(&temp, &path).map_err(|error| StoreError::io(&path, error))?;
        }
        Ok(BlobRef::new(format!("sha256:{}", hash.as_str())))
    }

    /// A payload stored by [`OpenSession::write_blob`].
    pub fn read_blob(&self, blob: &BlobRef) -> Result<Vec<u8>, StoreError> {
        let name = blob.as_str().trim_start_matches("sha256:");
        let path = self.dir.join(BLOBS_DIR).join(name);
        fs::read(&path).map_err(|error| StoreError::io(&path, error))
    }

    /// Where full command output goes: `outputs/<call_id>.txt`.
    #[must_use]
    pub fn outputs_dir(&self) -> PathBuf {
        self.dir.join(OUTPUTS_DIR)
    }

    /// Rewrite the index, for fields a caller owns rather than the log.
    pub fn update_meta(&self, change: impl FnOnce(&mut SessionMeta)) -> Result<(), StoreError> {
        let mut guard = self.meta.lock().unwrap_or_else(PoisonError::into_inner);
        let mut meta = guard.clone();
        change(&mut meta);
        write_meta(&self.dir, &meta)?;
        *guard = meta;
        Ok(())
    }
}

/// The store's sink: the log first, the frontend second.
///
/// The log is the record, so it is written and fsynced before anything else sees
/// the event: a frontend that crashes, or a stdout consumer that goes away,
/// cannot cost the session its history. The index is updated after that and its
/// failure is not fatal, because it is rebuildable from the log.
struct LogSink {
    dir: PathBuf,
    meta: Arc<Mutex<SessionMeta>>,
    forward: Arc<dyn EventSink>,
}

impl std::fmt::Debug for LogSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogSink")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

impl LogSink {
    /// Keep `meta.json` current for the events that change it.
    ///
    /// Only turn boundaries are written: those are what a listing shows, and
    /// rewriting the index for every delta would cost more than it says.
    fn note(&self, event: &Event) {
        let status = match &event.payload {
            EventPayload::UserMessage { .. } => None,
            EventPayload::TurnStarted { .. } => Some(SessionStatus::Active),
            EventPayload::TurnFinished { reason, .. } => Some(match reason {
                TurnReason::Completed | TurnReason::Stopped => SessionStatus::Idle,
                TurnReason::Interrupted => SessionStatus::Interrupted,
                TurnReason::Error => SessionStatus::Error,
            }),
            EventPayload::SessionResumed { .. } => None,
            _ => return,
        };
        // An event without a timestamp is not one of ours; `utc_now` covers it
        // so the index never goes backwards in time.
        let now = event.ts.clone().unwrap_or_else(utc_now);
        let title = match &event.payload {
            EventPayload::UserMessage { content, .. } => first_text(content),
            _ => None,
        };
        self.set(|meta| {
            if meta.title.is_none() {
                meta.title = title;
            }
            if let Some(status) = status {
                meta.status = status;
            }
            meta.updated_at = now;
        });
    }

    fn set(&self, change: impl FnOnce(&mut SessionMeta)) {
        let mut guard = self.meta.lock().unwrap_or_else(PoisonError::into_inner);
        let mut meta = guard.clone();
        change(&mut meta);
        if meta == *guard {
            return;
        }
        // A failed index write costs a rebuild, not the session.
        if write_meta(&self.dir, &meta).is_ok() {
            *guard = meta;
        }
    }
}

impl EventSink for LogSink {
    fn write(&self, event: Event) -> io::Result<()> {
        if event.is_committed() {
            let line = serde_json::to_string(&event)
                .map_err(|error| io::Error::other(format!("{error}")))?;
            let path = self.dir.join(EVENTS_FILE);
            let mut log = OpenOptions::new()
                .append(true)
                .create(true)
                .open(&path)
                .map_err(|error| {
                    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
                })?;
            log.write_all(line.as_bytes())?;
            log.write_all(b"\n")?;
            log.sync_data()?;
            self.note(&event);
        }
        self.forward.write(event)
    }
}

/// The first line of a message, shortened, or nothing if it is empty.
fn first_text(content: &[ContentPart]) -> Option<String> {
    let text = content.iter().find_map(|part| match part {
        ContentPart::Text { text } => Some(text.as_str()),
        _ => None,
    })?;
    let first = text.lines().find(|line| !line.trim().is_empty())?.trim();
    if first.chars().count() <= TITLE_CHARS {
        return Some(first.to_owned());
    }
    // An ellipsis says the text goes on; a bare cut looks like a short title.
    let mut title: String = first.chars().take(TITLE_CHARS - 1).collect();
    title.push('…');
    Some(title)
}

/// Read `meta.json`, if it is there and it parses.
fn read_meta(dir: &Path) -> Result<SessionMeta, StoreError> {
    let path = dir.join(META_FILE);
    let bytes = fs::read(&path).map_err(|error| StoreError::io(&path, error))?;
    serde_json::from_slice(&bytes).map_err(|error| StoreError::Corrupt {
        path,
        reason: error.to_string(),
    })
}

/// Write `meta.json` in one step: a reader sees the old file or the new one.
fn write_meta(dir: &Path, meta: &SessionMeta) -> Result<(), StoreError> {
    let path = dir.join(META_FILE);
    let temp = dir.join(format!("{META_FILE}.tmp"));
    let mut bytes = serde_json::to_vec_pretty(meta).map_err(|error| StoreError::Corrupt {
        path: path.clone(),
        reason: error.to_string(),
    })?;
    bytes.push(b'\n');
    fs::write(&temp, &bytes).map_err(|error| StoreError::io(&temp, error))?;
    fs::rename(&temp, &path).map_err(|error| StoreError::io(&path, error))
}

/// The index entry the log implies, for a `meta.json` that is gone or wrong.
fn rebuild_meta(id: &SessionId, events: &[Event]) -> SessionMeta {
    let snapshot = fold(events.to_vec());
    let created_at = events
        .first()
        .and_then(|event| event.ts.clone())
        .unwrap_or_else(utc_now);
    let updated_at = events
        .last()
        .and_then(|event| event.ts.clone())
        .unwrap_or_else(|| created_at.clone());

    let title = events.iter().find_map(|event| match &event.payload {
        EventPayload::UserMessage { content, .. } => first_text(content),
        _ => None,
    });
    let status = match snapshot.turns.last().and_then(|turn| turn.reason) {
        None => SessionStatus::Idle,
        Some(TurnReason::Completed | TurnReason::Stopped) => SessionStatus::Idle,
        Some(TurnReason::Interrupted) => SessionStatus::Interrupted,
        Some(TurnReason::Error) => SessionStatus::Error,
    };

    let info = snapshot.session;
    SessionMeta {
        id: id.clone(),
        cwd: info
            .as_ref()
            .map(|info| info.cwd.clone())
            .unwrap_or_default(),
        title,
        created_at,
        updated_at,
        model: info
            .as_ref()
            .map(|info| info.model.clone())
            .unwrap_or_default(),
        provider: info
            .as_ref()
            .map(|info| info.provider.clone())
            .unwrap_or_default(),
        api: info
            .as_ref()
            .map(|info| info.api.clone())
            .unwrap_or_default(),
        parent_id: None,
        status,
        servo_version: info
            .as_ref()
            .map(|info| info.servo_version.clone())
            .unwrap_or_default(),
    }
}

/// What a log file held, read without changing it.
struct Read {
    /// Every event that parsed, in order, up to the first that did not.
    events: Vec<Event>,
    /// Bytes at the end that were not a complete event.
    dropped: u64,
    /// Bytes that were, which is where a repair truncates to.
    good: u64,
}

/// Read the log, leaving the file alone.
///
/// A crash can leave the last line short of its newline or short of its closing
/// brace, and nothing after the last line that parses is trustworthy. Dropping
/// that tail is a write, though, so it is the caller's decision: reading a log
/// is something a listing does to a session someone else may be writing.
fn read_log(dir: &Path) -> Result<Read, StoreError> {
    let path = dir.join(EVENTS_FILE);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Read {
                events: Vec::new(),
                dropped: 0,
                good: 0,
            });
        }
        Err(error) => return Err(StoreError::io(&path, error)),
    };

    let mut events = Vec::new();
    let mut good = 0;
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        let Some(text) = line.strip_suffix(b"\n") else {
            // No newline: the write was cut off mid-line.
            break;
        };
        match serde_json::from_slice::<Event>(text) {
            Ok(event) => {
                events.push(event);
                good += line.len();
            }
            Err(_) => break,
        }
    }

    Ok(Read {
        events,
        dropped: (bytes.len() - good) as u64,
        good: good as u64,
    })
}

/// Read the log of a session this process holds the lock on, and drop a torn or
/// unparsable tail.
///
/// The count comes back for the caller to report: a resumed session that lost
/// its last record says so rather than pretending the log was whole.
fn scan(dir: &Path) -> Result<(Vec<Event>, u64), StoreError> {
    let read = read_log(dir)?;
    if read.dropped > 0 {
        let path = dir.join(EVENTS_FILE);
        let file = OpenOptions::new()
            .write(true)
            .open(&path)
            .map_err(|error| StoreError::io(&path, error))?;
        file.set_len(read.good)
            .map_err(|error| StoreError::io(&path, error))?;
    }
    Ok((read.events, read.dropped))
}

/// The pid the current lock holder wrote, if it wrote one.
fn read_pid(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use servo_protocol::{CallId, ContentPart, MsgId};

    use super::*;
    use crate::events::DiscardEvents;

    fn store() -> (tempfile::TempDir, SessionStore) {
        let home = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(home.path());
        (home, store)
    }

    fn new_session(cwd: &str) -> NewSession {
        NewSession {
            cwd: cwd.to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat-completions".to_owned(),
            servo_version: "0.0.0".to_owned(),
        }
    }

    fn created(id: &SessionId, cwd: &str) -> Event {
        Event::committed(
            1,
            "2026-12-09T10:00:00.000Z",
            EventPayload::SessionCreated {
                schema_version: 1,
                session_id: id.clone(),
                parent_id: None,
                cwd: cwd.to_owned(),
                model: "m".to_owned(),
                provider: "p".to_owned(),
                api: "chat-completions".to_owned(),
                executor: "none".to_owned(),
                servo_version: "0.0.0".to_owned(),
                plugins: Vec::new(),
                system_prompt_sha256: servo_protocol::Sha256Hex::new("abc"),
                system_prompt_blob: BlobRef::new("sha256:abc"),
            },
        )
    }

    fn user(seq: u64, text: &str) -> Event {
        Event::committed(
            seq,
            "2026-12-09T10:00:01.000Z",
            EventPayload::UserMessage {
                msg_id: MsgId::from(format!("msg_{seq}")),
                content: vec![ContentPart::Text {
                    text: text.to_owned(),
                }],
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

    #[test]
    fn a_created_session_is_readable_from_its_own_index() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let id = open.meta().id.clone();
        drop(open);

        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.meta().cwd, "/work");
        assert!(reopened.events().is_empty());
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
        let open = store.create(new_session("/work")).expect("create");
        let id = open.meta().id.clone();

        match store.open(&id) {
            Err(StoreError::SessionLocked { pid, .. }) => {
                assert_eq!(pid, Some(std::process::id()));
            }
            other => panic!("expected Locked, got {other:?}"),
        }
        // The lock is not sticky: closing the session frees it.
        drop(open);
        store.open(&id).expect("open after release");
    }

    #[test]
    fn a_torn_final_line_is_dropped_and_counted() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        drop(open);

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
    fn an_parsable_prefix_at_eof_is_dropped_too() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        drop(open);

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
    fn a_log_cut_at_any_byte_keeps_only_the_whole_events_before_it() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        drop(open);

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

            let (read, dropped) = scan(&dir).expect("scan");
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
        let open = store.create(new_session("/work")).expect("create");
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        drop(open);

        // A session whose index is gone and whose log ends mid-line, which is
        // what a listing sees when a process died. It holds no lock, so the
        // writer may still be there; dropping the tail is the lock holder's job.
        let torn = jsonl(&[created(&id, "/work"), user(2, "hello")]);
        let cut = torn.len() - 5;
        append(&dir, &torn[..cut]);
        fs::remove_file(dir.join(META_FILE)).expect("remove index");

        let listed = store.list(None).expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].cwd, "/work");
        assert_eq!(
            fs::metadata(dir.join(EVENTS_FILE)).expect("stat").len(),
            cut as u64
        );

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
    fn a_lost_index_is_rebuilt_from_the_log() {
        let (_home, store) = store();
        let open = store.create(new_session("/work")).expect("create");
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        drop(open);

        append(
            &dir,
            &jsonl(&[created(&id, "/work"), user(2, "first line\nsecond")]),
        );
        fs::remove_file(dir.join(META_FILE)).expect("remove index");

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
        let open = store.create(new_session("/work")).expect("create");
        let id = open.meta().id.clone();
        let dir = open.dir().to_path_buf();
        drop(open);

        let long = format!("  {}  \nmore", "x".repeat(80));
        append(&dir, &jsonl(&[created(&id, "/work"), user(2, &long)]));
        fs::remove_file(dir.join(META_FILE)).expect("remove index");

        let meta = store.open(&id).expect("open").meta();
        let title = meta.title.expect("title");
        assert_eq!(title.chars().count(), TITLE_CHARS);
        assert!(title.starts_with('x'));
        assert!(title.ends_with('…'), "{title}");
    }

    #[test]
    fn listing_puts_recent_activity_first_and_filters_by_directory() {
        let (_home, store) = store();
        let here = store.create(new_session("/here")).expect("create");
        let here_id = here.meta().id.clone();
        let dir = here.dir().to_path_buf();
        store
            .create(new_session("/there"))
            .expect("create")
            .update_meta(|meta| meta.updated_at = "2026-12-09T12:00:00.000Z".to_owned())
            .expect("update");
        drop(here);

        append(
            &dir,
            &jsonl(&[created(&here_id, "/here"), user(2, "later")]),
        );
        // The log's timestamp is what a rebuilt index uses.
        fs::remove_file(dir.join(META_FILE)).expect("remove index");

        let all = store.list(None).expect("list");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].cwd, "/there");

        let only_here = store.list(Some("/here")).expect("list");
        assert_eq!(only_here.len(), 1);
        assert_eq!(only_here[0].id, here_id);
        assert_eq!(only_here[0].title.as_deref(), Some("later"));
        assert_eq!(store.latest_in("/here").expect("latest"), here_id);
    }

    #[test]
    fn a_directory_that_was_never_used_has_no_session_to_resume() {
        let (_home, store) = store();
        match store.latest_in("/nowhere") {
            Err(StoreError::NothingToResume(cwd)) => assert_eq!(cwd, "/nowhere"),
            other => panic!("expected NothingToResume, got {other:?}"),
        }
    }

    #[test]
    fn the_log_is_what_the_sink_writes() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let id = open.meta().id.clone();
        let events = open.sink(Arc::new(DiscardEvents));
        events.write(created(&id, "/work")).expect("write");
        events.write(user(2, "hello")).expect("write");

        // The index follows the log as it is written, without reopening.
        let meta = open.meta();
        assert_eq!(meta.title.as_deref(), Some("hello"));
        assert_eq!(meta.updated_at, "2026-12-09T10:00:01.000Z");
        drop(open);

        let reopened = store.open(&id).expect("open");
        assert_eq!(reopened.events().len(), 2);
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
    fn the_index_moves_status_with_the_turn() {
        let (_home, store) = store();
        let open = Arc::new(store.create(new_session("/work")).expect("create"));
        let events = open.sink(Arc::new(DiscardEvents));

        events
            .write(Event::committed(
                2,
                "2026-12-09T10:00:01.000Z",
                EventPayload::TurnStarted {
                    turn_id: servo_protocol::TurnId::from("turn_1"),
                },
            ))
            .expect("write");
        assert_eq!(open.meta().status, SessionStatus::Active);

        events
            .write(Event::committed(
                3,
                "2026-12-09T10:00:02.000Z",
                EventPayload::TurnFinished {
                    turn_id: servo_protocol::TurnId::from("turn_1"),
                    reason: TurnReason::Interrupted,
                    stopped_by: None,
                },
            ))
            .expect("write");
        assert_eq!(open.meta().status, SessionStatus::Interrupted);
    }
}
