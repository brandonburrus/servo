//! Lines sent before there was anything to send them to.
//!
//! `Enter` is not refused while the surface is still getting ready: the line waits here
//! and goes in its turn. It is kept as it was typed and not as what it comes to, because
//! that is only known once the session is open: which files its `@` names, whether a
//! word is a skill, and what the sandbox protects. The app reads it when it goes.

use std::collections::VecDeque;

use crate::input::Draft;

/// A line, and which of the two submit keys sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) draft: Draft,
    pub(crate) alternate: bool,
}

impl Line {
    /// Whether it is a command for the person's shell, which only runs between turns.
    pub(crate) fn runs_a_command(&self) -> bool {
        self.draft.typed_at(0) && self.draft.text.starts_with('!')
    }

    /// Whether `Enter` runs it instead of sending it: a `/` or a `!` that was typed
    /// opens it.
    pub(crate) fn is_command(&self) -> bool {
        self.draft.typed_at(0) && self.draft.text.starts_with(['/', '!'])
    }
}

/// Where lines that will not be sent go back to.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Back {
    /// What goes to the field, as one draft.
    pub(crate) field: Option<Draft>,
    /// The commands that go to the input history, oldest first.
    pub(crate) history: Vec<String>,
}

/// The lines that are waiting, oldest first.
#[derive(Debug, Default)]
pub(crate) struct Held {
    lines: VecDeque<Line>,
    /// Whether nothing may go yet.
    barred: bool,
}

impl Held {
    /// Let nothing go until [`Held::unbar`]: there is nothing to send a line to.
    pub(crate) fn bar(&mut self) {
        self.barred = true;
    }

    pub(crate) fn unbar(&mut self) {
        self.barred = false;
    }

    /// Whether a line sent now has to wait: nothing may go, or one is waiting ahead of it.
    pub(crate) fn takes(&self) -> bool {
        self.barred || !self.lines.is_empty()
    }

    pub(crate) fn push(&mut self, line: Line) {
        self.lines.push_back(line);
    }

    /// The line whose turn it is, if it can go. `idle` is whether the session is at rest,
    /// which a command for the shell has to wait for, and everything behind it with it.
    pub(crate) fn next(&mut self, idle: bool) -> Option<Line> {
        let waits = self.barred || (!idle && self.lines.front()?.runs_a_command());
        if waits { None } else { self.lines.pop_front() }
    }

    /// What each line says, as the person typed it.
    pub(crate) fn texts(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().map(|line| line.draft.text.as_str())
    }

    /// Take back everything that waits, behind `failed` when a line did not go.
    ///
    /// The field is read by its first character, so lines put in it together would all be
    /// what the first one is: the words after a `!` line would be run by the shell. One
    /// line with nothing to put it with goes back as it was typed. Otherwise only words
    /// go to the field, and each command to the history, to be recalled by itself.
    pub(crate) fn take_back(&mut self, failed: Option<Line>, field_is_empty: bool) -> Back {
        let lines: Vec<Line> = failed.into_iter().chain(self.lines.drain(..)).collect();
        let whole = field_is_empty && lines.len() == 1;
        let (commands, words): (Vec<Line>, Vec<Line>) = lines
            .into_iter()
            .partition(|line| !whole && line.is_command());
        Back {
            field: words.into_iter().map(|line| line.draft).reduce(Draft::then),
            history: commands.into_iter().map(|line| line.draft.text).collect(),
        }
    }
}

#[cfg(test)]
mod tests;
