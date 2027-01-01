//! How the last work in a session ended while nobody looked, and when its owner last saw it.
//!
//! Neither is part of the log and neither needs the session's lock: a surface says what was
//! seen while a host holds the session, and a host says what ended. Each file is replaced
//! whole, so a reader never finds half of one.

use std::io;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::{AttentionKind, Ended, SessionId};

use super::{ENDED_FILE, SEEN_FILE, SessionStore, StoreError, durable, read_private};
use crate::clock::{rfc3339_millis, utc_now};
use crate::host::{LINE_CHARS, one_line};

/// The version of `ended.json` this build writes, and the newest it reads.
const ENDED_SCHEMA: u64 = 1;

/// For how long work that ended waits to be seen.
const KEPT: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The content of `ended.json`.
#[derive(Serialize, Deserialize)]
struct Record {
    schema: u64,
    at: String,
    kind: AttentionKind,
    line: String,
}

impl SessionStore {
    /// Keep how the work in the session `id` ended. The caller takes the secrets out of it.
    pub fn note_ended(&self, id: &SessionId, ended: &Ended) -> Result<(), StoreError> {
        let record = Record {
            schema: ENDED_SCHEMA,
            at: ended.at.clone(),
            kind: ended.kind.clone(),
            line: one_line(&ended.line, LINE_CHARS),
        };
        let path = self.dir(id)?.join(ENDED_FILE);
        serde_json::to_vec(&record)
            .map_err(io::Error::from)
            .and_then(|content| durable::atomic_write_unsynced(&path, &content))
            .map_err(|error| StoreError::io(&path, error))
    }

    /// Keep that the owner has seen the session `id` as it is now.
    pub fn mark_seen(&self, id: &SessionId) -> Result<(), StoreError> {
        let path = self.dir(id)?.join(SEEN_FILE);
        durable::atomic_write_unsynced(&path, format!("{}\n", utc_now()).as_bytes())
            .map_err(|error| StoreError::io(&path, error))
    }

    /// How the work in the session `id` ended, unless the owner has seen that or it was too
    /// long ago. What cannot be read says nothing.
    #[must_use]
    pub fn unseen(&self, id: &SessionId) -> Option<Ended> {
        let content = read_private(&self.dir(id).ok()?.join(ENDED_FILE)).ok()?;
        let record: Record = serde_json::from_slice(&content).ok()?;
        let known = matches!(record.kind, AttentionKind::Finished | AttentionKind::Error);
        if record.schema > ENDED_SCHEMA || !known {
            return None;
        }
        let ended = Ended::new(
            one_line(&record.at, LINE_CHARS),
            record.kind,
            one_line(&record.line, LINE_CHARS),
        );
        self.is_unseen(id, &ended.at).then_some(ended)
    }

    /// Whether what happened in the session `id` at `at` is still to be seen by its owner.
    #[must_use]
    pub fn is_unseen(&self, id: &SessionId, at: &str) -> bool {
        // Times of one form, so they compare as text.
        let since = SystemTime::now().checked_sub(KEPT).map(rfc3339_millis);
        if since.is_some_and(|since| at < since.as_str()) {
            return false;
        }
        let Ok(dir) = self.dir(id) else {
            return false;
        };
        read_private(&dir.join(SEEN_FILE))
            .ok()
            .and_then(|seen| String::from_utf8(seen).ok())
            .is_none_or(|seen| seen.trim() < at)
    }
}
