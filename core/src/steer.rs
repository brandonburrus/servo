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

use crate::attention::Moment;
use crate::queue::Board;

/// Input the session has accepted, for the running turn or for one of its own.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Accepted {
    /// As it was sent, which is what taking it back gives.
    pub(crate) input: Input,
    /// The parts citing its files, checked and stored before it was accepted.
    pub(crate) files: Vec<ContentPart>,
    /// What a surface is told it waits as, once it does.
    pub(crate) listed: Option<QueueId>,
    /// When its owner sent it, for input that is theirs.
    pub(crate) sent: Option<Moment>,
}

impl Accepted {
    /// Input with nothing attached, which there is nothing to check in.
    pub(crate) fn plain(input: Input) -> Self {
        Self {
            input,
            files: Vec::new(),
            listed: None,
            sent: None,
        }
    }

    /// [`plain`](Self::plain) input that the owner sends now.
    pub(crate) fn from_owner(input: Input) -> Self {
        Self {
            sent: Some(Moment::now()),
            ..Self::plain(input)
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
        pending: VecDeque<Accepted>,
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

    /// Take back the input listed as `id`, when the turn has not read it.
    pub(crate) fn take(&self, id: &QueueId) -> Option<Accepted> {
        self.remove(|pending| {
            pending
                .iter()
                .position(|input| input.listed.as_ref() == Some(id))
        })
    }

    /// Take an input out of the inbox and off the list, so that what is listed can
    /// always be taken back.
    fn remove(&self, find: impl FnOnce(&VecDeque<Accepted>) -> Option<usize>) -> Option<Accepted> {
        let mut inbox = self.inbox();
        let Inbox::Open { pending, .. } = &mut *inbox else {
            return None;
        };
        let taken = find(pending).and_then(|at| pending.remove(at))?;
        if let (Some(board), Some(id)) = (self.board.get(), &taken.listed) {
            board.settled(id);
        }
        Some(taken)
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
    pub(crate) fn offer(&self, input: Accepted) -> Result<TurnId, Accepted> {
        match &mut *self.inbox() {
            Inbox::Open { turn, pending } => {
                pending.push_back(input);
                Ok(turn.clone())
            }
            Inbox::Closed => Err(input),
        }
    }

    /// The words of the oldest input still waiting, and what it is listed as. It goes
    /// on waiting until it is [`read`](Self::read).
    pub(crate) fn next(&self) -> Option<(String, Option<QueueId>)> {
        match &*self.inbox() {
            Inbox::Open { pending, .. } => pending
                .front()
                .map(|input| (input.input.text.clone(), input.listed.clone())),
            Inbox::Closed => None,
        }
    }

    /// Take the oldest input for the turn, if it is still the one listed as `id`: a
    /// person may have taken that one back since [`next`](Self::next) named it.
    pub(crate) fn read(&self, id: Option<&QueueId>) -> Option<Accepted> {
        self.remove(|pending| {
            let input = pending.front()?;
            (input.listed.as_ref() == id).then_some(0)
        })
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
    pub(crate) fn close(&self) -> Vec<Accepted> {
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
