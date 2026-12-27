//! The issues and pull requests that a `#` on the line can name, as the session offers them.
//!
//! They are asked for as the files are (`files.rs`), and a list of them opens only once the
//! session has said that the project has some.

use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::BoxFuture;
use servo_agent_sdk::{Completions, SessionHandle};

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
#[derive(Debug, Default)]
pub(crate) struct Numbers {
    rows: Vec<Candidate>,
    known: Known,
    /// Why nobody can say what there is.
    problem: Option<String>,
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
    /// Take in an answer. Says whether it changes what is shown.
    pub(crate) fn offer(&mut self, offered: Completions) -> bool {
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
            .map(|problem| servo_agent_sdk::display_safe(&problem).into_owned());
        let changed = self.known != known || self.rows != rows || self.problem != problem;
        (self.known, self.rows, self.problem) = (known, rows, problem);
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

    pub(crate) fn reading(&self) -> bool {
        self.known == Known::Reading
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
