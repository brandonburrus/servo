//! What holds for one session and all of its agents while it is open: a service that could not be written down,
//! that the owner wants no search, and what they were told.
//!
//! It is kept for the process and not for the plugin, because a reload makes a new plugin.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use servo_agent_plugin_sdk::{SessionId, SessionOps};

use crate::ID;
use crate::services::Access;

/// Why the free trial is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    Limit,
    Network,
}

/// Why a session has no search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The owner wanted none when the first search asked them.
    Unwanted,
    /// The trial ended, and the owner went on without.
    Ended(Ended),
}

impl Stop {
    fn as_str(self) -> &'static str {
        match self {
            Self::Unwanted => "",
            Self::Ended(Ended::Limit) => "limit",
            Self::Ended(Ended::Network) => "network",
        }
    }

    fn read(text: &str) -> Self {
        let all = [Self::Ended(Ended::Limit), Self::Ended(Ended::Network)];
        let mut all = all.into_iter();
        all.find(|stop| stop.as_str() == text.trim())
            .unwrap_or(Self::Unwanted)
    }
}

/// The file that is there when the owner wants no search in this session, and says why.
const STOPPED: &str = "stopped";

static SESSIONS: LazyLock<Mutex<HashMap<SessionId, Arc<Held>>>> = LazyLock::new(Mutex::default);

/// What is held for one session. Its agents share it, though each has a plugin of its own.
#[derive(Debug, Default)]
pub(crate) struct Held {
    /// Held by the one search that asks the owner. Tokio gives it out in the order it was
    /// asked for.
    pub(crate) asking: tokio::sync::Mutex<()>,
    now: Mutex<Now>,
}

#[derive(Debug, Default)]
struct Now {
    access: Option<Access>,
    stopped: Option<Stop>,
    told: BTreeSet<String>,
}

pub(crate) fn of(session: &dyn SessionOps) -> Arc<Held> {
    let mut sessions = SESSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(sessions.entry(session.top_id()).or_default())
}

pub(crate) fn forget(session: &SessionId) {
    let mut sessions = SESSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    sessions.remove(session);
}

impl Held {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The service in use that the config does not have.
    pub(crate) fn access(&self) -> Option<Access> {
        self.now().access.clone()
    }

    pub(crate) fn set_access(&self, access: Option<Access>) {
        self.now().access = access;
    }

    /// Whether `what` is told for the first time in this session.
    pub(crate) fn tells(&self, what: &str) -> bool {
        self.now().told.insert(what.to_owned())
    }

    /// Why the owner wants no search in this session, also when they said so before it was
    /// opened again.
    pub(crate) fn stopped(&self, session: &dyn SessionOps) -> Option<Stop> {
        let now = self.now().stopped;
        now.or_else(|| Some(Stop::read(&std::fs::read_to_string(file(session)?).ok()?)))
    }

    pub(crate) fn stop(&self, session: &dyn SessionOps, why: Stop) {
        self.now().stopped = Some(why);
        // A session that cannot keep it still goes by it until it is closed.
        if let Some(file) = file(session)
            && let Some(folder) = file.parent()
        {
            let _ =
                std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&file, why.as_str()));
        }
    }
}

fn file(session: &dyn SessionOps) -> Option<PathBuf> {
    session.top_plugin_dir(ID).map(|dir| dir.join(STOPPED))
}
