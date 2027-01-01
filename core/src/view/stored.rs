//! The conversation of a session that is only read from its log.

use std::path::PathBuf;
use std::sync::Arc;

use futures::StreamExt as _;
use futures::stream;
use servo_agent_plugin_sdk::view::{BlockPage, BlocksFrom, ViewMoment, ViewQueue};
use servo_agent_plugin_sdk::{Event, ViewPages, Viewed};

use super::{Fold, stretches};
use crate::events::LogSpan;

/// The blocks of a log as it was when it was gone through, from
/// [`SessionStore::conversation`](crate::SessionStore::conversation).
#[derive(Debug)]
pub struct StoredConversation {
    log: PathBuf,
    /// Where the line of each event ends.
    ends: Vec<u64>,
    fold: Fold,
}

impl StoredConversation {
    pub(crate) fn new(log: PathBuf) -> Self {
        Self {
            log,
            ends: Vec::new(),
            fold: Fold::default(),
        }
    }

    /// Go through the next event, whose line has this many bytes, its end included.
    pub(crate) fn apply(&mut self, event: &Event, bytes: usize) {
        let before = self.ends.last().copied().unwrap_or(0);
        self.ends.push(before + bytes as u64);
        self.fold.apply(event);
    }

    /// Nobody has the session open, so what is unfinished stays like that.
    pub(crate) fn over(&mut self) {
        self.fold.over();
    }

    /// It as whoever watches a session has it, about `limit` of the newest blocks first.
    /// Nothing changes any more.
    pub(crate) fn viewed(self, limit: usize) -> Viewed {
        let page = self.page(BlocksFrom::Newest, limit);
        let moment = ViewMoment::new(page, ViewQueue::default(), self.fold.position());
        Viewed::new(moment, stream::empty().boxed(), Arc::new(self))
    }

    /// How much of the log was gone through, in bytes.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.ends.last().copied().unwrap_or(0)
    }

    /// About `limit` of the blocks that `from` names, whose events are read from the log. A
    /// block is left out if that cannot be done.
    #[must_use]
    pub fn page(&self, from: BlocksFrom, limit: usize) -> BlockPage {
        let wanted = self.fold.page(from, limit);
        let mut events = Vec::new();
        for seqs in stretches(&wanted.events()) {
            let range = seqs.start as usize - 1..self.ends.len().min(seqs.end as usize - 1);
            if !range.is_empty() {
                let span = LogSpan::of(&self.log, &self.ends, range);
                events.extend(span.read().unwrap_or_default());
            }
        }
        wanted.made(events.iter().map(|event| &**event))
    }
}

impl ViewPages for StoredConversation {
    fn page(&self, from: BlocksFrom, limit: usize) -> BlockPage {
        self.page(from, limit)
    }
}
