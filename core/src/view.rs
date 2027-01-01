//! The conversation of a session as blocks, made from its events.
//!
//! What each event means for a person is in [`fold`]. One [`Fold`] goes through the whole log
//! and keeps, for each block, only which events it was made from. Finished blocks are made
//! again from those events when somebody reads them ([`Wanted`]), so a session of any length
//! takes little memory, and there is one set of rules for both.

mod fold;
mod output;
mod stored;

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use servo_agent_plugin_sdk::Event;
use servo_agent_plugin_sdk::protocol::PlanFacts;
use servo_agent_plugin_sdk::view::{Block, BlockId, BlockPage, BlocksFrom, Seqs};

use fold::Fact;
pub(crate) use fold::{Fold, Said};
pub use stored::StoredConversation;

/// The most blocks that one page has.
pub(crate) const PAGE_MOST: usize = 1_000;

/// How many events that nobody asked for are read rather than starting anew after them.
const READ_OVER: u64 = 16;

/// The stretches of the log that have to be read for the events `seqs`, which are in order.
pub(crate) fn stretches(seqs: &[u64]) -> Vec<Range<u64>> {
    let mut stretches: Vec<Range<u64>> = Vec::new();
    for seq in seqs {
        match stretches.last_mut() {
            Some(last) if *seq <= last.end + READ_OVER => last.end = seq + 1,
            _ => stretches.push(*seq..seq + 1),
        }
    }
    stretches
}

/// What is kept of a block.
#[derive(Clone, Debug)]
struct Entry {
    order: u64,
    /// The `seq` of the `turn.started` of its turn, or 0.
    turn: u32,
    /// The events it was made from, oldest first.
    links: Box<[u32]>,
}

/// Some blocks, of which those that are finished have to be made again from the log.
#[derive(Debug, Default)]
pub(crate) struct Wanted {
    blocks: Vec<One>,
    /// What waits for the owner before those.
    waiting: Vec<Block>,
    older: bool,
    newer: bool,
    plan: Option<Box<PlanFacts>>,
}

#[derive(Debug)]
enum One {
    /// It was still in memory.
    Made(Arc<Block>),
    Again(Box<(Entry, Option<Fact>)>),
}

impl Wanted {
    /// The events that have to be read, by `seq`, oldest first.
    pub(crate) fn events(&self) -> Vec<u64> {
        let mut seqs = BTreeSet::new();
        for one in &self.blocks {
            if let One::Again(again) = one {
                let (entry, _) = &**again;
                seqs.extend(entry.links.iter().map(|seq| u64::from(*seq)));
                seqs.extend((entry.turn > 0).then_some(u64::from(entry.turn)));
            }
        }
        seqs.into_iter().collect()
    }

    /// The blocks, given the [`events`](Self::events) they need. One whose events could not
    /// be read is left out.
    pub(crate) fn made<'a>(self, events: impl IntoIterator<Item = &'a Event>) -> BlockPage {
        let mut again = Fold::again();
        let seqs = self.events();
        for event in events {
            if (event.seq()).is_some_and(|seq| seqs.binary_search(&seq).is_ok()) {
                again.apply(event);
            }
        }
        let blocks = self.blocks.into_iter().filter_map(|one| match one {
            One::Made(block) => Some(Arc::unwrap_or_clone(block)),
            One::Again(one) => again.take(&one.0, one.1.as_ref()),
        });
        BlockPage::new(blocks.collect(), self.older, self.newer)
            .with_waiting(self.waiting)
            .with_plan(self.plan)
    }
}

impl Fold {
    /// The blocks that `from` names, at most `limit` of them.
    pub(crate) fn page(&self, from: BlocksFrom, limit: usize) -> Wanted {
        let limit = limit.clamp(1, PAGE_MOST);
        let len = self.entries().len();
        let before = |id: BlockId| self.entries().partition_point(|it| it.order < id.order());
        let (start, end) = match from {
            BlocksFrom::Before(id) => {
                let end = before(id);
                (end.saturating_sub(limit), end)
            }
            BlocksFrom::After(id) => {
                let after = |it: &Entry| it.order <= id.order();
                let start = self.entries().partition_point(after);
                (start, len.min(start + limit))
            }
            BlocksFrom::Around(id) => {
                // An event that starts no block is looked for between the blocks around it.
                let middle = before(id);
                let end = len.min(middle + limit.div_ceil(2));
                let start = end.saturating_sub(limit);
                (start, len.min(start + limit))
            }
            _ => (len.saturating_sub(limit), len),
        };
        let waiting = match from {
            BlocksFrom::Newest => self.waiting(start),
            _ => Vec::new(),
        };
        Wanted {
            blocks: (start..end).map(|at| self.want(at)).collect(),
            waiting,
            older: start > 0,
            newer: end < len,
            plan: matches!(from, BlocksFrom::Newest)
                .then(|| self.plan())
                .flatten(),
        }
    }

    /// The questions for the owner that are open among the first `end` blocks.
    fn waiting(&self, end: usize) -> Vec<Block> {
        let asked = |entry: &Entry| self.is_asked(entry.order);
        let entries = self.entries()[..end].iter().filter(|entry| asked(entry));
        entries
            .filter_map(|entry| self.in_memory(entry.order))
            .collect()
    }

    /// The block `id`, if there is one.
    pub(crate) fn one(&self, id: BlockId) -> Wanted {
        let at = self.at(id.order());
        Wanted {
            blocks: at.map(|at| self.want(at)).into_iter().collect(),
            ..Wanted::default()
        }
    }

    fn want(&self, at: usize) -> One {
        let entry = &self.entries()[at];
        match self.in_memory(entry.order) {
            Some(block) => One::Made(Arc::new(block)),
            None => One::Again(Box::new((entry.clone(), self.fact(entry.order).cloned()))),
        }
    }
}

impl Entry {
    fn seqs(&self) -> Option<Seqs> {
        let (first, last) = (self.links.first()?, self.links.last()?);
        Some(Seqs::new(u64::from(*first), u64::from(*last)))
    }
}

#[cfg(test)]
pub(crate) mod tests;
