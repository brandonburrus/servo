//! What the terminal says while the machine of its session cannot be reached.

use std::time::{Duration, Instant};

/// How long the first try waits, and the most that any does. Each waits twice as long as the
/// one before.
const FIRST: Duration = Duration::from_secs(1);
const MOST: Duration = Duration::from_secs(30);

/// What happens next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// It is tried again then.
    At(Instant),
    /// It is tried right now.
    Trying,
    /// Nothing, until the person has answered what `ssh` asks.
    Asks,
}

/// A connection that was lost, and is being made again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CutOff {
    machine: String,
    next: Next,
    wait: Duration,
}

impl CutOff {
    pub(crate) fn new(machine: String, now: Instant) -> Self {
        Self {
            machine,
            next: Next::At(now + FIRST),
            wait: FIRST,
        }
    }

    /// Whether to try now, which begins it.
    pub(crate) fn begins(&mut self, now: Instant) -> bool {
        let due = matches!(self.next, Next::At(at) if at <= now);
        if due {
            self.next = Next::Trying;
        }
        due
    }

    /// The person will not wait. Says whether `ssh` has to ask them something for it.
    pub(crate) fn hurries(&mut self, now: Instant) -> bool {
        match self.next {
            Next::Asks => return true,
            Next::At(_) => self.next = Next::At(now),
            Next::Trying => {}
        }
        false
    }

    /// The machine did not answer.
    pub(crate) fn waits(&mut self, now: Instant) {
        self.wait = (self.wait * 2).min(MOST);
        self.next = Next::At(now + self.wait);
    }

    /// `ssh` would have gone on by asking.
    pub(crate) fn asks(&mut self) {
        self.next = Next::Asks;
    }

    /// What was lost, and what happens next.
    pub(crate) fn says(&self, now: Instant) -> [String; 2] {
        let next = match self.next {
            Next::At(at) => {
                // Rounded up, so that it ends at 1 and not at 0.
                let left = at.saturating_duration_since(now).as_millis();
                let left = left.div_ceil(1_000).max(1);
                format!("Trying again in {left}s. Enter to try now, or /detach to leave")
            }
            Next::Trying => "Trying again now. /detach to leave".to_owned(),
            Next::Asks => {
                "SSH needs your passphrase. Enter to give it, or /detach to leave".to_owned()
            }
        };
        let machine = &self.machine;
        [
            format!("Lost the connection to {machine}. The session goes on there."),
            next,
        ]
    }
}

#[cfg(test)]
mod tests;
