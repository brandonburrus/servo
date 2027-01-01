//! Lines sent before there was anything to send them to.
//!
//! `Enter` is not refused while the surface is still getting ready: the line waits here
//! and goes in its turn. It is kept as it was typed and not as what it comes to, because
//! only an open session says that: whether a word is a skill is up to its commands. The
//! app reads the line when it goes.
//!
//! One that has gone holds the rest until its work is said to have done well. Anything
//! else sends none of them, saying nothing included, so a way for work to end that nobody
//! thought of is one that holds them back.
//!
//! The first line waits for work too when it was not one of these that started it: whatever
//! holds lines back says what is [`Ahead`] of them, and it is kept as the line is.

use std::collections::VecDeque;

use servo_agent_plugin_sdk::TurnReason;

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

/// What a line that is sent now has to wait for. Nothing holds lines back without saying it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ahead {
    /// Work that has to be said to have gone well.
    Work(Work),
    /// An answer: whether there is a session, a mode, somebody who stays. Whoever asked
    /// takes back what was sent since when it is a refusal ([`Held::position`]).
    ///
    /// With it is the work that goes on meanwhile, which has to go well too. Only words that
    /// were sent while a turn runs do not wait for its end: they join it.
    Answer(Option<Work>),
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
    /// `text`, as if it had been typed.
    pub(crate) fn plain(text: String) -> Self {
        Self {
            draft: Draft {
                text,
                ..Draft::default()
            },
            alternate: false,
        }
    }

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

impl Back {
    /// The field is read by its first character, so lines put in it together would all be
    /// what the first one is: the words after a `!` line would be run by the shell. One
    /// line with nothing to put it with goes back as it was typed. Otherwise only words
    /// go to the field, and each command to the history, to be recalled by itself.
    fn of(lines: Vec<Line>, field_is_empty: bool) -> Self {
        let whole = field_is_empty && lines.len() == 1;
        let (commands, words): (Vec<Line>, Vec<Line>) = lines
            .into_iter()
            .partition(|line| !whole && line.is_command());
        Self {
            lines: words.len(),
            field: words.into_iter().map(|line| line.draft).reduce(Draft::then),
            history: commands.into_iter().map(|line| line.draft.text).collect(),
        }
    }
}

/// How many lines had been held when something happened, which tells the ones sent since
/// from the ones that waited already.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Position(u64);

#[derive(Debug)]
struct Waiting {
    position: Position,
    line: Line,
}

/// The work that the first line waits on, and the rest behind it.
#[derive(Debug)]
struct Out {
    work: Work,
    /// The worst that has been said of how it ended and which work said it, or nothing yet.
    ending: Option<(Ending, Work)>,
    /// Whether it is a turn that words join while it goes on.
    joined: bool,
}

impl Out {
    fn of(ahead: Ahead) -> Option<Self> {
        let work = match ahead {
            Ahead::Work(work) => work,
            Ahead::Answer(beside) => beside?,
        };
        Some(Self {
            work,
            ending: None,
            joined: ahead == Ahead::Answer(Some(Work::Turn)),
        })
    }

    fn went_well(&self) -> bool {
        self.ending.is_some_and(|(ending, _)| !ending.holds())
    }

    fn went_wrong(&self) -> bool {
        self.ending.is_some_and(|(ending, _)| ending.holds())
    }
}

/// The lines that are waiting, oldest first.
#[derive(Debug, Default)]
pub(crate) struct Held {
    lines: VecDeque<Waiting>,
    /// What nothing may go before.
    bar: Option<Ahead>,
    /// What the first line waits on, while there is one.
    out: Option<Out>,
    /// Where the next line goes.
    next: Position,
}

impl Held {
    /// Let nothing go until [`Held::unbar`], and have a line that is sent meanwhile wait for
    /// `ahead` from then on.
    pub(crate) fn bar(&mut self, ahead: Ahead) {
        self.bar = Some(ahead);
    }

    /// Bar it while something is `ahead`.
    pub(crate) fn bar_with(&mut self, ahead: Option<Ahead>) {
        self.bar = ahead;
    }

    pub(crate) fn unbar(&mut self) {
        self.bar = None;
    }

    /// Where a line sent now would go, to take back what is sent from now on
    /// ([`Held::take_back_since`]).
    pub(crate) fn position(&self) -> Position {
        self.next
    }

