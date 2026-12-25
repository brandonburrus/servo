//! Lines that the session did not take, on their way back to the prompt.
//!
//! One interrupt refuses every line that waits for the provider's key, each in the answer to
//! its own call. They come back together, as they were typed one after the other and with one
//! word about it, so the first of them waits a moment for the rest.

use servo_agent_sdk::Error;
use tokio::time::Instant;

use super::{Attended, QUIET};
use crate::app::ERROR_ABOVE;
use crate::queue::{Returned, Ticket};

pub(super) struct Refused {
    lines: Vec<Returned>,
    /// Why, each reason once, and what to do about it.
    problems: Vec<(String, String)>,
    /// When they come back, answered for or not.
    until: Instant,
}

impl Attended<'_> {
    /// Take in that the session did not take the line of `ticket`.
    pub(super) fn refuse(&mut self, ticket: Ticket, error: &Error, fallback: &str) {
        let refused = self.refused.get_or_insert_with(|| Refused {
            lines: Vec::new(),
            problems: Vec::new(),
            until: Instant::now() + QUIET,
        });
        let problem = error.to_string();
        if !refused.problems.iter().any(|(said, _)| *said == problem) {
            let hint = crate::error_hint::hint(error, fallback);
            refused.problems.push((problem, hint));
        }
        let line = self.shared.app().queue.taken_back(ticket);
        refused.lines.extend(line);
        self.follow_refused();
    }

    /// Give the lines back once no other is on its way, or they waited long enough.
    pub(super) fn follow_refused(&mut self) {
        let owed = self.shared.app().queue.is_owed_an_answer();
        let waits = |refused: &Refused| owed && Instant::now() < refused.until;
        if !self.refused.as_ref().is_some_and(waits) {
            self.give_back_refused();
            self.stopped &= owed;
        }
    }

    pub(super) fn give_back_refused(&mut self) {
        let Some(refused) = self.refused.take() else {
            return;
        };
        self.dirty = true;
        let mut app = self.shared.app();
        if self.stopped {
            return app.come_back_together(refused.lines, "you asked to stop");
        }
        for (problem, hint) in refused.problems {
            app.report(problem, hint);
        }
        app.come_back_together(refused.lines, ERROR_ABOVE);
    }

    /// Keep the lines to be recalled, for there is no prompt any more to give them back to.
    pub(super) fn keep_refused(&mut self) {
        let mut app = self.shared.app();
        for returned in self
            .refused
            .take()
            .into_iter()
            .flat_map(|refused| refused.lines)
        {
            app.recall(&returned.line.draft.text);
        }
    }
}
