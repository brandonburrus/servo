//! The other sessions that an `&` on the line can name, as the session offers them.
//!
//! They are asked for as the numbers are (`numbers.rs`): those of this project, and those of
//! every project once the person took the row for it.

use std::ops::Range;
use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::BoxFuture;
use servo_agent_plugin_sdk::palette::Role;
use servo_agent_plugin_sdk::{CompletionKind, Completions, SessionHandle};

use crate::input::Draft;
use crate::menu::{Candidate, Kind, Mention};
use crate::offers::row;

/// What a question about every project begins with. No name that is typed has it, because a
/// name is on one line.
const EVERYWHERE: char = '\n';

/// Ask `session` what [`OtherSessions::question`] wants to know.
pub(crate) fn ask(
    session: &Arc<dyn SessionHandle>,
    question: String,
) -> BoxFuture<'static, Completions> {
    let session = Arc::clone(session);
    async move {
        let typed = question.trim_start_matches(EVERYWHERE);
        let all = question.starts_with(EVERYWHERE);
        let offered = session.complete_session(typed, all).await;
        // One that cannot say has none to offer.
        offered.unwrap_or_else(|_| Completions::default().with_absent(true))
    }
    .boxed()
}

/// What the session last offered.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct OtherSessions {
    rows: Vec<Candidate>,
    /// The question that the rows answer, or nothing while there was no answer.
    answers: Option<String>,
    /// Whether there is none that an `&` could name.
    absent: bool,
    /// Where the name begins that is looked for in all projects.
    everywhere: Option<usize>,
}

impl OtherSessions {
    /// What to ask about `naming`, the name that is being typed. All projects are looked
    /// through for one name only.
    pub(crate) fn question(&mut self, naming: Option<&Mention>) -> Option<String> {
        let at = naming.map(|naming| naming.range.start);
        self.everywhere = self.everywhere.filter(|_| at == self.everywhere);
        naming.map(|naming| self.asking(&naming.query))
    }

    fn asking(&self, typed: &str) -> String {
        match self.everywhere {
            Some(_) => format!("{EVERYWHERE}{typed}"),
            None => typed.to_owned(),
        }
    }

    /// Look through all projects for the name that begins at `at`.
    pub(crate) fn look_everywhere(&mut self, at: usize) {
        self.everywhere = Some(at);
    }

    /// Take in the answer to `question`. Says whether it changes what is shown.
    pub(crate) fn offer(&mut self, question: &str, offered: Completions) -> bool {
        let rows = offered.rows.into_iter().map(|offered| {
            let kind = match offered.kind {
                Some(CompletionKind::Elsewhere) => Kind::Everywhere,
                _ => Kind::Session,
            };
            Candidate {
                kind,
                ..row(offered)
            }
        });
        let next = Self {
            rows: rows.collect(),
            answers: Some(question.to_owned()),
            absent: offered.absent,
            everywhere: self.everywhere,
        };
        let changed = *self != next;
        *self = next;
        changed
    }

    /// Whether the session said that there are some.
    pub(crate) fn are_named(&self) -> bool {
        self.answers.is_some() && !self.absent
    }

    /// Whether the rows are not yet those for `typed`.
    pub(crate) fn reading(&self, typed: &str) -> bool {
        self.answers.as_deref() != Some(self.asking(typed).as_str())
    }

    /// The rows for `typed`, which can have gone on since they were offered.
    pub(crate) fn matching(&self, typed: &str) -> Vec<Candidate> {
        if !self.reading(typed) {
            return self.rows.clone();
        }
        let typed = typed.to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&typed);
        // How many more there are is known only for what was asked.
        let fits = |row: &&Candidate| {
            row.kind == Kind::Session
                && (has(&row.name) || row.label.as_deref().is_some_and(has) || has(&row.summary))
        };
        self.rows.iter().filter(fits).cloned().collect()
    }

    /// The names in `draft`, which are only characters where there is no other session.
    pub(crate) fn marks(&self, draft: &Draft) -> Vec<(Range<usize>, Role)> {
        if self.absent {
            return Vec::new();
        }
        let names = crate::mention::sessions(draft).into_iter();
        names.map(|range| (range, Role::Session)).collect()
    }
}

#[cfg(test)]
mod tests;
