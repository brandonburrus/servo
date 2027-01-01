//! Keeping a quick command on screen long enough to see it.
//!
//! In the condensed transcript a command folds into the summary over it as soon as the next
//! step begins, so one that takes a tenth of a second flashes by. The step on screen stays for
//! [`HOLD`], and what comes after it waits that long to be drawn. Then the newest step is shown,
//! and the ones between are only counted. Nothing else waits: a reply, a question or a failure
//! ends the hold.

use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::TranscriptVerbosity;

use crate::app::{App, Block, BlocksRef, group_start_at, groupable};

/// How long a step stays at least.
const HOLD: Duration = Duration::from_millis(900);

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Steps {
    /// The step on screen, and since when.
    shown: Option<(usize, Instant)>,
    /// Where the blocks end that are drawn, while later ones wait.
    until: Option<usize>,
}

impl Steps {
    /// Move on at `now`, where `steps` are the numbers of those of the running stretch of
    /// work, and `end` is where the transcript ends.
    fn paces(&mut self, steps: Option<(usize, usize)>, end: usize, now: Instant) {
        let Some((first, newest)) = steps else {
            *self = Self::default();
            return;
        };
        let stays = self.shown.filter(|&(at, since)| {
            (first..=newest).contains(&at) && (at == newest || now.duration_since(since) < HOLD)
        });
        let (at, since) = *self.shown.insert(stays.unwrap_or((newest, now)));
        self.until = (at + 1 < end && now.duration_since(since) < HOLD).then_some(at + 1);
    }
}

impl App {
    /// Move on to the next step once the one on screen was there long enough. Says whether
    /// that changes what is drawn.
    pub(crate) fn paces(&mut self) -> bool {
        let before = self.steps.until;
        let steps = self.quick_steps();
        let end = self.blocks.end();
        self.steps.paces(steps, end, Instant::now());
        let after = self.steps.until;
        if before == after {
            return false;
        }
        let from = before.into_iter().chain(after).min().unwrap_or(end);
        let blocks = self.blocks.all();
        let start = match blocks.number_before(from) {
            Some(before) => group_start_at(blocks, self.transcript, before),
            None => from,
        };
        self.mark(start);
        true
    }

    /// The first and the newest command of the work that goes on at the end of the
    /// transcript, when they take turns on screen.
    fn quick_steps(&self) -> Option<(usize, usize)> {
        let holds = self.look.motion
            && self.transcript == TranscriptVerbosity::Condensed
            && self.status.busy()
            && self.follow
            && !self.asks();
        let last = self.blocks.all().last_number().filter(|_| holds)?;
        if !self.blocks.get(last).is_some_and(groupable) {
            return None;
        }
        let from = group_start_at(self.blocks.all(), self.transcript, last).max(self.turn_start);
        let is_step = |at: &usize| matches!(self.blocks.get(*at), Some(Block::Tool(_)));
        let first = (from..=last).find(is_step)?;
        let newest = (from..=last).rev().find(is_step)?;
        Some((first, newest))
    }

    /// The blocks to draw, which leave out what waits behind a step.
    pub(crate) fn blocks_shown(&self) -> BlocksRef<'_> {
        let blocks = self.blocks.all();
        match self.steps.until {
            Some(until) if self.follow => blocks.until(until),
            _ => blocks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_stays_and_the_ones_that_pass_behind_it_are_skipped() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut steps = Steps::default();
        let mut until = |shown, end, ms| {
            steps.paces(shown, end, at(ms));
            steps.until
        };
        assert_eq!(until(Some((5, 5)), 6, 0), None, "nothing waits");
        assert_eq!(until(Some((5, 6)), 7, 100), Some(6));
        assert_eq!(until(Some((5, 8)), 9, 800), Some(6));
        assert_eq!(until(Some((5, 8)), 9, 900), None, "the newest one is next");
        assert_eq!(
            until(Some((5, 8)), 10, 1_000),
            Some(9),
            "a thought waits too"
        );
        assert_eq!(until(Some((5, 8)), 10, 1_800), None);
        assert_eq!(until(None, 11, 1_810), None);
    }
}
