//! The agents, the files, and the resources of servers that an `@` on the line can name, as
//! the session offers them.
//!
//! The loop asks while the person types and waits for no answer. A session in this
//! process has one at once, and the list is drawn with it. Any other says it later, and
//! until then the list narrows the rows it has.

use futures::FutureExt;
use futures::future::BoxFuture;
use servo_agent_sdk::{CompletionKind, Completions};

use crate::menu::{Candidate, Kind};

/// What the session last offered.
#[derive(Debug, Default)]
pub(crate) struct Files {
    rows: Vec<Candidate>,
    known: Known,
    /// Every agent that was offered, whatever was typed then: a name on the line stays one
    /// when the cursor leaves it.
    agents: Vec<String>,
    /// Whether those are all there are.
    has_every_agent: bool,
}

/// How far the workspace was read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Known {
    /// Nobody asked.
    #[default]
    Unasked,
    /// It is being read for the first time.
    Reading,
    /// What is not offered is not there.
    Read,
}

impl Files {
    /// The session was asked. Says whether that changes what an empty list says.
    pub(crate) fn asked(&mut self) -> bool {
        let first = self.known == Known::Unasked;
        if first {
            self.known = Known::Reading;
        }
        first
    }

    /// Take in the answer to what finishes `typed`. Says whether it changes what is shown.
    pub(crate) fn offer(&mut self, typed: &str, offered: Completions) -> bool {
        let known = match offered.reading {
            true if self.known != Known::Read => Known::Reading,
            _ => Known::Read,
        };
        let rows = offered.rows.into_iter().map(|row| Candidate {
            kind: match row.kind {
                Some(CompletionKind::Agent) => Kind::Agent,
                _ if goes_on(&row.value) => Kind::Dir,
                _ => Kind::File,
            },
            name: row.value,
            summary: row.detail,
            ..Candidate::default()
        });
        let rows: Vec<Candidate> = rows.collect();
        let offered = rows.iter().filter(|row| row.kind == Kind::Agent);
        let mut agents: Vec<String> = offered.map(|row| row.name.clone()).collect();
        // The answer has each one whose name starts like that, so any other is gone.
        let others = self.agents.iter().filter(|name| !name.starts_with(typed));
        agents.extend(others.cloned());
        agents.sort_unstable();
        self.has_every_agent |= typed.is_empty();
        let changed = self.known != known || self.rows != rows || self.agents != agents;
        (self.known, self.rows, self.agents) = (known, rows, agents);
        changed
    }

    /// The names of the agents that are known.
    pub(crate) fn agents(&self) -> &[String] {
        &self.agents
    }

    /// Whether a name that is not one of [`agents`](Self::agents) is no agent's.
    pub(crate) fn has_every_agent(&self) -> bool {
        self.has_every_agent
    }

    /// Have the agents asked for again, which may be others now.
    pub(crate) fn forget_agents(&mut self) {
        self.has_every_agent = false;
    }

    /// Whether there may be files that nobody can offer yet, so that an empty list says it
    /// waits rather than that nothing is there.
    pub(crate) fn reading(&self) -> bool {
        self.known == Known::Reading
    }

    /// The rows for `typed`, which can have gone on since they were offered.
    pub(crate) fn matching(&self, typed: &str) -> Vec<Candidate> {
        let query = typed.to_ascii_lowercase();
        let rows = self.rows.iter().filter(|row| {
            if row.kind == Kind::Agent {
                return row.name.starts_with(typed);
            }
            let whole = row.kind == Kind::Dir && row.name == typed;
            let said = [&row.name, &row.summary];
            !whole
                && said
                    .iter()
                    .any(|said| said.to_ascii_lowercase().contains(&query))
        });
        rows.cloned().collect()
    }
}

/// Whether more is typed after `name`: what a folder holds, or the rest of an address
/// that a server has many of.
fn goes_on(name: &str) -> bool {
    name.ends_with(['/', ':', '='])
}

/// The question that is out: one at a time, however fast the person types.
#[derive(Default)]
pub(crate) struct Asking {
    /// What was asked about last.
    asked: Option<String>,
    waiting: Option<BoxFuture<'static, Completions>>,
    /// Whether the last answer said that more may be found.
    more: bool,
}

impl Asking {
    /// Ask what finishes `typed`, unless it was asked about or another answer is still on
    /// its way, and give the answer if it is there at once. Nothing typed drops the
    /// question.
    pub(crate) fn follow(
        &mut self,
        typed: Option<&str>,
        ask: impl FnOnce(String) -> BoxFuture<'static, Completions>,
    ) -> Option<Completions> {
        let Some(typed) = typed else {
            *self = Self::default();
            return None;
        };
        if self.waiting.is_some() || self.asked.as_deref() == Some(typed) {
            return None;
        }
        self.asked = Some(typed.to_owned());
        self.waiting = Some(ask(typed.to_owned()));
        self.landed().now_or_never()
    }

    /// Have the same asked again, if the last answer said that it was not all.
    pub(crate) fn again(&mut self) {
        if std::mem::take(&mut self.more) {
            self.asked = None;
        }
    }

    /// What was asked about last, which is what the next answer is for.
    pub(crate) fn typed(&self) -> &str {
        self.asked.as_deref().unwrap_or_default()
    }

    /// Whether an answer is on its way.
    pub(crate) fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// The next answer. With no question out this never resolves.
    pub(crate) async fn landed(&mut self) -> Completions {
        let Some(waiting) = self.waiting.as_mut() else {
            return std::future::pending().await;
        };
        // Held in `self` while it is polled, so a `select` that drops this call
        // for another arm leaves the question where it was.
        let answer = waiting.await;
        self.waiting = None;
        self.more = answer.reading;
        answer
    }
}

#[cfg(test)]
mod tests;
