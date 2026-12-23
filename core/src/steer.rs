//! Input delivered to a turn that is already running.
//!
//! A frontend that sends while a turn runs wants one of two things: the words to
//! wait their turn, or the words to reach the model before the turn is over. The
//! first is the queue. This is the second, and it is a hand-off between two tasks:
//! the actor answers the frontend while the turn holds the session, and the turn
//! reads what the actor left for it at the next boundary between model rounds.
//!
//! The inbox is open for exactly the span of one turn. The turn that owns it closes
//! it at the moment its last reply is decided, so "steered or queued" is one atomic
//! answer: an input is either in the inbox before the close, and the turn will
//! read it, or it finds the inbox shut and queues as a turn of its own. There is no
//! window in which a steered input is accepted and then never read.

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use servo_agent_sdk::{ContentPart, Input, QueueId, Result, TurnId};

use crate::queue::Board;

/// Input accepted for the running turn.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Steered {
    /// As it was sent, which is what a turn of its own would be queued with.
    pub(crate) input: Input,
    /// The parts citing its files, checked and stored before it was accepted.
    pub(crate) files: Vec<ContentPart>,
    /// What a surface is told it waits as, once it is in the inbox.
    pub(crate) listed: Option<QueueId>,
}

impl Steered {
    /// Input with nothing attached, which there is nothing to check in.
    pub(crate) fn plain(input: Input) -> Self {
        Self {
            input,
            files: Vec::new(),
            listed: None,
        }
    }
}

/// The hand-off point shared by the session and the task that drives it.
#[derive(Clone, Default)]
pub(crate) struct Steering {
    inbox: Arc<Mutex<Inbox>>,
    check: Option<Check>,
    /// The list a surface sees, once the task that drives the session has made one.
    board: Arc<OnceLock<Board>>,
}

/// Whether the session's model, as it is now, takes an input's files.
type Check = Arc<dyn Fn(&Input) -> Result<()> + Send + Sync>;

impl fmt::Debug for Steering {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Steering")
            .field("inbox", &self.inbox)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
enum Inbox {
    /// No turn is taking input: the session is idle, or the running turn has
    /// decided its last reply.
    #[default]
    Closed,
    /// A turn is running and will read what is waiting here.
    Open {
        turn: TurnId,
        pending: VecDeque<Steered>,
    },
}

impl Steering {
    /// The same inbox, refusing an input `check` does not admit.
    pub(crate) fn checking(mut self, check: Check) -> Self {
        self.check = Some(check);
        self
    }

    /// Say on `board` when an input is read. The first board given is kept.
    pub(crate) fn post_on(&self, board: Board) {
        let _ = self.board.set(board);
    }

    /// The running turn has read `listed`, or refused it, so it waits no longer.
    pub(crate) fn settled(&self, listed: Option<&QueueId>) {
        if let (Some(board), Some(id)) = (self.board.get(), listed) {
            board.settled(id);
        }
    }

    /// Take back the input listed as `id`, when the turn has not read it.
    pub(crate) fn take(&self, id: &QueueId) -> Option<Steered> {
        match &mut *self.inbox() {
            Inbox::Open { pending, .. } => {
                let at = pending
                    .iter()
                    .position(|steered| steered.listed.as_ref() == Some(id))?;
                pending.remove(at)
            }
            Inbox::Closed => None,
        }
    }

    /// Check an accepted input once more, in the task that owns the session: its
    /// files were stored while the session was free to change model.
    pub(crate) fn admit(&self, input: &Input) -> Result<()> {
        self.check.as_ref().map_or(Ok(()), |check| check(input))
    }

    /// Start taking input for `turn`, dropping anything a turn before it left.
    ///
    /// Opening for the turn that is already open changes nothing, because both
    /// the task that drives the session and the turn itself open it: the task so
    /// that an input arriving the moment a turn is picked up is steered rather than
    /// queued, the turn so that a session driven directly is covered too, and
    /// whichever comes second must not discard what the first one accepted.
    pub(crate) fn open(&self, turn: TurnId) {
        let mut inbox = self.inbox();
        if matches!(&*inbox, Inbox::Open { turn: open, .. } if *open == turn) {
            return;
        }
        *inbox = Inbox::Open {
            turn,
            pending: VecDeque::new(),
        };
    }

    /// Leave `input` for the running turn, and name the turn that will read it.
    ///
    /// A shut inbox hands the input back, so the caller can queue it as a turn of
    /// its own without having kept a copy.
    pub(crate) fn offer(&self, input: Steered) -> Result<TurnId, Steered> {
        match &mut *self.inbox() {
            Inbox::Open { turn, pending } => {
                pending.push_back(input);
                Ok(turn.clone())
            }
            Inbox::Closed => Err(input),
        }
    }

    /// The oldest input still waiting, if there is one.
    pub(crate) fn pop(&self) -> Option<Steered> {
        match &mut *self.inbox() {
            Inbox::Open { pending, .. } => pending.pop_front(),
            Inbox::Closed => None,
        }
    }

    /// Put an input that was popped and not committed back at the front, so it is
    /// the next one read or, when the turn ends first, the first one requeued.
    ///
    /// Only the turn that popped it calls this, between the pop and the commit,
    /// and nothing shuts the inbox then: the turn closes it itself, and the task
    /// that drives the session closes it after the turn has returned.
    pub(crate) fn restore(&self, input: Steered) {
        if let Inbox::Open { pending, .. } = &mut *self.inbox() {
            pending.push_front(input);
        }
    }

    /// Shut the inbox only if nothing is waiting, and say whether it was shut.
    ///
    /// The turn calls this once it knows a reply has no calls. Checking and
    /// closing under one lock is what keeps the answer honest: an input offered a
    /// moment earlier is still pending, so the turn goes on to read it, and one
    /// offered a moment later meets a closed inbox and queues.
    pub(crate) fn close_if_empty(&self) -> bool {
        let mut inbox = self.inbox();
        let empty = matches!(&*inbox, Inbox::Open { pending, .. } if pending.is_empty());
        if empty {
            *inbox = Inbox::Closed;
        }
        empty
    }

    /// Shut the inbox and hand back what was never read, oldest first.
    ///
    /// Safe to call more than once: a turn that closed its inbox on a final reply
    /// leaves nothing for the actor's close to find.
    pub(crate) fn close(&self) -> Vec<Steered> {
        match std::mem::take(&mut *self.inbox()) {
            Inbox::Open { pending, .. } => pending.into(),
            Inbox::Closed => Vec::new(),
        }
    }

    fn inbox(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests;
