//! The question asked before leaving a session that still has something going.
//!
//! Leaving ends the turn, the agents, and the jobs of a session that runs in this
//! process, so a person who asks to leave is told what that is and says so. One that has a
//! process of its own can go on, and is offered to, and goes on without a question when
//! another session takes its place. What is going is counted again on every
//! tick while the question stands: work that ends by itself leaves nothing to ask about.

use std::cell::Cell;
use std::time::Instant;

use crossterm::event::{KeyEvent, KeyEventKind};
use servo_agent_plugin_sdk::{Machine, SessionHandle, StartupQuestion};

use crate::app::{SETTLE, Standing};
use crate::keymap::{KeyAction, Keymap};

/// Whether `session`, which was opened and never shown, goes on when the person quits. It does
/// where another surface shows it or something is going in it: nobody was told of that, or
/// asked. One at rest ends, as it would have on screen, and does not wait for somebody to
/// come back to it.
pub(crate) fn goes_on_unseen(session: &dyn SessionHandle) -> bool {
    let activity = session.activity();
    activity
        .surfaces
        .is_some_and(|all| all > 1 || activity.ended || !session.standing().empty)
}

/// What leaving would end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Going {
    /// The turn that is running, which is one at most.
    pub(crate) turns: usize,
    /// A command the person ran with `!`.
    pub(crate) commands: usize,
    /// Agents queued or working, the ones agents started included.
    pub(crate) agents: usize,
    pub(crate) jobs: usize,
    /// The run of a workflow, which is one at most.
    pub(crate) workflows: usize,
}

impl Going {
    pub(crate) fn any(self) -> bool {
        self != Self::default()
    }

    fn said(self) -> String {
        match self.counted() {
            // Such as an answer of an agent that the model has not read yet.
            None => "This session is not done yet".to_owned(),
            Some(counted) => format!("Still running: {counted}"),
        }
    }

    /// What is said of a session in the one that took its place, when it goes on. `resting` is
    /// one that has nothing left to do, of which nothing is said, and `named` one that the
    /// command which opened the other has said already how to come back to.
    pub(crate) fn left(self, title: Option<&str>, resting: bool, named: bool) -> Option<String> {
        let name = title.unwrap_or("The previous session");
        let what = match self.counted() {
            Some(counted) => format!("{name} goes on: {counted}."),
            None if !resting => format!("{name} is not done yet."),
            None => return None,
        };
        Some(match named {
            true => what,
            false => format!("{what} /sessions shows it."),
        })
    }

    /// What is said of a session that hands its work to another, which can't see what it still
    /// has going.
    pub(crate) fn stays(self) -> Option<String> {
        let counted = self.counted()?;
        let all = self.turns + self.commands + self.agents + self.jobs + self.workflows;
        let run = if all == 1 { "runs" } else { "run" };
        let counted = match counted.rsplit_once(", ") {
            Some((rest, last)) => format!("{rest} and {last}"),
            None => counted,
        };
        Some(format!("{counted} still {run} in that session."))
    }

    /// Each kind of work and how much there is of it, or none when there is nothing.
    fn counted(self) -> Option<String> {
        let counted: Vec<String> = [
            (self.turns, "turn"),
            (self.commands, "command"),
            (self.workflows, "workflow"),
            (self.agents, "agent"),
            (self.jobs, "job"),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{count} {what}{}", if count == 1 { "" } else { "s" }))
        .collect();
        (!counted.is_empty()).then(|| counted.join(", "))
    }
}

/// What becomes of the session a person leaves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Parting {
    /// It ends, as one that runs in this process always does.
    #[default]
    Ends,
    /// It goes on, as they asked.
    Detached,
    /// It goes on, because another surface shows it.
    ShownElsewhere,
}

/// What a keypress answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// Nothing yet.
    Stay,
    /// Leave, and let everything go on.
    Detach,
    /// End everything and leave.
    Stop,
    /// Leave nothing and end nothing.
    Cancel,
}

