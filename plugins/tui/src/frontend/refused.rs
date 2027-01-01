//! Lines that the session did not take or that no turn read, on their way back to the prompt.
//!
//! One interrupt refuses every line that waits for the provider's key: the first with the end
//! of its turn, and each of the others in the answer to its own call. They come back together,
//! as they were typed one after the other and with one word about it, so the first to be heard
//! of waits a moment for the rest.

use servo_agent_plugin_sdk::{Error, TurnReason};
use tokio::time::Instant;

use super::{Attended, QUIET};
use crate::app::ERROR_ABOVE;
use crate::mention;
use crate::queue::{Returned, Ticket};

pub(super) struct Refused {
    lines: Vec<Returned>,
    /// Why, each reason once, and what to do about it.
    problems: Vec<(String, String)>,
    /// How the last turn ended that was to read one of them.
    ended: Option<TurnReason>,
    /// When they come back, answered for or not.
    until: Instant,
}

impl Refused {
    fn new() -> Self {
        Self {
            lines: Vec::new(),
            problems: Vec::new(),
            ended: None,
            until: Instant::now() + QUIET,
        }
    }

    /// Why they were not sent, when nobody here asked for it.
    fn why(&self) -> &'static str {
        match self.ended {
            Some(TurnReason::Interrupted) if self.problems.is_empty() => "the turn was cancelled",
            Some(TurnReason::Stopped) if self.problems.is_empty() => "the turn was stopped",
            _ => ERROR_ABOVE,
        }
    }
}

/// What to do about a message that was refused with its files.
const WITHOUT_THE_FILE: &str = "remove the file, or change the model with /model";

/// Whether `line` was sent with a file, or may have been for a path it names.
fn carries_files(line: &Returned) -> bool {
    let draft = &line.line.draft;
    line.had_files || !draft.attachments().is_empty() || !mention::ranges(draft).is_empty()
}

impl Attended<'_> {
    /// Take in that the session did not take the line of `ticket`.
    pub(super) fn refuse(&mut self, ticket: Ticket, error: &Error, fallback: &str) {
        let line = self.shared.app().queue.taken_back(ticket);
        let refused = self.shown.refused.get_or_insert_with(Refused::new);
        let problem = error.to_string();
        if !refused.problems.iter().any(|(said, _)| *said == problem) {
            // The model may not take the kind, and the session may have no room for the file.
            let fallback = match error {
                Error::Invalid(_) if line.as_ref().is_some_and(carries_files) => WITHOUT_THE_FILE,
                _ => fallback,
            };
            let hint = crate::error_hint::hint(error, fallback);
            refused.problems.push((problem, hint));
        }
        refused.lines.extend(line);
        self.follow_refused();
    }

    /// Give the lines back once no other is on its way, or they waited long enough.
    pub(super) fn follow_refused(&mut self) {
        self.hear_unread();
        let owed = self.shared.app().is_undecided();
        let waits = |refused: &Refused| owed && Instant::now() < refused.until;
        if !self.shown.refused.as_ref().is_some_and(waits) {
            self.give_back_refused();
            self.shown.stopped &= owed;
        }
    }

    /// Take in the lines whose turn ended without reading them.
    fn hear_unread(&mut self) {
        for (line, ended) in self.shared.app().queue.unread() {
            let refused = self.shown.refused.get_or_insert_with(Refused::new);
            refused.lines.push(line);
            refused.ended = Some(ended);
        }
    }

    pub(super) fn give_back_refused(&mut self) {
        self.hear_unread();
        let Some(refused) = self.shown.refused.take() else {
            return;
        };
        self.dirty = true;
        let mut app = self.shared.app();
        if self.shown.stopped {
            return app.come_back_together(refused.lines, "you asked to stop");
        }
        let why = refused.why();
        for (problem, hint) in refused.problems {
            app.report(problem, hint);
        }
        app.come_back_together(refused.lines, why);
    }

    /// Keep the lines to be recalled, for there is no prompt any more to give them back to.
    pub(super) fn keep_refused(&mut self) {
        self.hear_unread();
        let mut app = self.shared.app();
        for returned in self
            .shown
            .refused
            .take()
            .into_iter()
            .flat_map(|refused| refused.lines)
        {
            app.recall(&returned.line.draft.words());
        }
    }
}
