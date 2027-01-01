//! State scoped to one turn, plus the hand-off inbox a turn reads from.

use std::sync::PoisonError;

use super::*;

/// What the model said last in a turn, as the log has it.
///
/// [`TurnOutcome::text`](servo_agent_plugin_sdk::TurnOutcome) is made for a screen, so it is
/// without the characters that steer a terminal. This has them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LastReply {
    /// Its answer text, redacted.
    pub text: String,
    /// Whether the text had a secret, which it now has a marker for.
    pub redacted: bool,
}

impl LastReply {
    #[must_use]
    pub fn new(text: impl Into<String>, redacted: bool) -> Self {
        Self {
            text: text.into(),
            redacted,
        }
    }

    pub(super) fn of(blocks: &[AssistantBlock], redacted: bool) -> Self {
        let text: String = blocks
            .iter()
            .filter_map(|block| match block {
                AssistantBlock::Text(block) => Some(block.text.as_str()),
                _ => None,
            })
            .collect();
        Self::new(text, redacted)
    }
}

/// What the last reply means for the end of its turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Ending {
    /// The model works on, or the turn has no reply yet.
    #[default]
    Working,
    /// It had no calls, and was refused, filtered, or cut off.
    Broken,
    /// It is an answer, which the turn can end with.
    Answered,
}

/// Why the running turn was cancelled. The token alone does not say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CancelCause {
    /// Somebody interrupted it, or whoever asked for its answer went away.
    #[default]
    Interrupt,
    /// Somebody interrupted the run that it is in.
    RunInterrupted,
    /// The session ends.
    SessionEnd,
    /// The time of the run that it is in is up.
    OutOfTime,
}

/// [`CancelCause`] as the turn and the task that drives it share it. Set before the token
/// is cancelled.
#[derive(Clone, Debug, Default)]
pub(crate) struct CancelSource(Arc<Mutex<CancelCause>>);

impl CancelSource {
    pub(crate) fn set(&self, cause: CancelCause) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = cause;
    }

    pub(crate) fn get(&self) -> CancelCause {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What tool a session offers the model, and what becomes of a call.
#[derive(Clone, Debug, Default)]
pub(super) enum ToolMode {
    /// `bash`, and a call runs.
    #[default]
    Runs,
    /// No tool. A call that comes all the same is refused.
    Offerless,
    /// These, word for word as another session offers them, and every call is refused.
    Refuses(Vec<ToolDefinition>),
}

/// Turn-scoped bookkeeping that is reset when a new turn begins.
pub(super) struct TurnState {
    /// The turn that started and has not finished, when one is open.
    ///
    /// Kept here because the task that drives the turns can unwind inside one: a
    /// provider that panics leaves the log with a `turn.started` and no ending
    /// unless something outside the turn knows which turn it was.
    pub(super) open: Option<TurnId>,
    /// Whether a turn began since the session was opened.
    pub(super) any_began: bool,
    /// The calls the reply whose record is being committed announced, from just
    /// before that commit until the transcript holds the reply.
    pub(super) announcing: Option<Vec<ToolCall>>,
    /// Whether the attachment-degradation warning was already committed this
    /// turn, so a later round does not repeat it.
    pub(super) degrade_noted: AtomicBool,
    /// Whether the last turn's final reply stopped at the output token limit.
    pub(super) last_reply_truncated: bool,
    /// Whether that reply was a refusal or one the endpoint's content filter
    /// ended, which a parent must not take for an answer to its task.
    pub(super) last_reply_refused: bool,
    /// That reply itself.
    pub(super) last_reply: Option<LastReply>,
    /// How that reply ended, as [`Ending`] counts it.
    pub(super) ending: Ending,
    /// What `tool_after` handlers gave the model since its last reply, which it reads after
    /// the results of all the reply's calls.
    pub(super) hook_texts: Vec<HookText>,
    /// How often a `pre_turn_end` handler kept the turn going.
    pub(super) continued: u32,
    /// Where the task that drives this session leaves input for the running turn.
    pub(super) steering: Steering,
}

impl TurnState {
    pub(super) fn new() -> Self {
        Self {
            open: None,
            any_began: false,
            announcing: None,
            degrade_noted: AtomicBool::new(false),
            last_reply_truncated: false,
            last_reply_refused: false,
            last_reply: None,
            ending: Ending::default(),
            hook_texts: Vec::new(),
            continued: 0,
            steering: Steering::default(),
        }
    }

    /// Reset the per-turn flags before a new turn starts.
    pub(super) fn begin(&mut self) {
        self.any_began = true;
        self.last_reply_truncated = false;
        self.last_reply_refused = false;
        self.last_reply = None;
        self.ending = Ending::default();
        self.hook_texts.clear();
        self.continued = 0;
        self.degrade_noted.store(false, Ordering::Relaxed);
    }
}
