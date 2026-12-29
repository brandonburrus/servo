//! Which agent goes on with the next round.

use crate::file::Kind;
use crate::plan::in_turn;

use super::{Progress, Run, Work};

impl Run {
    /// The step of an earlier round whose agent does `work` as well. `None` when it gets a new
    /// one: in the first round, after a retry or a redo, and when that step gave no results.
    pub(crate) fn goes_on_from(&self, work: usize) -> Option<usize> {
        if !matches!(self.step(work).kind, Kind::Agent { keep: true, .. }) {
            return None;
        }
        let heading = self.record.stages[self.record.works[work].stage].step;
        let mut round = work;
        loop {
            let Work { stage, lane, .. } = self.record.works[round];
            let tries = &self.record.stages[stage].lanes[lane].tries;
            if in_turn(self.step(round)) {
                let rounds = tries.iter().find(|rounds| rounds.contains(&round))?;
                let mut before = rounds.iter().rev().skip_while(|it| **it != round).skip(1);
                let last = before.find_map(|round| self.within(*round, heading))?;
                let is_done = self.record.works[last].state == Progress::Finished;
                return is_done.then_some(last);
            }
            if tries.len() > 1 {
                return None;
            }
            round = self.record.stages[stage].inside?;
        }
    }

    /// The last time that the step `heading` ran as part of `work`.
    fn within(&self, work: usize, heading: usize) -> Option<usize> {
        let at = &self.record.works[work];
        if self.record.stages[at.stage].step == heading {
            return Some(work);
        }
        at.stages.iter().find_map(|stage| {
            let lanes = self.record.stages[*stage].lanes.iter();
            let mut last = lanes.filter_map(|lane| lane.tries.iter().flatten().next_back());
            last.find_map(|work| self.within(*work, heading))
        })
    }
}
