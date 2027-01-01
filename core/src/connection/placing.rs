//! Where a hosted session goes on, which is settled right before its first message.
//!
//! A new session can move to a worktree of its own then. The host opens another session
//! there and serves it apart, and every client goes to that one. What a client still says
//! to the first one is done by the second, in the same process, so nobody has to say
//! anything twice.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::connection::{Moved, Settled};
use servo_agent_plugin_sdk::{Error, Result, SessionHandle, Warning};
use tokio::sync::{OwnedMutexGuard, OwnedRwLockReadGuard, RwLock};

use super::server::{STATE_EVERY, Server, Shared};

/// Moves the session of a [`Server`], or lets it stay.
#[async_trait]
pub trait Placing: Send + Sync {
    /// Settle where `session` goes on. It is sent nothing until this returns, but what it
    /// was sent before can still be waiting in it.
    ///
    /// A session that moved is served at an address of its own by then, so that a client
    /// told of it can go there at once. When this fails, or `asker` is gone, `session` has
    /// to be as it was, with nothing left of the other one.
    async fn place(&self, session: &Arc<dyn SessionHandle>, asker: &Asker) -> Result<Goes>;
}

/// Where a session goes on.
#[derive(Debug)]
pub enum Goes {
    /// Where it is, with what there is to say of that.
    Nowhere(Option<String>),
    /// In another session, which this serves.
    To {
        server: Server,
        /// Which worktree it got.
        note: String,
        warnings: Vec<Warning>,
    },
}

/// Whoever asked where a session goes on.
pub struct Asker {
    there: Weak<()>,
    host: Weak<Shared>,
}

impl fmt::Debug for Asker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Asker")
            .field("gone", &self.is_gone())
            .finish()
    }
}

impl Asker {
    /// Whether nobody waits for the answer any more, or the session is to end. A session is
    /// not moved then: the next one that asks may want it elsewhere.
    #[must_use]
    pub fn is_gone(&self) -> bool {
        let goes_on = |host: Arc<Shared>| !host.place.stopping.load(Ordering::Relaxed);
        self.there.strong_count() == 0 || !self.host.upgrade().is_some_and(goes_on)
    }
}

/// What a server knows of where its session goes on.
#[derive(Default)]
pub(super) struct Place {
    /// Nothing for a session that stays.
    placing: OnceLock<Arc<dyn Placing>>,
    /// Held to write while it is being settled, and to read by each call that needs the
    /// session that is left, until that one has it.
    gate: Arc<RwLock<()>>,
    is: Mutex<Is>,
    stopping: AtomicBool,
}

/// Where a session is.
#[derive(Clone, Default)]
enum Is {
    #[default]
    Here,
    /// Where it was opened, and its first message can move it.
    Unsettled,
    There(Arc<There>),
}

/// The session that took the place of another. It stays where it is.
struct There {
    host: Arc<Shared>,
    note: String,
    warnings: Vec<Warning>,
}

/// The host of the session that is left. While this is held, no other one takes its place.
pub(super) struct Ready {
    pub(super) host: Arc<Shared>,
    _gate: OwnedRwLockReadGuard<()>,
}

/// The same for one call of a client, in line behind what the client sent before it.
pub(super) struct Turn {
    pub(super) ready: Ready,
    pub(super) line: OwnedMutexGuard<()>,
}

impl Place {
    pub(super) fn settled_by(&self, placing: Arc<dyn Placing>) {
        if self.placing.set(placing).is_ok() {
            *self.is() = Is::Unsettled;
        }
    }

    /// The session has something to do, so it goes on where it is.
    pub(super) fn begun(&self) {
        let mut is = self.is();
        if matches!(*is, Is::Unsettled) {
            *is = Is::Here;
        }
    }

    /// The session is to end, so it is not moved any more.
    pub(super) fn stop(&self) {
        self.stopping.store(true, Ordering::Relaxed);
    }

