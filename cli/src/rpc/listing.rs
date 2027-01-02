//! Which sessions there are, and which of them run.
//!
//! What runs is read from the files of the hosts and asked of none, so one that hangs holds
//! nothing up.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use servo_agent_core::connection::{Lane, Outbound, encode_tell};
use servo_agent_core::host::{HostFiles, HostRecord, HostState, NewsKind};
use servo_agent_core::{SessionIndex, SessionStore, is_chat, storage};
use servo_agent_plugin_github as github;
use servo_agent_plugin_sdk::protocol::rpc::{
    LIST_LIMIT, LastEvent, LastEventKind, ListSessions, Now, RunState, RunningRow, RunningSessions,
    SessionList, SessionRow, SessionsChanged,
};
use servo_agent_plugin_sdk::{
    AttentionKind, Ended, Error, PLUGIN_STATE_DIR, Result, SessionId, SessionMeta,
};
use servo_agent_plugin_worktree::git;

use super::workspaces::{self, Roots};
use crate::host::unseen;
use crate::manager::failed;
use crate::sessions;
use crate::sessions::running::{self, Running};

/// How long between two looks at what runs. A change is told of within twice this.
const NEXT_LOOK: Duration = Duration::from_secs(1);

type Rows = BTreeMap<SessionId, RunningRow>;

/// The sessions of one home, for an app that asks again and again.
pub(super) struct Listing {
    home: PathBuf,
    index: Arc<SessionIndex>,
    /// What the app was last told of those that run, once it wants to hear of them.
    told: Arc<Mutex<Option<Rows>>>,
}

impl Listing {
    pub(super) fn new(home: PathBuf, index: Arc<SessionIndex>) -> Self {
        Self {
            home,
            index,
            told: Arc::default(),
        }
    }

    /// Every stored session, and none while they cannot be read.
    pub(super) fn all(&self) -> Vec<SessionMeta> {
        let listed = SessionStore::new(&self.home).list_again(&self.index);
        listed.map(|listed| listed.entries).unwrap_or_default()
    }

    /// The page of stored sessions that `asked` is for.
    pub(super) async fn page(&self, asked: ListSessions) -> Result<SessionList> {
        let (home, index) = (self.home.clone(), Arc::clone(&self.index));
        beside(move || page(&home, &index, &asked)).await
    }

    /// The sessions that run now, and what tells `out` of each change after that, unless
    /// something does already.
    pub(super) async fn watch(
        &self,
        out: &Outbound,
    ) -> Result<(
        RunningSessions,
        Option<impl Future<Output = ()> + Send + 'static>,
    )> {
        let home = self.home.clone();
        let rows = beside(move || rows(&home)).await?;
        let sessions = rows.values().cloned().collect();
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        let first = told.replace(rows).is_none();
        drop(told);
        let tells =
            first.then(|| tell_changes(self.home.clone(), Arc::clone(&self.told), out.clone()));
        Ok((RunningSessions::new(sessions), tells))
    }
}

async fn tell_changes(home: PathBuf, told: Arc<Mutex<Option<Rows>>>, out: Outbound) {
    loop {
        tokio::time::sleep(NEXT_LOOK).await;
        let home = home.clone();
        // What cannot be read now can be the next time.
        let Ok(now) = beside(move || rows(&home)).await else {
            continue;
        };
        let mut told = told.lock().unwrap_or_else(PoisonError::into_inner);
        let before = told.replace(now.clone()).unwrap_or_default();
        if let Some(change) = change(&before, now)
            && let Ok(line) = encode_tell(&change)
        {
            out.push(Lane::Ordered, line);
        }
    }
}

/// What is different in `now`, unless nothing is.
fn change(before: &Rows, now: Rows) -> Option<SessionsChanged> {
    let removed = before.keys().filter(|id| !now.contains_key(id)).cloned();
    let removed: Vec<_> = removed.collect();
    let changed = now
        .into_iter()
        .filter(|(id, row)| before.get(id) != Some(row));
    let changed: Vec<_> = changed.map(|(_, row)| row).collect();
    (!changed.is_empty() || !removed.is_empty()).then(|| SessionsChanged::new(changed, removed))
}

/// Every session that runs and that somebody has written in.
fn rows(home: &Path) -> Result<Rows> {
    let found = HostFiles::new(home).list();
    let found = found.map_err(|error| failed(running::unread(&error)))?;
    let mut roots = Roots::default();
    let store = SessionStore::new(home);
    let hosts = found.hosts.into_iter().filter_map(|host| {
        let now = now(&host)?;
        // A folder that JSON cannot name would keep all of the others from the app.
        host.cwd.to_str()?;
        let untouched = now.state == RunState::Idle && host.title.is_none();
        let id = host.session.clone();
        (!untouched).then(|| {
            let root = roots.of(&host.cwd);
            let chat = host.cwd.to_str().is_some_and(|cwd| is_chat(cwd, &id));
            let row = RunningRow::new(host.session, host.cwd, host.title, now);
            let worked = store.dir(&id).map(|dir| worked(&dir)).unwrap_or_default();
            // Whoever has it open sees what it came to.
            let rests = row.running.state == RunState::Idle && row.running.surfaces == 0;
            let ended = rests.then(|| store.unseen(&id)).flatten().map(came_to);
            let row = row.with_root(Some(root)).with_chat(chat).with_ended(ended);
            (id, row.with_worked(worked))
        })
    });
    Ok(hosts.collect())
}

