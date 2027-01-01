//! What an open session may still store.
//!
//! Nothing else may touch a session that is open, and it is what grows fastest, so it
//! stays within its own limit. The files that a plugin keeps are the plugin's to drop,
//! because only the plugin knows which are the oldest and which one it is writing. So it
//! asks first, through [`SessionCtx::storage`](servo_agent_plugin_sdk::SessionCtx::storage),
//! and what agents that have ended saved goes when that was not enough.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use servo_agent_plugin_sdk::{SessionId, StorageRoom, readable_size};

use super::index::{Index, Pass};
use super::kinds::Kinds;
use super::record::Record;
use super::{Family, enough, free_space, unsettled};
use crate::clock::rfc3339_millis;
use crate::config::StorageConfig;
use crate::store::SessionStore;

/// With less than this free, nothing is written that a session can do without.
const KEEP_FREE: u64 = 1024 * 1024 * 1024;

/// A session is measured again once this many times as long has passed as that took, so
/// that measuring is a small part of the work whatever there is to look at.
const REST: u32 = 20;

/// The space on the disk that holds the sessions, or `None` when it does not say.
type FreeSpace = Box<dyn Fn() -> Option<u64> + Send + Sync>;

/// How much a session that is open, and the agents below it, may still store.
pub struct Room {
    store: SessionStore,
    kinds: Kinds,
    config: StorageConfig,
    top: SessionId,
    free: FreeSpace,
    rest: u32,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The agents below the top session. Those of earlier processes are looked up once.
    agents: BTreeSet<SessionId>,
    looked_up: bool,
    /// When it was last found to be under the limit, and how long that took.
    fine: Option<(Instant, Duration)>,
    /// What each plugin that was told to trim had stored then.
    asked: BTreeMap<String, u64>,
}

impl std::fmt::Debug for Room {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Room")
            .field("top", &self.top)
            .finish_non_exhaustive()
    }
}

/// Why nothing new is begun by itself on the disk that holds `path`, if that is so.
#[must_use]
pub fn full(path: &std::path::Path) -> Option<String> {
    too_little(free_space(path).ok()?)
}

fn too_little(free: u64) -> Option<String> {
    (free < KEEP_FREE).then(|| format!("the disk has less than {} free", readable_size(KEEP_FREE)))
}

impl Room {
    /// The room of the stored session `top`, which the caller has open.
    #[must_use]
    pub fn new(store: SessionStore, kinds: Kinds, config: StorageConfig, top: SessionId) -> Self {
        let root = store.root().to_path_buf();
        Self {
            store,
            kinds,
            config,
            top,
            free: Box::new(move || free_space(&root).ok()),
            rest: REST,
            state: Mutex::default(),
        }
    }

    /// One that measures every time, on a disk with as much free as `free` says.
    #[cfg(test)]
    pub(crate) fn with_free(
        mut self,
        free: impl Fn() -> Option<u64> + Send + Sync + 'static,
    ) -> Self {
        self.free = Box::new(free);
        self.rest = 0;
        self
    }

    /// Count `id` too, which starts now, unless it is the top session itself.
    pub(crate) fn joined(&self, id: &SessionId) {
        if *id != self.top {
            self.state().agents.insert(id.clone());
        }
    }

    /// Why nothing that a session can do without is written now, if that is so.
    pub(crate) fn full(&self) -> Option<String> {
        too_little((self.free)()?)
    }

    /// What `plugin` may do about its own files. It looks at the disk, so it is not for
    /// an async task.
    pub(crate) fn answer(&self, plugin: &str) -> StorageRoom {
        if let Some(reason) = self.full() {
            return StorageRoom::Stop(reason);
        }
        let Some(limit) = self.config.session_limit else {
            return StorageRoom::Free;
        };
        let mut state = self.state();
        let Some(over) = self.over(&mut state, limit) else {
            state.asked.remove(plugin);
            return StorageRoom::Free;
        };
        let kept = self.kept();
        let own = self.own(plugin);
        // It is asked again for as long as that helps.
        let helps = state.asked.get(plugin).is_none_or(|before| own < *before);
        if !kept && own > 0 && helps {
            state.asked.insert(plugin.to_owned(), own);
            return StorageRoom::Trim(over);
        }
        state.asked.remove(plugin);
        if !kept {
            self.trim_agents(&state, over);
        }
        match self.over(&mut state, limit) {
            None => StorageRoom::Free,
            Some(_) => StorageRoom::Stop(format!(
                "this session has reached the limit of {} that session.storage.session_limit \
                 sets",
                readable_size(limit)
            )),
        }
    }

