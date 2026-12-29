//! What a session used, kept when it goes.
//!
//! A provider bills a session that was deleted all the same, so its counts are written
//! to one file beside the store before its directory is moved away. Nothing that was said
//! is in them. The contract is `spec/tech/usage-records.md`.

use std::collections::{HashMap, HashSet};

use servo_agent_sdk::kept::{self, KeptRequest, KeptUsage};
use servo_agent_sdk::usage_file::{self, SessionUsage};
use servo_agent_sdk::{LOCKS_DIR, ReqId, TurnId, resume};

use super::*;
use crate::metering::left_out;

/// Held while a line is added, by whoever deletes a session.
const LOCK: &str = "usage.lock";

/// How long to wait for another process to add its line.
const PATIENCE: Duration = Duration::from_secs(5);

impl SessionStore {
    /// Save what the session `id` used beside its log, for a report to read without
    /// the log. The caller holds the session's lock, so the log cannot change under it.
    ///
    /// A session that sent nothing saves an empty list. A log that cannot be read
    /// leaves no file, so the report reads it and says what is wrong with it.
    pub fn save_usage(&self, id: &SessionId) -> Result<(), StoreError> {
        save_usage(&self.dir(id)?)
    }

    /// Save what the session `id` used beside its log when no process holds it.
    ///
    /// Takes the lock without waiting. An open session, a log that cannot be read, or a
    /// summary that cannot be written leaves the store as it was.
    pub fn save_usage_if_closed(&self, id: &SessionId) -> Result<(), StoreError> {
        let dir = self.dir(id)?;
        if !dir.is_dir() {
            return Err(StoreError::NotFound(id.clone()));
        }
        let lock = self.try_lock(id, &dir)?;
        if crate::storage::going(self).contains(id) {
            return Err(StoreError::NotFound(id.clone()));
        }
        let saved = save_usage(&dir);
        drop(lock);
        saved
    }
}

impl OpenSession {
    /// Save what this session used beside its log, while this handle still holds its
    /// lock, so a report can read the summary instead of the whole log.
    pub fn save_usage(&self) -> Result<(), StoreError> {
        save_usage(&self.dir)
    }
}

/// Write what the session in `dir` used beside its log.
pub(crate) fn save_usage(dir: &Path) -> Result<(), StoreError> {
    let read = match read_log(dir) {
        Ok(read) => read,
        Err(error) => {
            discard_usage(dir);
            return Err(error);
        }
    };
    // A report of the log leaves out the estimate for a request whose process was
    // killed; that estimate appears only when a resume or deletion adds it. The
    // summary has to say what the log says, so deletion still uses `requests_of`.
    let requests = summary_requests(&read.events);
    let path = usage_file::path(dir);
    let log = dir.join(EVENTS_FILE);
    let meta = fs::metadata(&log).ok();
    let log_bytes = meta.as_ref().map_or(read.good, fs::Metadata::len);
    let log_modified = meta.as_ref().and_then(usage_file::modified_ns);
    let saved = SessionUsage::new(log_bytes, log_modified, requests);
    let bytes = serde_json::to_vec(&saved).map_err(|error| StoreError::Corrupt {
        path: path.clone(),
        reason: error.to_string(),
    })?;
    durable::atomic_write_unsynced(&path, &bytes).map_err(|error| StoreError::io(&path, error))
}

/// Forget the saved usage beside the log of the session in `dir`, so a report reads
/// the log again.
pub(crate) fn discard_usage(dir: &Path) {
    let _ = fs::remove_file(usage_file::path(dir));
}

impl SessionStore {
    /// Write down what the session `locked` holds used, unless that is nothing.
    pub(super) fn keep_usage(&self, locked: &LockedDir) -> Result<(), StoreError> {
        let events = read_log(&locked.dir)?.events;
        let requests = requests_of(&events);
        if requests.is_empty() {
            return Ok(());
        }
        let home = self.home();
        let folder = folder_of(&events);
        let root = folder.as_deref().and_then(|folder| {
            let parent = events.iter().find_map(|event| match &event.payload {
                EventPayload::SessionCreated { parent_id, .. } => Some(parent_id.clone()),
                _ => None,
            });
            self.root_of(home, Path::new(folder), parent.flatten())
        });
        let usage = KeptUsage::new(today(), requests)
            .with_session(Some(locked.id.clone()))
            .with_folder(folder)
            .with_root(root);
        keep(home, &usage).map_err(|error| StoreError::io(&kept::path(home), error))
    }

