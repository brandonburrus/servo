//! Asking the session whether an agent takes a line, which it does when the line starts with the
//! agent's name and names none after it.
//!
//! The session knows the agents and this surface may not, so it is asked about each line that
//! starts with a name. What it does not give to an agent is sent as any other line is.

use servo_agent_sdk::{DirectLine, Result};

use super::Attended;
use super::placing::Outgoing;
use crate::calls::{Came, Kind};
use crate::held::Line;
use crate::mention::{Mention, for_an_agent};

/// What to do about a line that an agent could not be given.
const CHANGE: &str = "change the line, or send it without the agent's name";

/// A line that an agent may take, as it is sent when none does.
pub(crate) struct ForAgent {
    outgoing: Outgoing,
    mentions: Vec<Mention>,
    /// The line as it was typed, for when it comes back.
    typed: Option<Line>,
}

impl Attended<'_> {
    /// Send what the person typed, to the agent it starts with if that takes it.
    pub(super) fn send_typed(&mut self, mut outgoing: Outgoing, mentions: Vec<Mention>) {
        let Some(asked) = outgoing.input().and_then(|input| for_an_agent(input)) else {
            return self.send_with(outgoing, mentions);
        };
        self.dirty = true;
        let line = Box::new(ForAgent {
            outgoing,
            mentions,
            typed: self.shared.app().asks_for_an_agent(&asked.text),
        });
        self.call(Kind::Direct, |session| async move {
            let taken = session.direct(asked).await;
            Came::Directed { taken, line }
        });
    }

    /// Take in what became of `line`. `shown` is that its session is still on screen.
    pub(super) fn directed(
        &mut self,
        taken: Result<Option<DirectLine>>,
        line: ForAgent,
        shown: bool,
    ) {
        let ForAgent {
            outgoing,
            mentions,
            typed,
        } = line;
        let words = outgoing.typed();
        if shown {
            self.shared.app().has_asked_for_an_agent(typed);
        }
        match taken {
            Ok(Some(agent)) => self.shared.app().told_an_agent(&words, agent.notes),
            // It was for a session that nobody looks at now, so it goes to none.
            _ if !shown => self.shared.app().recall(&words),
            Ok(None) => self.send_with(outgoing, mentions),
            Err(error) => {
                let hint = crate::error_hint::hint(&error, CHANGE);
                self.shared.app().unsent(words, error.to_string(), hint);
            }
        }
    }
}

#[cfg(test)]
mod tests;
