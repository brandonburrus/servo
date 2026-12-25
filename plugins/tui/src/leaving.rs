//! The question asked before leaving a session that still has something going.
//!
//! Leaving ends the turn, the agents, and the jobs of the session on screen, so a
//! person who asks to leave is told what that is and says so. What is going is
//! counted again on every tick while the question stands: work that ends by itself
//! leaves nothing to ask about.

use std::cell::Cell;
use std::time::Instant;

use crossterm::event::{KeyEvent, KeyEventKind};
use servo_agent_sdk::StartupQuestion;

use crate::app::{SETTLE, Standing};
use crate::keymap::{KeyAction, Keymap};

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
}

impl Going {
    pub(crate) fn any(self) -> bool {
        self != Self::default()
    }

    fn said(self) -> String {
        let counted: Vec<String> = [
            (self.turns, "turn"),
            (self.commands, "command"),
            (self.agents, "agent"),
            (self.jobs, "job"),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{count} {what}{}", if count == 1 { "" } else { "s" }))
        .collect();
        format!("Still running: {}", counted.join(", "))
    }
}

/// What a keypress answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// Nothing yet.
    Stay,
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
            pick: 0,
            shown: Cell::new(0),
            standing: Standing::default(),
            entered: Instant::now(),
        }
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
        let pick = usize::from(down);
        std::mem::replace(&mut self.pick, pick) != pick
    }

    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Answer {
        match keymap.picker(key) {
            Some(KeyAction::PickerNext | KeyAction::PickerPrevious) if self.standing.seen() => {
                self.pick = 1 - self.pick;
            }
            Some(KeyAction::PickerCancel) => return Answer::Cancel,
            // The Enter that sent `/quit` repeats while it is held, and a repeat must
            // not be what ends the work. Many terminals report one as a fresh press, so
            // only its pace tells it from an answer: stopping takes an Enter with none
            // in the moment before it. A keyboard set to repeat only after longer than
            // that is not caught. Cancelling ends nothing and needs no such care.
            Some(KeyAction::PickerChoose) => {
                let settled = self.standing.settled() && self.entered.elapsed() >= SETTLE;
                self.entered = Instant::now();
                if key.kind == KeyEventKind::Press && self.pick < self.shown.get() {
                    match self.pick {
                        0 if settled => return Answer::Stop,
                        0 => {}
                        _ => return Answer::Cancel,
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