    /// The servo home this store is in.
    fn home(&self) -> &Path {
        self.root.parent().unwrap_or(Path::new("."))
    }

    /// The main checkout of the repository that `folder` is in. When the folder is gone, as
    /// the worktree of an agent can be, it is that of the session above.
    fn root_of(&self, home: &Path, folder: &Path, mut parent: Option<SessionId>) -> Option<String> {
        let shown = |root: PathBuf| root.display().to_string();
        if folder.is_dir() {
            return resume::main_checkout(folder).map(shown);
        }
        // Each session is deeper than the one above it, unless a log was changed by hand.
        for _ in 0..=u8::MAX {
            let id = parent?;
            let events = self.committed(&id).unwrap_or_default();
            let Some(folder) = folder_of(&events) else {
                // Deleted already, with its agents, so what is kept of it says so.
                let kept = kept::read(home).ok()?.usage;
                return kept
                    .into_iter()
                    .find(|it| it.session.as_ref() == Some(&id))?
                    .root;
            };
            if Path::new(&folder).is_dir() {
                return resume::main_checkout(Path::new(&folder)).map(shown);
            }
            parent = events.iter().find_map(|event| match &event.payload {
                EventPayload::SessionCreated { parent_id, .. } => parent_id.clone(),
                _ => None,
            });
        }
        None
    }
}

/// The UTC day it is.
pub(crate) fn today() -> String {
    utc_now().chars().take(10).collect()
}

/// Add `usage` to what is kept under the servo home `home`.
pub(crate) fn keep(home: &Path, usage: &KeptUsage) -> io::Result<()> {
    let locks = home.join(LOCKS_DIR);
    ensure_private_dir(&locks)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    let lock = open_private(&locks.join(LOCK), &mut options)?;
    let _writing = durable::lock_exclusive(lock, PATIENCE)?;

    let path = kept::path(home);
    let folder = path.parent().unwrap_or(home);
    ensure_private_dir(folder)?;
    let is_new = !path.exists();
    let mut file = durable::open_log(&path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "it is not a regular file",
        ));
    }
    let whole = whole_lines(&mut file)?;
    // Whoever was cut off in the middle of a line did not delete the session either.
    file.set_len(whole)?;
    let mut line = serde_json::to_vec(usage)?;
    line.push(b'\n');
    let written = file.write_all(&line).and_then(|()| file.sync_all());
    if written.is_err() {
        let _ = file.set_len(whole);
        return written;
    }
    if is_new {
        durable::sync_dir(folder)?;
        durable::sync_dir(home)?;
    }
    Ok(())
}

/// How long `file` is up to the end of its last whole line.
fn whole_lines(file: &mut File) -> io::Result<u64> {
    const CHUNK: u64 = 8 * 1024;
    let mut end = file.metadata()?.len();
    let mut chunk = Vec::new();
    while end > 0 {
        let start = end.saturating_sub(CHUNK);
        chunk.clear();
        file.seek(SeekFrom::Start(start))?;
        io::Read::by_ref(file)
            .take(end - start)
            .read_to_end(&mut chunk)?;
        if let Some(newline) = chunk.iter().rposition(|byte| *byte == b'\n') {
            return Ok(start + newline as u64 + 1);
        }
        end = start;
    }
    Ok(0)
}

/// Every request in the log `events` with what it used, each try that was cut off on its
/// own, and the estimate for one that was still out when its process was killed. What a
/// fork copied is not its own.
pub(crate) fn requests_of(events: &[Event]) -> Vec<KeptRequest> {
    let killed = left_out(events).map(EventPayload::from);
    requests_for(events, killed)
}