/// The open question.
#[derive(Debug)]
pub(crate) struct Leaving {
    /// The words and choices, drawn as the startup question is.
    pub(crate) question: StartupQuestion,
    /// What each choice answers.
    answers: Vec<Answer>,
    pub(crate) pick: usize,
    /// How many choices the last draw showed: one nobody could read is not one to
    /// take, and before the first draw that is all of them.
    pub(crate) shown: Cell<usize>,
    /// Since when a key can mark or take one.
    pub(crate) standing: Standing,
    /// When `Enter` was last pressed: at first, the one that sent `/quit`. Coming out
    /// from behind another box counts as one, since it may have closed that box.
    entered: Instant,
}

impl Leaving {
    pub(crate) fn new(going: Going) -> Self {
        Self {
            question: StartupQuestion::new(
                "",
                going.said(),
                vec![
                    "Stop     end everything and quit".to_owned(),
                    "Cancel".to_owned(),
                ],
            ),
            answers: vec![Answer::Stop, Answer::Cancel],
            pick: 0,
            shown: Cell::new(0),
            standing: Standing::default(),
            entered: Instant::now(),
        }
    }

    /// Offer to let the session go on, before anything else.
    pub(crate) fn or_detach(mut self, machine: Option<&Machine>) -> Self {
        let back = match machine {
            Some(machine) => format!("servo --on {} -r", machine.name),
            None => "servo session resume".to_owned(),
        };
        let row = format!("Detach   keep working, come back with {back}");
        self.question.choices.insert(0, row);
        self.answers.insert(0, Answer::Detach);
        self
    }

    /// Say what is going now, and whether that is different from what was said.
    pub(crate) fn recount(&mut self, going: Going) -> bool {
        let said = going.said();
        let changed = self.question.question != said;
        self.question.question = said;
        changed
    }

    /// The box that covered this one is gone.
    pub(crate) fn uncovered(&mut self) {
        self.entered = Instant::now();
    }

    /// Move to the choice below, or the one above, and say whether that moved.
    pub(crate) fn wheel(&mut self, down: bool) -> bool {
        if !self.standing.seen() {
            return false;
        }
        let pick = match down {
            true => (self.pick + 1).min(self.answers.len() - 1),
            false => self.pick.saturating_sub(1),
        };
        std::mem::replace(&mut self.pick, pick) != pick
    }

    /// Mark the choice that was clicked. It answers nothing.
    pub(crate) fn marks(&mut self, choice: usize) {
        if self.standing.seen() {
            self.pick = choice.min(self.answers.len() - 1);
        }
    }

    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Answer {
        match keymap.picker(key) {
            Some(KeyAction::PickerNext) if self.standing.seen() => {
                self.pick = (self.pick + 1) % self.answers.len();
            }
            Some(KeyAction::PickerPrevious) if self.standing.seen() => {
                self.pick = (self.pick + self.answers.len() - 1) % self.answers.len();
            }
            Some(KeyAction::PickerCancel) => return Answer::Cancel,
            // The Enter that sent `/quit` repeats while it is held, and a repeat must
            // not be what ends the work or leaves. Many terminals report one as a fresh
            // press, so only its pace tells it from an answer: leaving takes an Enter with
            // none in the moment before it. A keyboard set to repeat only after longer than
            // that is not caught. Cancelling changes nothing and needs no such care.
            Some(KeyAction::PickerChoose) => {
                let settled = self.standing.settled() && self.entered.elapsed() >= SETTLE;
                self.entered = Instant::now();
                if key.kind == KeyEventKind::Press && self.pick < self.shown.get() {
                    match self.answers[self.pick] {
                        Answer::Cancel => return Answer::Cancel,
                        answer if settled => return answer,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        Answer::Stay
    }

    /// Let the question stand long enough that `Enter` answers it.
    #[cfg(test)]
    pub(crate) fn stand(&mut self) {
        self.standing.stand();
        self.entered -= SETTLE;
    }
}

#[cfg(test)]
mod tests;
