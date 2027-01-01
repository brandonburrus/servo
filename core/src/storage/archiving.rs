//! Putting a session out of sight, and which ones are.
//!
//! The record says when a session was archived, and it is out of sight only while its log
//! holds nothing later. So going on in it brings it back, whichever version of Servo did.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::SystemTime;

use servo_agent_plugin_sdk::{SessionId, SessionMeta};

use super::record::Record;
use super::{TrimRefusal, whole};
use crate::clock::rfc3339_millis;
use crate::store::{SessionStore, StoreError, last_activity};

/// What the person said of some sessions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    /// The ones that are archived, the agents of an archived session among them.
    pub archived: BTreeSet<SessionId>,
    /// The ones that nothing is removed from by itself.
    pub kept: BTreeSet<SessionId>,
    /// The ones that lists show first. An agent's session is none.
    pub pinned: BTreeSet<SessionId>,
}

/// What the person said of `sessions`, which are of `store`. One whose record cannot be read
/// is in neither.
#[must_use]
pub fn marks(store: &SessionStore, sessions: &[SessionMeta]) -> Marks {
    let parents: BTreeMap<&SessionId, Option<&SessionId>> = sessions
        .iter()
        .map(|meta| (&meta.id, meta.parent_id.as_ref()))
        .collect();
    let mut records: BTreeMap<SessionId, Read> = BTreeMap::new();
    let mut marks = Marks::default();
    for meta in sessions {
        let top = top(store, meta, &parents);
        let read = records
            .entry(top.clone())
            .or_insert_with(|| Read::of(store, &top));
        if read.kept {
            marks.kept.insert(meta.id.clone());
        }
        if read.pinned && top == meta.id {
            marks.pinned.insert(meta.id.clone());
        }
        if let Some(at) = &read.archived
            && (top == meta.id || rests(store, &meta.id, at))
        {
            marks.archived.insert(meta.id.clone());
        }
    }
    marks
}

/// The part of a record that says what the person wants.
struct Read {
    kept: bool,
    pinned: bool,
    /// When it was archived, while it still is.
    archived: Option<String>,
}

impl Read {
    fn of(store: &SessionStore, id: &SessionId) -> Self {
        let record = store.dir(id).ok().and_then(|dir| Record::read(&dir).ok());
        let record = record.unwrap_or_default();
        Self {
            kept: record.kept,
            pinned: record.pinned,
            archived: record.archived.filter(|at| rests(store, id, at)),
        }
    }
}

/// Whether nothing was done in the session since `at`.
fn rests(store: &SessionStore, id: &SessionId, at: &str) -> bool {
    let used = store.dir(id).ok().and_then(|dir| last_activity(&dir));
    used.is_none_or(|used| *used <= *at)
}

/// The session at the top of the one that `meta` is in, which need not be among the sessions
/// that `parents` names: an agent can work in another folder than its session.
fn top(
    store: &SessionStore,
    meta: &SessionMeta,
    parents: &BTreeMap<&SessionId, Option<&SessionId>>,
) -> SessionId {
    let mut top = meta.id.clone();
    let mut parent = meta.parent_id.clone();
    // A log that a person edited can name a circle.
    let mut seen = BTreeSet::from([top.clone()]);
    while let Some(next) = parent.take().filter(|next| seen.insert(next.clone())) {
        parent = match parents.get(&next) {
            Some(above) => above.cloned(),
            None => match store.index(&next) {
                Some(meta) => meta.parent_id,
                // Its session is gone.
                None => break,
            },
        };
        top = next;
    }
    top
}

/// Archive the session `id` with its agents, or bring it back. Whether that changed anything.
///
/// # Errors
///
/// There is no such session, it is an agent's, it or one of its agents is open and is to be
/// archived, or the record cannot be written.
pub fn archive(store: &SessionStore, id: &SessionId, archived: bool) -> Result<bool, TrimRefusal> {
    let members = whole(store, id)?;
    let dir = store.dir(id)?;
    let at = match archived {
        true => {
            for member in &members {
                if store.holder(member)?.is_some() {
                    return Err(TrimRefusal::Open(id.clone()));
                }
            }
            Some(after(store, &members))
        }
        false => None,
    };
    let mut changed = false;
    Record::update(&dir, |record| {
        let was = record.archived.as_deref();
        changed = was.is_some_and(|at| rests(store, id, at)) != archived;
        if changed {
            record.archived = at;
        }
    })
    .map_err(|source| failed(&dir, source))?;
    Ok(changed)
}

/// Pin the session `id`, or stop that.
///
/// # Errors
///
/// There is no such session, it is an agent's, or the record cannot be written.
pub fn pin(store: &SessionStore, id: &SessionId, pinned: bool) -> Result<(), TrimRefusal> {
    whole(store, id)?;
    let dir = store.dir(id)?;
    Record::update(&dir, |record| record.pinned = pinned)
        .map(drop)
        .map_err(|source| failed(&dir, source).into())
}

/// Write down that the session `id` was started from the pull request of `branch`.
///
/// # Errors
///
/// There is no such session, it is an agent's, or the record cannot be written.
pub fn start_from(store: &SessionStore, id: &SessionId, branch: &str) -> Result<(), TrimRefusal> {
    whole(store, id)?;
    let dir = store.dir(id)?;
    Record::update(&dir, |record| record.from_branch = Some(branch.to_owned()))
        .map(drop)
        .map_err(|source| failed(&dir, source).into())
}

/// The branch of the pull request that the session in `dir` was started from.
#[must_use]
pub fn started_from(dir: &Path) -> Option<String> {
    Record::read(dir).ok()?.from_branch
}

/// A time that nothing in `members` is later than, also when the clock went back.
fn after(store: &SessionStore, members: &[SessionId]) -> String {
    let used = members
        .iter()
        .filter_map(|id| last_activity(&store.dir(id).ok()?))
        .max();
    let now = rfc3339_millis(SystemTime::now());
    used.map_or(now.clone(), |used| used.max(now))
}

fn failed(dir: &Path, source: std::io::Error) -> StoreError {
    StoreError::Io {
        path: dir.to_path_buf(),
        source,
    }
}
