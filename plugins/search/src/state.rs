//! What holds for one session while it is open: a service that could not be written down,
//! that the owner wants no search, and what they were told.
//!
//! It is kept for the process and not for the plugin, because a reload makes a new plugin.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use servo_agent_sdk::{SessionId, SessionOps};

use crate::ID;
use crate::services::Access;

/// The file whose presence says that the owner wants no search in this session.
const STOPPED: &str = "stopped";

static SESSIONS: LazyLock<Mutex<HashMap<SessionId, Arc<Held>>>> = LazyLock::new(Mutex::default);

/// What is held for one session.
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
    stopped: bool,
    told: BTreeSet<String>,
}

pub(crate) fn of(session: &dyn SessionOps) -> Arc<Held> {
    let mut sessions = SESSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(sessions.entry(session.id()).or_default())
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

    /// Whether the owner wants no search in this session, also when they said so before it was
    /// opened again.
    pub(crate) fn stopped(&self, session: &dyn SessionOps) -> bool {
        self.now().stopped || file(session).is_some_and(|file| file.exists())
    }

    pub(crate) fn stop(&self, session: &dyn SessionOps) {
        self.now().stopped = true;
        // A session that cannot keep it still goes by it until it is closed.
        if let Some(file) = file(session)
            && let Some(folder) = file.parent()
        {
            let _ = std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&file, ""));
        }
    }
}

fn file(session: &dyn SessionOps) -> Option<PathBuf> {
    session.plugin_dir(ID).map(|dir| dir.join(STOPPED))
}
