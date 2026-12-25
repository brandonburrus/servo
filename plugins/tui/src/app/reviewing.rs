//! What the reviewer of the permission mode `auto` is doing, read off the events of
//! the session.

use std::time::{Duration, Instant};

use servo_agent_sdk::{CallId, EventPayload, PERMISSIONS_ID, ReviewResult};

use super::{Conversation, PATH_CELLS, cut};

/// How long a call waits before the status row says what for.
const WAITS: Duration = Duration::from_secs(1);
/// How many reviews in a row fail before the status row says so.
const FAILURES: u32 = 3;

/// The reviews of this session, as far as the surface shows them.
#[derive(Debug, Default)]
pub(crate) struct Reviews {
    /// Since when a call the model made has neither started nor been stopped. No event
    /// says that a review has begun, and in `auto` it is what a call waits for.
    waiting: Option<Instant>,
    /// How many failed since the last one that did not.
    failures: u32,
    /// The flagged line a call was not run for: its call, the line, and why.
    held: Option<(CallId, String, String)>,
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
                call_id,
                line,
                result,
                reason,
                ..
            } => {
                self.waiting = None;
                self.failures = match result {
                    ReviewResult::Failed => self.failures.saturating_add(1),
                    _ => 0,
                };
                self.held = match (result, call_id) {
                    (ReviewResult::Flag, Some(call_id)) => Some((
                        call_id.clone(),
                        line.clone(),
                        reason.clone().unwrap_or_default(),
                    )),
                    _ => None,
                };
            }
            _ => {}
        }
        // The owner answers for that line, so it is not the reviewer that holds it.
        if matches!(payload, EventPayload::PermissionRequested { .. }) {
            self.held = None;
        }
    }

    /// What the status row adds to the mode.
    pub(super) fn state(&self) -> Option<&'static str> {
        if self.waiting.is_some_and(|since| since.elapsed() >= WAITS) {
            Some("reviewing")
        } else if self.failures >= FAILURES {
            Some("the reviewer is not answering")
        } else {
            None
        }
    }
}

impl Conversation {
    /// Show a call that was refused because its line was flagged. `false` when that is
    /// not why it was refused.
    pub(super) fn held_back(&mut self, call_id: &CallId, plugin: &str) -> bool {
        let held = self.reviews.held.take();
        let Some((_, line, reason)) =
            held.filter(|(held, ..)| held == call_id && plugin == PERMISSIONS_ID)
        else {
            return false;
        };
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        self.warning(
            format!("Held back `{}`: {reason}", cut(line, PATH_CELLS)),
            "the agent was told why and can try another way; /permissions shows the latest \
             reviews",
        );
        true
    }
}

#[cfg(test)]
mod tests;