fn came_to(ended: Ended) -> LastEvent {
    let kind = match ended.kind {
        AttentionKind::Error => LastEventKind::Error,
        _ => LastEventKind::Finished,
    };
    LastEvent::new(ended.at, kind, ended.line)
}

/// What `host` says that its session does, unless that is about to end.
fn now(host: &HostRecord) -> Option<Now> {
    let state = match host.state {
        HostState::Working => RunState::Working,
        HostState::NeedsYou => RunState::NeedsYou,
        HostState::Idle => RunState::Idle,
        HostState::Ending => return None,
    };
    let event = host.news.as_ref().map(|news| {
        let kind = match news.kind {
            NewsKind::NeedsYou => LastEventKind::NeedsYou,
            NewsKind::Error => LastEventKind::Error,
            NewsKind::Finished => LastEventKind::Finished,
        };
        LastEvent::new(&news.at, kind, &news.line)
    });
    Some(
        Now::new(state, &host.since)
            .with_line(host.line.clone())
            .with_agents(host.agents)
            .with_surfaces(host.surfaces)
            .with_attended(host.attended)
            .with_event(event)
            .with_wants_browser(host.wants_browser),
    )
}

fn page(home: &Path, index: &SessionIndex, asked: &ListSessions) -> Result<SessionList> {
    let store = SessionStore::new(home);
    let listed = match &asked.cwd {
        Some(cwd) => store.list_here_again(&cwd.to_string_lossy(), index),
        None => store.list_again(index),
    };
    let mut listed = listed.map_err(|error| failed(sessions::fail(error)))?;
    let running = Running::read(home).map_err(|error| failed(running::unread(&error)))?;
    listed.entries.retain(|meta| meta.parent_id.is_none());
    let archived = storage::marks(&store, &listed.entries).archived;
    // One that runs is there to be seen, whatever was said of it before.
    listed.entries.retain(|meta| {
        (archived.contains(&meta.id) && running.of(&meta.id).is_none()) == asked.archived
    });
    let mut roots = Roots::default();
    // Whoever names a folder asks for what is there, hidden or not.
    if asked.cwd.is_none() {
        let hidden = workspaces::hidden(home, &listed.entries, &mut roots);
        listed.entries.retain(|meta| {
            hidden.is_empty()
                || !hidden.contains(&roots.of(Path::new(&meta.cwd)))
                || running.of(&meta.id).is_some()
        });
    }
    let from = match &asked.after {
        Some(after) => {
            let mut entries = listed.entries.iter();
            let at = entries.position(|meta| meta.id == *after).ok_or_else(|| {
                Error::Invalid(format!("session {after} is not in this list any more"))
            })?;
            at + 1
        }
        None => 0,
    };
    let mut rest = listed.entries.into_iter().skip(from);
    let limit = asked.limit.unwrap_or(LIST_LIMIT);
    let rows = rows_with(
        home,
        &store,
        rest.by_ref().take(limit).collect(),
        &running,
        &mut roots,
    );
    Ok(SessionList::new(rows, rest.next().is_some())
        .with_warnings(sessions::skipped_warnings(&listed.skipped)))
}

/// `entries` as an app lists them.
pub(super) fn rows_of(
    home: &Path,
    store: &SessionStore,
    entries: Vec<SessionMeta>,
) -> Result<Vec<SessionRow>> {
    let running = Running::read(home).map_err(|error| failed(running::unread(&error)))?;
    let mut roots = Roots::default();
    Ok(rows_with(home, store, entries, &running, &mut roots))
}

fn rows_with(
    home: &Path,
    store: &SessionStore,
    entries: Vec<SessionMeta>,
    running: &Running,
    roots: &mut Roots,
) -> Vec<SessionRow> {
    let marks = storage::marks(store, &entries);
    let mut ended: BTreeMap<_, _> = unseen(home, store, &entries).into_iter().collect();
    let rows = entries.into_iter().map(|meta| {
        let branch = git::branch_at(Path::new(&meta.cwd));
        let running = running.of(&meta.id).and_then(now);
        let root = roots.of(Path::new(&meta.cwd));
        // What it came to while it runs is in `running`.
        let ended = ended.remove(&meta.id).filter(|_| running.is_none());
        let ended = ended.map(came_to);
        let archived = marks.archived.contains(&meta.id) && running.is_none();
        let kept = marks.kept.contains(&meta.id);
        let pinned = marks.pinned.contains(&meta.id);
        let worked = store.dir(&meta.id).map(|dir| worked(&dir));
        SessionRow::new(meta)
            .with_root(Some(root))
            .with_branch(branch)
            .with_worked(worked.unwrap_or_default())
            .with_running(running)
            .with_archived(archived)
            .with_kept(kept)
            .with_pinned(pinned)
            .with_ended(ended)
    });
    rows.collect()
}

/// The branches that hold work of the session in `dir`, whose pull requests are its own. The
/// branch that its folder is on says nothing: others work there too, and some only read.
fn worked(dir: &Path) -> Vec<String> {
    let plugin = dir.join(PLUGIN_STATE_DIR).join(github::ID);
    let mut worked = github::worked_on(&plugin).unwrap_or_default();
    let from = storage::started_from(dir).filter(|from| !worked.contains(from));
    if let Some(from) = from {
        worked.insert(0, from);
    }
    worked
}

/// Read files away from the threads that pass messages on.
pub(super) async fn beside<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(|error| Error::Other(format!("the sessions could not be read: {error}")))?
}

#[cfg(test)]
mod tests;