/// The requests a summary of the log `events` holds: what the log reported, without the
/// estimate for a request a killed process left out.
fn summary_requests(events: &[Event]) -> Vec<KeptRequest> {
    requests_for(events, None)
}

fn requests_for(events: &[Event], killed: Option<EventPayload>) -> Vec<KeptRequest> {
    let mut requests: Vec<KeptRequest> = Vec::new();
    let mut turns: HashMap<&TurnId, u64> = HashMap::new();
    // Where the request is that a try belongs to.
    let mut rounds: HashMap<&ReqId, usize> = HashMap::new();
    let mut last: Option<(&TurnId, usize)> = None;
    let mut sent = 0;
    let mut cut = HashSet::new();
    let mut day = String::new();
    let mut copied_through = 0;
    for event in events {
        if let EventPayload::SessionCreated { forked_from, .. } = &event.payload {
            copied_through = forked_from.as_ref().map_or(0, |from| from.seq);
        }
        if let Some(ts) = event.ts().and_then(|ts| ts.get(..10)) {
            ts.clone_into(&mut day);
        }
        if event.seq().is_some_and(|seq| seq <= copied_through) {
            continue;
        }
        match &event.payload {
            EventPayload::ModelRequest {
                turn_id,
                req_id,
                attempt,
                provider,
                model,
                cache_ttl,
                ..
            } => {
                let again = last.filter(|(turn, _)| *attempt > 1 && *turn == turn_id);
                let place = again.map_or(requests.len(), |(_, place)| place);
                rounds.insert(req_id, place);
                if again.is_some() {
                    continue;
                }
                last = Some((turn_id, place));
                let turn = turns.len() as u64 + 1;
                let turn = *turns.entry(turn_id).or_insert(turn);
                sent += 1;
                requests.push(
                    KeptRequest::new(&day, provider, model)
                        .with_turn(Some(turn))
                        .with_round(Some(sent))
                        .with_cache_ttl(*cache_ttl),
                );
            }
            EventPayload::ModelResponse { req_id, usage, .. } => {
                if let Some(place) = rounds.get(req_id) {
                    // The record of the try has what one that was cut off used.
                    let uncounted = cut.contains(req_id) && usage.says_nothing();
                    requests[*place].usage = (!uncounted).then_some(*usage);
                }
            }
            EventPayload::ModelSideRequest {
                purpose,
                provider,
                model,
                usage,
                cache_ttl,
                ..
            } => requests.push(
                KeptRequest::new(&day, provider, model)
                    .with_purpose(Some(purpose.clone()))
                    .with_usage(Some(*usage))
                    .with_cache_ttl(*cache_ttl),
            ),
            EventPayload::ModelUnfinished { req_id, .. } => {
                let of = rounds.get(req_id).copied();
                requests.extend(tried(&event.payload, of, &requests, &day));
                if let Some(round) = of.map(|of| &mut requests[of]) {
                    round.usage = round.usage.filter(|usage| !usage.says_nothing());
                }
                cut.insert(req_id);
            }
            _ => {}
        }
    }
    if let Some(payload) = &killed
        && let EventPayload::ModelUnfinished { req_id, .. } = payload
    {
        let of = rounds.get(req_id).copied();
        let tried = tried(payload, of, &requests, &day);
        requests.extend(tried);
    }
    requests
}

/// The try that `payload` records as cut off. It is of the request at `of`, unless it was
/// beside the conversation.
fn tried(
    payload: &EventPayload,
    of: Option<usize>,
    requests: &[KeptRequest],
    day: &str,
) -> Option<KeptRequest> {
    let EventPayload::ModelUnfinished {
        purpose,
        provider,
        model,
        usage,
        cache_ttl,
        ..
    } = payload
    else {
        return None;
    };
    let of = of.and_then(|of| requests.get(of));
    Some(
        KeptRequest::new(day, provider, model)
            .with_turn(of.and_then(|it| it.turn))
            .with_round(of.and_then(|it| it.round))
            .with_purpose(purpose.clone())
            .with_usage(Some(*usage))
            .with_cache_ttl(*cache_ttl)
            .with_estimated(true),
    )
}
