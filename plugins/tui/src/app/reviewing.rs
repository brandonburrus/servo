//! What the reviewer of the permission mode `auto` is doing, read off the events of
//! the session.

use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::{CallId, EventPayload, PERMISSIONS_ID, ReviewResult};

use super::Conversation;

/// How long a call waits before the row over the prompt says what for.
const WAITS: Duration = Duration::from_secs(1);
/// How many reviews in a row fail before the row under the prompt says so.
const FAILURES: u32 = 3;

/// The reviews of this session, as far as the surface shows them.
#[derive(Debug, Default)]
pub(crate) struct Reviews {
    /// Since when a call the model made has neither started nor been stopped. No event
    /// says that a review has begun, and in `auto` it is what a call waits for.
    waiting: Option<Instant>,
    /// How many failed since the last one that did not.
    failures: u32,
    /// The call whose line was flagged last, until the owner is asked about it.
    flagged: Option<CallId>,
}

impl Reviews {
    /// Take in one event. `replayed` is one of the log, whose waits are over.
    pub(super) fn saw(&mut self, payload: &EventPayload, replayed: bool) {
        match payload {
            // The call after the one that ended, if there is one, waits from here.
            EventPayload::ModelResponse { .. }
            | EventPayload::ToolFinished { .. }
            | EventPayload::ToolVetoed { .. } => {
                self.waiting = (!replayed).then(Instant::now);
            }
            EventPayload::ToolStarted { .. }
            | EventPayload::PermissionRequested { .. }
            | EventPayload::ModelRequest { .. }
            | EventPayload::TurnFinished { .. } => self.waiting = None,
            EventPayload::PermissionReviewed {
                call_id, result, ..
            } => {
                self.waiting = None;
                self.failures = match result {
                    ReviewResult::Failed => self.failures.saturating_add(1),
                    _ => 0,
                };
                self.flagged = match result {
                    ReviewResult::Flag => call_id.clone(),
                    _ => None,
                };
            }
            _ => {}
        }
        // The owner answers for that line, so it is not the reviewer that refuses it.
        if matches!(payload, EventPayload::PermissionRequested { .. }) {
            self.flagged = None;
        }
    }

    /// No call waits any more, whatever became of it.
    pub(super) fn rests(&mut self) {
        self.waiting = None;
    }

    /// Whether a call waits for the reviewer, for longer than a moment.
    pub(crate) fn waits(&self) -> bool {
        self.waiting.is_some_and(|since| since.elapsed() >= WAITS)
    }

    /// Whether the reviewer has stopped answering, so that every call it is asked about
    /// is refused.
    pub(crate) fn is_silent(&self) -> bool {
        self.failures >= FAILURES
    }
}

impl Conversation {
    /// Whether a call was refused because its line was flagged. The transcript leaves
    /// that out: the model is told and looks for another way, and `/permissions` lists it.
    pub(super) fn refused_by_reviewer(&mut self, call_id: &CallId, plugin: &str) -> bool {
        let flagged = self.reviews.flagged.take();
        plugin == PERMISSIONS_ID && flagged.as_ref() == Some(call_id)
    }
}

#[cfg(test)]
mod tests;
