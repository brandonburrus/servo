//! Lines sent before there was anything to send them to.
//!
//! `Enter` is not refused while the surface is still getting ready: the line waits here
//! and goes in its turn. It is kept as it was typed and not as what it comes to, because
//! that is only known once the session is open: which files its `@` names, whether a
//! word is a skill, and what the sandbox protects. The app reads it when it goes.
//!
//! One that has gone holds the rest until its work is said to have done well. Anything
//! else sends none of them, saying nothing included, so a way for work to end that nobody
//! thought of is one that holds them back.

use std::collections::VecDeque;

use servo_agent_sdk::TurnReason;

use crate::input::Draft;

/// What a line that was let go started, which alone can say that it went well.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Work {
    /// A turn of the model's.
    Turn,
    /// A command for the person's shell.
    Shell,
    /// A `/` command of the surface or of a plugin.
    Command,
}

/// How work came to an end, from the best to the worst.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Ending {
    /// It did what it was for.
    Done,
    /// A command of the person's ran to a failing end of its own.
    Exited,
    /// It is over, and nothing says that it went well.
    Unsaid,
    /// It was refused, or could not be done.
    Failed,
    /// The person stopped it.
    Cancelled,
}

impl Ending {
    pub(crate) fn of_turn(reason: TurnReason) -> Self {
        match reason {
            TurnReason::Completed => Self::Done,
            TurnReason::Interrupted => Self::Cancelled,
            TurnReason::Error => Self::Failed,
            // A plugin ended it, or a reason newer than this surface did, and neither says
            // that the turn failed.
            TurnReason::Stopped | _ => Self::Unsaid,
        }
    }

    /// Whether nothing that waits is to be sent after it.
    fn holds(self) -> bool {
        self > Self::Exited
    }

    /// How a command of the person's ended. `interrupted` is that the person stopped it.
    pub(crate) fn of_shell(
        exit: Option<i32>,
        signal: Option<i32>,
        timed_out: bool,
        interrupted: bool,
    ) -> Self {
        match (exit, signal) {
            _ if interrupted => Self::Cancelled,
            _ if timed_out => Self::Failed,
            (Some(0), _) => Self::Done,
            // A signal nobody here sent is its own end too.
            (Some(_), _) | (None, Some(_)) => Self::Exited,
            // It never ran.
            (None, None) => Self::Failed,
        }
    }
}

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

    pub(crate) fn work(&self) -> Work {
        match () {
            () if self.runs_a_command() => Work::Shell,
            () if self.is_command() => Work::Command,
            () => Work::Turn,
        }
    }
}

/// Where lines that will not be sent go back to.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Back {
    /// What goes to the field, as one draft.
    pub(crate) field: Option<Draft>,
    /// How many lines that draft is made of.
    pub(crate) lines: usize,
    /// The commands that go to the input history, oldest first.
    pub(crate) history: Vec<String>,
}

/// The line that was let go while others waited behind it.
#[derive(Debug)]
struct Out {
    work: Work,
    /// The worst that has been said of how it ended and which work said it, or nothing yet.
    ending: Option<(Ending, Work)>,
}

impl Out {
    fn went_well(&self) -> bool {
        self.ending.is_some_and(|(ending, _)| !ending.holds())
    }
}

/// The lines that are waiting, oldest first.
#[derive(Debug, Default)]
pub(crate) struct Held {
    lines: VecDeque<Line>,
    /// Whether nothing may go yet.
    barred: bool,
    /// The line whose work the rest wait on.
    out: Option<Out>,
}

impl Held {
    /// Let nothing go until [`Held::unbar`]: there is nothing to send a line to, or
    /// something is going on that a line has to come after.
    pub(crate) fn bar(&mut self) {
        self.barred = true;
    }

