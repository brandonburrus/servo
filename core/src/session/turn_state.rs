//! State scoped to one turn, plus the hand-off inbox a turn reads from.

use super::*;

/// Turn-scoped bookkeeping that is reset when a new turn begins.
pub(super) struct TurnState {
    /// The turn that started and has not finished, when one is open.
    ///
    /// Kept here because the task that drives the turns can unwind inside one: a
    /// provider that panics leaves the log with a `turn.started` and no ending
    /// unless something outside the turn knows which turn it was.
    pub(super) open: Option<TurnId>,
    /// The calls the reply whose record is being committed announced, from just
    /// before that commit until the transcript holds the reply.
    pub(super) announcing: Option<Vec<ToolCall>>,
    /// Whether those calls were announced by a commit that may not have reached
    /// the transcript yet.
    pub(super) just_announcing: bool,
    /// Whether the attachment-degradation warning was already committed this
    /// turn, so a later round does not repeat it.
    pub(super) degrade_noted: AtomicBool,
    /// Whether the last turn's final reply stopped at the output token limit.
    pub(super) last_reply_truncated: bool,
    /// Whether that reply was a refusal or one the endpoint's content filter
    /// ended, which a parent must not take for an answer to its task.
    pub(super) last_reply_refused: bool,
    /// Where the task that drives this session leaves input for the running turn.
    pub(super) steering: Steering,
}

impl TurnState {
    pub(super) fn new() -> Self {
        Self {
            open: None,
            announcing: None,
            just_announcing: false,
            degrade_noted: AtomicBool::new(false),
            last_reply_truncated: false,
            last_reply_refused: false,
            steering: Steering::default(),
        }
    }

    /// Reset the per-turn flags before a new turn starts.
    pub(super) fn begin(&mut self) {
        self.last_reply_truncated = false;
        self.last_reply_refused = false;
        self.degrade_noted.store(false, Ordering::Relaxed);
    }
}