    /// Make room after a call, when what the host itself saved is over the limit. A plugin
    /// answers for its own files when it asks.
    pub(crate) fn tidy(&self) {
        let Some(limit) = self.config.session_limit else {
            return;
        };
        let mut state = self.state();
        let Some(over) = self.over(&mut state, limit) else {
            return;
        };
        let plugins: u64 = self
            .kinds
            .plugin_kinds()
            .map(|kind| self.stored(&self.top, kind))
            .sum();
        // What a plugin can drop goes first, and it is asked at the next call.
        let over = over.saturating_sub(plugins);
        if over > 0 && !self.kept() {
            self.trim_agents(&state, over);
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the person keeps the session. One whose record does not read could be.
    fn kept(&self) -> bool {
        let record = self.store.dir(&self.top).ok().map(|dir| Record::read(&dir));
        record.is_none_or(|record| record.map_or(true, |record| record.kept))
    }

    /// The space that `kind` takes in the session `id`. What does not read counts as
    /// nothing, since nothing could be done about it.
    fn stored(&self, id: &SessionId, kind: &str) -> u64 {
        let dir = self.store.dir(id).ok();
        dir.and_then(|dir| self.kinds.removable(&dir, kind).ok())
            .unwrap_or(0)
    }

    /// The space of the files of `plugin` that the settings let go.
    fn own(&self, plugin: &str) -> u64 {
        self.kinds
            .of_plugin(plugin)
            .filter(|kind| self.config.trim.iter().any(|listed| listed == kind))
            .map(|kind| self.stored(&self.top, kind))
            .sum()
    }

    /// How much has to go, when the session is over `limit`.
    fn over(&self, state: &mut State, limit: u64) -> Option<u64> {
        let now = Instant::now();
        if state
            .fine
            .is_some_and(|(at, took)| now.duration_since(at) < took * self.rest)
        {
            return None;
        }
        if !state.looked_up {
            state.looked_up = true;
            let stored = self.store.list(None).map(|listed| listed.entries);
            let stored = stored.unwrap_or_default();
            let family = Family::of(&stored);
            let below = stored
                .iter()
                .filter(|meta| meta.id != self.top && family.top(&meta.id) == self.top);
            state.agents.extend(below.map(|meta| meta.id.clone()));
        }
        let used: u64 = std::iter::once(&self.top)
            .chain(&state.agents)
            .flat_map(|id| self.kinds.names().map(move |kind| self.stored(id, kind)))
            .sum();
        let over = (used > limit).then(|| used - enough(limit));
        state.fine = match over {
            Some(_) => None,
            None => Some((Instant::now(), now.elapsed())),
        };
        over
    }

    /// Remove what the agents that have ended saved, one kind after another, until
    /// `bytes` are free.
    fn trim_agents(&self, state: &State, bytes: u64) {
        // Another process that trims has it done in a moment, and this runs again.
        let Ok(Some(pass)) = Pass::begin(&self.store) else {
            return;
        };
        let at = rfc3339_millis(SystemTime::now());
        let mut left = bytes;
        let mut trimmed = Vec::new();
        for kind in self.config.trim.iter().filter(|kind| Kinds::is_hosts(kind)) {
            for id in &state.agents {
                if left == 0 {
                    break;
                }
                if self.stored(id, kind) == 0 {
                    continue;
                }
                // A resume of the agent that meets the lock waits for it.
                let _announced = pass.announce(std::slice::from_ref(id));
                // One that still runs, here or elsewhere, has the lock.
                let Ok(agent) = self.store.lock_now(id) else {
                    continue;
                };
                let kept = Record::read(agent.dir()).map_or(true, |record| record.kept);
                if kept || unsettled(agent.dir()) {
                    continue;
                }
                if let Ok(freed) = self.kinds.remove(agent.dir(), kind, &at) {
                    left = left.saturating_sub(freed);
                    trimmed.push(id);
                }
            }
        }
        if !trimmed.is_empty() {
            let mut index = Index::read(&self.store);
            trimmed.into_iter().for_each(|id| index.forget(id));
            index.save();
        }
    }
}
