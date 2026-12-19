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
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_sdk::TurnId;

/// The hand-off point shared by the session and the task that drives it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Steering {
    inbox: Arc<Mutex<Inbox>>,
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
        pending: VecDeque<String>,
    },
}

impl Steering {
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
    pub(crate) fn offer(&self, input: String) -> Result<TurnId, String> {
        match &mut *self.inbox() {
            Inbox::Open { turn, pending } => {
                pending.push_back(input);
                Ok(turn.clone())
            }
            Inbox::Closed => Err(input),
        }
    }

    /// The oldest input still waiting, if there is one.
    pub(crate) fn pop(&self) -> Option<String> {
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
    pub(crate) fn restore(&self, input: String) {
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
    pub(crate) fn close(&self) -> Vec<String> {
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
mod tests {
    use super::*;

    fn turn(id: &str) -> TurnId {
        TurnId::from(id)
    }

    #[test]
    fn an_offer_to_an_open_inbox_names_the_turn_and_is_read_in_order() {
        let steering = Steering::default();
        steering.open(turn("turn_1"));
        assert_eq!(steering.offer("first".to_owned()), Ok(turn("turn_1")));
        assert_eq!(steering.offer("second".to_owned()), Ok(turn("turn_1")));
        assert_eq!(steering.pop().as_deref(), Some("first"));
        assert_eq!(steering.pop().as_deref(), Some("second"));
        assert_eq!(steering.pop(), None);
    }

    #[test]
    fn a_closed_inbox_refuses_an_offer_so_the_caller_queues_it() {
        let steering = Steering::default();
        assert_eq!(
            steering.offer("early".to_owned()),
            Err("early".to_owned()),
            "an inbox no turn has opened takes nothing and gives the input back"
        );
        steering.open(turn("turn_1"));
        assert!(steering.close_if_empty());
        assert_eq!(steering.offer("late".to_owned()), Err("late".to_owned()));
        assert_eq!(steering.pop(), None, "a refused offer left nothing behind");
    }

    #[test]
    fn closing_for_a_final_reply_waits_for_what_is_already_pending() {
        let steering = Steering::default();
        steering.open(turn("turn_1"));
        steering
            .offer("pending".to_owned())
            .expect("the inbox is open");
        assert!(
            !steering.close_if_empty(),
            "an input already accepted is read before the turn may finish"
        );
        assert_eq!(
            steering.offer("still open".to_owned()),
            Ok(turn("turn_1")),
            "a failed close leaves the inbox open"
        );
        assert_eq!(steering.pop().as_deref(), Some("pending"));
        assert_eq!(steering.pop().as_deref(), Some("still open"));
        assert!(steering.close_if_empty());
    }

    #[test]
    fn closing_hands_back_what_was_never_read_oldest_first() {
        let steering = Steering::default();
        steering.open(turn("turn_1"));
        steering.offer("one".to_owned()).expect("the inbox is open");
        steering.offer("two".to_owned()).expect("the inbox is open");
        assert_eq!(steering.close(), vec!["one", "two"]);
        assert_eq!(steering.offer("after".to_owned()), Err("after".to_owned()));
    }

    #[test]
    fn closing_twice_finds_nothing_the_second_time() {
        let steering = Steering::default();
        steering.open(turn("turn_1"));
        steering.offer("one".to_owned()).expect("the inbox is open");
        assert_eq!(steering.close().len(), 1);
        assert!(steering.close().is_empty());
        assert!(
            Steering::default().close().is_empty(),
            "an inbox that never opened has nothing to give back"
        );
    }

    #[test]
    fn opening_for_a_new_turn_drops_what_the_last_one_left() {
        let steering = Steering::default();
        steering.open(turn("turn_1"));
        steering
            .offer("stale".to_owned())
            .expect("the inbox is open");
        steering.open(turn("turn_2"));
        assert_eq!(steering.pop(), None);
        assert_eq!(steering.offer("fresh".to_owned()), Ok(turn("turn_2")));
    }

    #[test]
    fn opening_again_for_the_turn_already_open_keeps_what_it_holds() {
        let steering = Steering::default();
        steering.open(turn("turn_1"));
        steering
            .offer("accepted".to_owned())
            .expect("the inbox is open");
        steering.open(turn("turn_1"));
        assert_eq!(
            steering.pop().as_deref(),
            Some("accepted"),
            "the second opener must not discard what the first accepted"
        );
    }

    #[test]
    fn a_restored_input_is_read_before_the_ones_behind_it() {
        let steering = Steering::default();
        steering.open(turn("turn_1"));
        steering
            .offer("first".to_owned())
            .expect("the inbox is open");
        steering
            .offer("second".to_owned())
            .expect("the inbox is open");
        let popped = steering.pop().expect("something is waiting");
        steering.restore(popped);
        assert_eq!(steering.close(), vec!["first", "second"]);
    }

    #[test]
    fn a_poisoned_lock_does_not_stop_a_session_taking_input() {
        let steering = Steering::default();
        steering.open(turn("turn_1"));
        let poisoner = steering.clone();
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.inbox.lock().unwrap();
            panic!("a turn unwound holding the inbox");
        })
        .join();
        assert_eq!(steering.offer("after".to_owned()), Ok(turn("turn_1")));
    }
}
