//! The items of the transcript that the cursor stands on, and which of them are open.

use std::collections::BTreeSet;

use super::*;

/// What the transcript cursor stands on: a block, or the line that a stretch of work is
/// folded into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    Block(usize),
    Group(usize),
}

impl Spot {
    /// The block it is, or the first one that it folds.
    pub(crate) fn block(self) -> usize {
        match self {
            Self::Block(at) | Self::Group(at) => at,
        }
    }
}

/// The thoughts and the folded stretches of work that the person opened. A command and an
/// agent's answer keep that themselves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Opened {
    replies: BTreeSet<usize>,
    groups: BTreeSet<usize>,
}

impl Opened {
    pub(crate) fn has(&self, item: Spot) -> bool {
        match item {
            Spot::Block(at) => self.replies.contains(&at),
            Spot::Group(at) => self.groups.contains(&at),
        }
    }

    pub(crate) fn set(&mut self, item: Spot, open: bool) {
        let (all, at) = match item {
            Spot::Block(at) => (&mut self.replies, at),
            Spot::Group(at) => (&mut self.groups, at),
        };
        match open {
            true => all.insert(at),
            false => all.remove(&at),
        };
    }

    /// How many thoughts of `blocks` are open.
    pub(crate) fn replies_in(&self, blocks: Range<usize>) -> usize {
        self.replies.range(blocks).count()
    }

    /// Close everything, and say which blocks that changes.
    pub(super) fn clear(&mut self) -> Vec<usize> {
        let Self { replies, groups } = std::mem::take(self);
        replies.into_iter().chain(groups).collect()
    }

    /// The group that began at `seam` begins at `start` now.
    pub(crate) fn joined(&mut self, seam: usize, start: usize) {
        if self.groups.remove(&seam) {
            self.groups.insert(start);
        }
    }
}
