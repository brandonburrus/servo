//! The messages a person sent that the model has not read yet, as a surface sees them.
//!
//! What waits is in two places: turns queued behind the running one, which the session's
//! handles share with the task that drives it, and input steered into the running turn,
//! which is in its inbox ([`Steering`](crate::steer::Steering)). A surface wants one list, and
//! one that joins late wants it as it stands. Both places therefore keep a [`Board`]
//! up to date, and the board tells the session's stream each time it changes.
//!
//! The board only describes. What a message is taken back from is still the queue or
//! the inbox, so the answer to "has the model read it" has one owner. Each of them
//! takes a message off the board in the same hold of its own lock that removes it, so
//! what is listed can be taken back.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_sdk::{Input, QueueId, QueuedInput, TransientPayload, TurnId};

use crate::events::Emitter;

/// What a message says to a reader that did not type it.
type Redact = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// The list of what waits, shared by the queue and the inbox.
#[derive(Clone, Default)]
pub(crate) struct Board {
    lists: Arc<Mutex<Lists>>,
    /// Where a change is told, or nothing for a session nobody watches.
    told: Option<(Emitter, Redact)>,
}

#[derive(Default)]
struct Lists {
    /// How many messages have been named.
    named: u64,
    /// In the running turn's inbox, which reads them before any queued turn runs.
    steered: Vec<QueuedInput>,
    /// Turns of their own.
    queued: Vec<QueuedInput>,
}

impl fmt::Debug for Board {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lists = self.lists();
        f.debug_struct("Board")
            .field("steered", &lists.steered.len())
            .field("queued", &lists.queued.len())
            .finish_non_exhaustive()
    }
}

impl Board {
    /// A board that tells `emitter` each change, with the text passed through `redact`.
    pub(crate) fn telling(
        emitter: Emitter,
        redact: impl Fn(&str) -> String + Send + Sync + 'static,
    ) -> Self {
        Self {
            lists: Arc::default(),
            told: Some((emitter, Arc::new(redact))),
        }
    }

    /// Name `input` and describe it, before it is known where it will wait.
    pub(crate) fn describe(&self, input: &Input) -> Described {
        let id = {
            let mut lists = self.lists();
            lists.named += 1;
            QueueId::from(format!("queue_{}", lists.named))
        };
        let text = match &self.told {
            Some((_, redact)) => redact(&input.text),
            None => input.text.clone(),
        };
        Described {
            id,
            text,
            files: input
                .attachments
                .iter()
                .map(|file| file.name().to_owned())
                .collect(),
        }
    }

    /// The message waits as `turn`, behind every other.
    pub(crate) fn queued(&self, message: Described, turn: TurnId) {
        self.change(|lists| {
            lists.queued.push(message.reading_in(turn, false));
            true
        });
    }

    /// The message waits in the inbox of the running `turn`.
    pub(crate) fn steered(&self, message: Described, turn: TurnId) {
        self.change(|lists| {
            lists.steered.push(message.reading_in(turn, true));
            true
        });
    }

    /// The running turn ended without reading these, so each is a turn of its own
    /// now, ahead of what was queued and in the order given.
    pub(crate) fn requeued(&self, messages: Vec<(QueueId, TurnId)>) {
        self.change(|lists| {
            let mut ahead: Vec<QueuedInput> = Vec::new();
            for (id, turn) in messages {
                if let Some(at) = lists.steered.iter().position(|waits| waits.id == id) {
                    let mut waits = lists.steered.remove(at);
                    waits.turn_id = turn;
                    waits.steering = false;
                    ahead.push(waits);
                }
            }
            let moved = !ahead.is_empty();
            lists.queued.splice(0..0, ahead);
            moved
        });
    }

    /// The message was read, refused, or taken back. One that is not listed changes
    /// nothing.
    pub(crate) fn settled(&self, id: &QueueId) {
        self.change(|lists| {
            let waited = lists.len();
            lists.steered.retain(|waits| waits.id != *id);
            lists.queued.retain(|waits| waits.id != *id);
            lists.len() != waited
        });
    }

    /// The session ended, and nothing will be read.
    pub(crate) fn clear(&self) {
        self.change(|lists| {
            let waited = lists.len();
            lists.steered.clear();
            lists.queued.clear();
            waited > 0
        });
    }

    /// Make a change, and tell of it if `make` says there was one.
    fn change(&self, make: impl FnOnce(&mut Lists) -> bool) {
        // Told under the lock: two changes that raced would otherwise reach the
        // stream in the other order, and a surface keeps the last list it was given.
        let mut lists = self.lists();
        if make(&mut lists)
            && let Some((emitter, _)) = &self.told
        {
            emitter.transient(TransientPayload::QueueChanged { queue: lists.all() });
        }
    }

    fn lists(&self) -> MutexGuard<'_, Lists> {
        self.lists.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Lists {
    fn len(&self) -> usize {
        self.steered.len() + self.queued.len()
    }

    fn all(&self) -> Vec<QueuedInput> {
        self.steered.iter().chain(&self.queued).cloned().collect()
    }
}

/// A message that has a name and is not on the board yet.
pub(crate) struct Described {
    pub(crate) id: QueueId,
    text: String,
    files: Vec<String>,
}

impl Described {
    fn reading_in(self, turn: TurnId, steering: bool) -> QueuedInput {
        QueuedInput::new(self.id, turn, self.text)
            .with_steering(steering)
            .with_attachments(self.files)
    }
}

#[cfg(test)]
mod tests;
