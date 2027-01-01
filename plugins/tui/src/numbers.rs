//! The issues and pull requests that a `#` on the line can name, as the session offers them.
//!
//! They are asked for as the files are (`files.rs`), and a list of them opens only once the
//! session has said that the project has some.

use std::collections::HashMap;
use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::BoxFuture;
use servo_agent_plugin_sdk::{Completions, GithubState, SessionHandle};

use crate::menu::{Candidate, Kind};
use crate::offers::row;

/// Ask `session` what finishes `typed`.
pub(crate) fn ask(
    session: &Arc<dyn SessionHandle>,
    typed: String,
) -> BoxFuture<'static, Completions> {
    let session = Arc::clone(session);
    async move {
        let offered = session.complete_reference(&typed).await;
        // A host that is older than this terminal knows no issues.
        offered.unwrap_or_else(|_| Completions::default().with_absent(true))
    }
    .boxed()
}

/// What the session last offered.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Numbers {
    rows: Vec<Candidate>,
    known: Known,
    /// Why nobody can say what there is.
    problem: Option<String>,
    /// What was typed of the number that the rows are for.
    typed: String,
    /// How each number that was offered or asked about stands, as far as it is known.
    states: HashMap<String, Option<GithubState>>,
}

/// What the session said of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Known {
    /// Nothing yet.
    #[default]
    Unasked,
    /// A `#` is only a character here.
    Absent,
    /// They are being read.
    Reading,
    /// What is not offered is not among the latest.
    Read,
}

impl Numbers {
    /// Take in the answer for `typed`. Says whether it changes what is shown.
    pub(crate) fn offer(&mut self, typed: &str, offered: Completions) -> bool {
        let known = match (offered.absent, offered.reading) {
            (true, _) => Known::Absent,
            (false, true) => Known::Reading,
            (false, false) => Known::Read,
        };
        let rows = offered.rows.into_iter().map(|offered| Candidate {
            kind: Kind::Number,
            ..row(offered)
        });
        let rows: Vec<Candidate> = rows.collect();
        let problem = offered
            .problem
            .map(|problem| servo_agent_plugin_sdk::display_safe(&problem).into_owned());
        let mut states = self.states.clone();
        states.extend(rows.iter().map(|row| (row.name.clone(), row.state)));
        if known == Known::Read && !typed.is_empty() {
            states.entry(typed.to_owned()).or_default();
        }
        let next = Self {
            rows,
            known,
            problem,
            typed: typed.to_owned(),
            states,
        };
        let changed = *self != next;
        *self = next;
        changed
    }

    /// Whether the session may know numbers: until it says otherwise, it is told of them.
    pub(crate) fn may_be_named(&self) -> bool {
        self.known != Known::Absent
    }

    /// Whether the session said that there are some.
    pub(crate) fn are_named(&self) -> bool {
        matches!(self.known, Known::Reading | Known::Read)
    }

    /// Whether nobody asked yet.
    pub(crate) fn unasked(&self) -> bool {
        self.known == Known::Unasked
    }

    /// Have what is known asked for again, which may be something else now.
    pub(crate) fn forget(&mut self) {
        *self = Self::default();
    }

    /// Whether more may be offered for `typed` than there is.
    pub(crate) fn reading(&self, typed: &str) -> bool {
        self.known == Known::Reading || self.typed != typed
    }

    /// How `number` stands, if that is known.
    pub(crate) fn state(&self, number: &str) -> Option<GithubState> {
        self.states.get(number).copied().flatten()
    }

    /// Whether the session was asked how `number` stands, and said what it knows.
    pub(crate) fn asked_about(&self, number: &str) -> bool {
        self.states.contains_key(number)
    }

    pub(crate) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// The rows for `typed`, which can have gone on since they were offered.
    pub(crate) fn matching(&self, typed: &str) -> Vec<Candidate> {
        let rows = self.rows.iter();
        rows.filter(|row| row.name.starts_with(typed))
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests;
