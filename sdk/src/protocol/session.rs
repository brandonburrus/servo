//! The cheap index entry for a stored session: `meta.json`, and one line of
//! `session ls --json`.
//!
//! A session directory answers "what is in here" from this file alone, without
//! reading the event log. The log stays the source of truth: anything wrong or
//! missing here is rebuilt from it.

use serde::{Deserialize, Serialize};

use crate::protocol::SessionId;

/// Where a session stands, as far as its last turn says.
///
/// This is a convenience for a listing, not a lock: a process that dies mid-turn
/// leaves `active` behind, and opening the session is what corrects it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionStatus {
    /// A turn is in flight.
    Active,
    /// The last turn finished.
    Idle,
    /// The last turn was interrupted.
    Interrupted,
    /// The last turn ended in a model or store failure.
    Error,
}

/// One session, as `meta.json` records it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionMeta {
    pub id: SessionId,
    /// The directory the session was started in; `session resume` with no id
    /// picks the newest session a person started with this cwd.
    pub cwd: String,
    /// The first line of the first user message, shortened for a listing. Absent
    /// until the session has been given something to do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// RFC 3339 UTC with millisecond precision, like every timestamp servo writes.
    pub created_at: String,
    pub updated_at: String,
    pub model: String,
    pub provider: String,
    /// The encoder serving `provider`.
    pub api: String,
    /// Set for a session a plugin spawned under another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<SessionId>,
    /// How many spawns separate a session a plugin started from one a person did:
    /// `0` for a session someone started, `1` for its children, and so on. This is
    /// what a spawn's `max_depth` is checked against, so a resumed child cannot
    /// start deeper than the process it runs in would allow. Absent in a meta
    /// written before child sessions existed, and read as `0`.
    #[serde(default)]
    pub depth: u8,
    /// Set for a session copied from another one at a finished turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<ForkedFrom>,
    pub status: SessionStatus,
    pub servo_version: String,
}

impl SessionMeta {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: SessionId,
        cwd: String,
        title: Option<String>,
        created_at: String,
        updated_at: String,
        model: String,
        provider: String,
        api: String,
        parent_id: Option<SessionId>,
        depth: u8,
        forked_from: Option<ForkedFrom>,
        status: SessionStatus,
        servo_version: String,
    ) -> Self {
        Self {
            id,
            cwd,
            title,
            created_at,
            updated_at,
            model,
            provider,
            api,
            parent_id,
            depth,
            forked_from,
            status,
            servo_version,
        }
    }
}

/// Where a fork was cut from: the session it copied and the turn it ends on.
///
/// The fork holds its own copy of everything before the cut, so this is lineage
/// to show a person, not a reference a resume follows: a fork whose source is
/// gone still resumes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ForkedFrom {
    /// The session the fork was copied from.
    pub session_id: SessionId,
    /// The turn the fork ends on, counted from 1 in the source's log.
    pub turn: u32,
    /// The `seq` of the last record copied from the source.
    pub seq: u64,
}

impl ForkedFrom {
    #[must_use]
    pub fn new(session_id: SessionId, turn: u32, seq: u64) -> Self {
        Self {
            session_id,
            turn,
            seq,
        }
    }
}