    /// Whether a line sent now has to wait: nothing may go, or one is waiting ahead of it.
    pub(crate) fn takes(&self) -> bool {
        self.bar.is_some() || !self.lines.is_empty()
    }

    /// Have `line` wait, behind the line ahead of it or else behind what nothing may go
    /// before. That is written down now: once the bar is lifted nobody knows it any more.
    pub(crate) fn push(&mut self, line: Line) {
        if self.lines.is_empty() {
            self.out = self.bar.and_then(Out::of);
        }
        let position = self.next;
        self.next = Position(position.0 + 1);
        self.lines.push_back(Waiting { position, line });
    }

    /// Put `line` ahead of every other, to be drained with them.
    pub(crate) fn push_first(&mut self, line: Line) {
        let position = self.lines.front().map_or(self.next, |first| first.position);
        self.lines.push_front(Waiting { position, line });
    }

    /// The line whose turn it is, if it can go. `idle` is whether the session is at rest,
    /// which a command for the shell has to wait for, and everything behind it with it.
    /// Behind work, the first line waits for that to have gone well too.
    pub(crate) fn next(&mut self, idle: bool) -> Option<Line> {
        let first = &self.lines.front()?.line;
        let may = match &self.out {
            None => idle || !first.runs_a_command(),
            Some(out) if idle => out.went_well(),
            Some(out) => out.joined && !first.is_command() && !out.went_wrong(),
        };
        if self.bar.is_some() || !may {
            return None;
        }
        let line = self.lines.pop_front()?.line;
        self.out = match self.lines.is_empty() {
            true => None,
            false => Out::of(Ahead::Work(line.work())),
        };
        Some(line)
    }

    /// Whether the work ahead is over with nothing to say that it went well, so that nothing
    /// waiting is to be sent.
    pub(crate) fn stalled(&self, idle: bool) -> bool {
        idle && !self.lines.is_empty() && self.out.as_ref().is_some_and(|out| !out.went_well())
    }

    /// What the work ahead came to, as far as anything was said of it: which work ended, and
    /// how.
    pub(crate) fn came_to(&self) -> Option<(Work, Ending)> {
        let out = self.out.as_ref()?;
        let (ending, work) = out.ending.unwrap_or((Ending::Unsaid, out.work));
        Some((work, ending))
    }

    /// Whether lines wait and nothing has been said of how the work ahead of them ended.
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
        // Only the work itself can say it went well. Anything that did not holds.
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
        let lines = std::mem::take(&mut self.lines).into_iter();
        let (commands, words): (VecDeque<Waiting>, VecDeque<Waiting>) =
            lines.partition(|waiting| waiting.line.is_command());
        self.lines = words;
        let commands = commands.into_iter();
        commands.map(|waiting| waiting.line.draft.text).collect()
    }

    /// Each line, as the person typed it.
    pub(crate) fn drafts(&self) -> impl Iterator<Item = &Draft> {
        self.lines.iter().map(|waiting| &waiting.line.draft)
    }

    /// What each line says, as the person typed it.
    #[cfg(test)]
    pub(crate) fn texts(&self) -> impl Iterator<Item = &str> {
        self.lines
            .iter()
            .map(|waiting| waiting.line.draft.text.as_str())
    }

    /// Take everything that waits, in the order it was typed.
    pub(crate) fn drain(&mut self) -> impl Iterator<Item = Line> {
        self.out = None;
        self.lines.drain(..).map(|waiting| waiting.line)
    }

    /// Take back everything that waits, behind what `failed` to go.
    pub(crate) fn take_back(
        &mut self,
        failed: impl IntoIterator<Item = Line>,
        field_is_empty: bool,
    ) -> Back {
        let lines = failed.into_iter().chain(self.drain()).collect();
        Back::of(lines, field_is_empty)
    }

    /// Take back what was sent since `position` was read, and leave what waited then.
    pub(crate) fn take_back_since(&mut self, position: Position, field_is_empty: bool) -> Back {
        let kept = self
            .lines
            .partition_point(|waiting| waiting.position < position);
        let taken = self.lines.split_off(kept).into_iter();
        Back::of(taken.map(|waiting| waiting.line).collect(), field_is_empty)
    }
}

#[cfg(test)]
mod tests;