    /// What there is to say to whoever asks, if that is settled.
    fn told(&self) -> Option<Settled> {
        match &*self.is() {
            Is::Here => Some(Settled::default()),
            Is::There(there) => Some(there.told()),
            Is::Unsettled => None,
        }
    }

    fn is(&self) -> MutexGuard<'_, Is> {
        self.is.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl There {
    fn told(&self) -> Settled {
        let session = &self.host.session;
        // A path that is not UTF-8 cannot be told, and would keep the rest from being.
        let cwd = session.cwd().filter(|cwd| cwd.to_str().is_some());
        let moved = Moved::new(session.id())
            .with_cwd(cwd)
            .with_warnings(self.warnings.clone());
        Settled::default()
            .with_note(Some(self.note.clone()))
            .with_moved(Some(moved))
    }
}

impl Shared {
    /// The host of the session that took the place of this one.
    pub(super) fn moved_to(&self) -> Option<Arc<Self>> {
        match &*self.place.is() {
            Is::There(there) => Some(Arc::clone(&there.host)),
            Is::Here | Is::Unsettled => None,
        }
    }

    /// The host of the session that is left, once that is settled if somebody is at it.
    /// Calls get through in the order they ask.
    pub(super) async fn ready(self: &Arc<Self>) -> Ready {
        let gate = Arc::clone(&self.place.gate).read_owned().await;
        Ready {
            host: self.moved_to().unwrap_or_else(|| Arc::clone(self)),
            _gate: gate,
        }
    }

    /// The same for a call that is behind `line`, where a client's calls wait for each
    /// other.
    pub(super) async fn turn(self: &Arc<Self>, line: Arc<tokio::sync::Mutex<()>>) -> Turn {
        // First, or a later call of the client could be let through ahead of this one.
        let line = line.lock_owned().await;
        let ready = self.ready().await;
        Turn { ready, line }
    }

    /// Settle where the session goes on, for a client that is about to send it something.
    pub(super) async fn settle(self: Arc<Self>) -> Result<Settled> {
        // Asked for again and again, and never waited for in line: whoever comes behind one that
        // waits there does too, also an interrupt. A command holds the gate for as long as it
        // likes, and a setting until the turn is over that it is made after.
        let gate = loop {
            if let Some(told) = self.place.told() {
                return Ok(told);
            }
            // One with a turn has begun, whoever started that.
            if self.session.activity().turn_ms.is_some() {
                self.place.begun();
                continue;
            }
            if let Ok(gate) = Arc::clone(&self.place.gate).try_write_owned() {
                break gate;
            }
            tokio::time::sleep(STATE_EVERY).await;
        };
        // Dropped with this when the client leaves.
        let there = Arc::new(());
        let asker = Asker {
            there: Arc::downgrade(&there),
            host: Arc::downgrade(&self),
        };
        // In a task of its own: what was made has to be taken away again when it is not
        // wanted any more, and nobody may get past the gate until then.
        let settling = tokio::spawn(async move {
            let _gate = gate;
            self.settle_for(&asker).await
        });
        settling
            .await
            .map_err(|error| Error::Other(format!("the session could not be placed: {error}")))?
    }

    async fn settle_for(&self, asker: &Asker) -> Result<Settled> {
        // Another client may have been first, or gone while it waited for one.
        if let Some(told) = self.place.told() {
            return Ok(told);
        }
        if asker.is_gone() {
            return Err(Error::Other("the session is ending".to_owned()));
        }
        let Some(placing) = self.place.placing.get() else {
            return Ok(Settled::default());
        };
        match placing.place(&self.session, asker).await? {
            Goes::Nowhere(note) => {
                self.place.begun();
                Ok(Settled::default().with_note(note))
            }
            Goes::To {
                server,
                note,
                warnings,
            } => {
                let there = Arc::new(There {
                    host: server.shared,
                    note,
                    warnings,
                });
                let told = there.told();
                *self.place.is() = Is::There(there);
                Ok(told)
            }
        }
    }
}
