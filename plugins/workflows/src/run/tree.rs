//! The worktrees of a run: which step works in which, and when each is over.
//!
//! A worktree belongs to one try of a lane, and is known by the [`Work`] that the try began
//! with. Unlike the places of stages, that number stays the same after a change.

use super::{Action, Lane, Progress, Run, Tree, Work};

impl Run {
    /// The worktree that `work` is done in.
    pub(crate) fn tree_of(&self, work: usize) -> Option<usize> {
        let mut at = Some(work);
        while let Some(round) = at {
            let Work { stage, lane, .. } = self.record.works[round];
            let stage = &self.record.stages[stage];
            if self.heading(stage.step).worktree {
                let mut tries = stage.lanes[lane].tries.iter();
                return tries
                    .find(|rounds| rounds.contains(&round))?
                    .first()
                    .copied();
            }
            at = stage.inside;
        }
        None
    }

    /// Whether a step can still work in the worktree `tree`.
    pub(crate) fn needs_tree(&self, tree: usize) -> bool {
        if !self.record.state.goes_on() && !self.record.state.is_paused() {
            return false;
        }
        let Work { stage, lane, .. } = self.record.works[tree];
        let lane = &self.record.stages[stage].lanes[lane];
        let is_open = match lane.state {
            Progress::Waiting | Progress::Running | Progress::Interrupted => true,
            Progress::Failed => !lane.passed_over,
            _ => false,
        };
        let is_last = lane.tries.last().and_then(|rounds| rounds.first()) == Some(&tree);
        let mut groups = self.record.groups(stage);
        is_open && is_last && groups.all(|it| self.record.works[it].state == Progress::Running)
    }

    /// Say that the worktree `tree` is over, with the branch that has its commits, and get
    /// what follows. Nothing does for one that nobody waits for.
    pub(crate) fn closed(&mut self, tree: usize, branch: Option<String>) -> Vec<Action> {
        let Work { stage, lane, .. } = self.record.works[tree];
        let lane = &mut self.record.stages[stage].lanes[lane];
        if lane.tree != Tree::Closing {
            return Vec::new();
        }
        lane.tree = Tree::Closed(branch);
        self.advance()
    }

    /// The branch of the lane of `work`, once its worktree is over.
    pub(crate) fn branch(&self, work: usize) -> Option<&str> {
        let Work { stage, lane, .. } = self.record.works[work];
        self.record.stages[stage].lanes[lane].branch()
    }
}

impl Lane {
    pub(super) fn branch(&self) -> Option<&str> {
        match &self.tree {
            Tree::Closed(branch) => branch.as_deref(),
            _ => None,
        }
    }

    /// Have its worktree looked at, now that its work has ended.
    pub(super) fn close(&mut self) -> Option<Action> {
        self.state = Progress::Running;
        self.tree = Tree::Closing;
        Some(Action::Close(*self.tries.last()?.first()?))
    }
}