    pub(crate) fn unbar(&mut self) {
        self.barred = false;
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lines.is_empty()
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
    /// Behind a line that has gone, the next one waits for it to have gone well too.
    pub(crate) fn next(&mut self, idle: bool) -> Option<Line> {
        let behind = self
            .out
            .as_ref()
            .is_some_and(|out| !(idle && out.went_well()));
        if self.barred || behind || (!idle && self.lines.front()?.runs_a_command()) {
            return None;
        }
        let line = self.lines.pop_front()?;
        self.behind(line.work());
        Some(line)
    }

    /// Have the lines that wait do so for `work`, which has just been started: a line that
    /// was let go, or the task the surface was started with.
    pub(crate) fn behind(&mut self, work: Work) {
        self.out = (!self.lines.is_empty()).then_some(Out { work, ending: None });
    }

    /// Have the line that was just sent wait for `work`, which is going on. The lines ahead
    /// of it do already, unless there are none.
    pub(crate) fn join(&mut self, work: Work) {
        if self.lines.len() == 1 {
            self.behind(work);
        }
    }

    /// Whether the line that was let go is over with nothing to say that it went well, so
    /// that nothing waiting is to be sent.
    pub(crate) fn stalled(&self, idle: bool) -> bool {
        idle && !self.lines.is_empty() && self.out.as_ref().is_some_and(|out| !out.went_well())
    }

    /// What the line that was let go came to, as far as anything was said of it: which work
    /// ended, and how.
    pub(crate) fn came_to(&self) -> Option<(Work, Ending)> {
        let out = self.out.as_ref()?;
        let (ending, work) = out.ending.unwrap_or((Ending::Unsaid, out.work));
        Some((work, ending))
    }

    /// Whether lines wait and nothing has been said of how the one ahead of them ended.
    pub(crate) fn unsaid(&self) -> bool {
        !self.lines.is_empty() && self.out.as_ref().is_some_and(|out| out.ending.is_none())
    }

    /// The command that was let go sends a turn, which is what the rest now wait on.
    pub(crate) fn sends_a_turn(&mut self) {
        if let Some(out) = &mut self.out
            && out.work == Work::Command
        {
            out.work = Work::Turn;
            out.ending = out.ending.filter(|(ending, _)| ending.holds());
        }
    }

    /// Say how `work` ended. Answers the commands that will now not be sent: behind a
    /// command that exited with a failure only words still go.
    #[must_use]
    pub(crate) fn ended(&mut self, work: Work, ending: Ending) -> Vec<String> {
        let Some(out) = &mut self.out else {
            return Vec::new();
        };
        // Only the line's own work can say it went well. Anything that did not holds.
        let own = out.work == work;
        if !own && !ending.holds() {
            return Vec::new();
        }
        if out
            .ending
            .is_none_or(|(worst, _)| ending > worst || (own && ending == worst))
        {
            out.ending = Some((ending, work));
        }
        if ending != Ending::Exited {
            return Vec::new();
        }
        let (commands, words): (VecDeque<Line>, VecDeque<Line>) = std::mem::take(&mut self.lines)
            .into_iter()
            .partition(Line::is_command);
        self.lines = words;
        commands.into_iter().map(|line| line.draft.text).collect()
    }

    /// What each line says, as the person typed it.
    pub(crate) fn texts(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().map(|line| line.draft.text.as_str())
    }

    /// Take everything that waits, in the order it was typed.
    pub(crate) fn drain(&mut self) -> impl Iterator<Item = Line> {
        self.out = None;
        self.lines.drain(..)
    }

    /// Take back everything that waits, behind `failed` when a line did not go.
    ///
    /// The field is read by its first character, so lines put in it together would all be
    /// what the first one is: the words after a `!` line would be run by the shell. One
    /// line with nothing to put it with goes back as it was typed. Otherwise only words
    /// go to the field, and each command to the history, to be recalled by itself.
    pub(crate) fn take_back(&mut self, failed: Option<Line>, field_is_empty: bool) -> Back {
        let lines: Vec<Line> = failed.into_iter().chain(self.drain()).collect();
        let whole = field_is_empty && lines.len() == 1;
        let (commands, words): (Vec<Line>, Vec<Line>) = lines
            .into_iter()
            .partition(|line| !whole && line.is_command());
        Back {
            lines: words.len(),
            field: words.into_iter().map(|line| line.draft).reduce(Draft::then),
            history: commands.into_iter().map(|line| line.draft.text).collect(),
        }
    }
}

#[cfg(test)]
mod tests;
