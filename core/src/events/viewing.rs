//! The conversation of a session that runs, as blocks, for whoever watches it.
//!
//! Each reader has a [`Fold`] of its own, made when it opens the view: hardly ever is there
//! more than one, and a session that nobody views this way then pays nothing for it.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::StreamExt as _;
use futures::stream;
use servo_agent_plugin_sdk::view::{
    BlockPage, BlocksFrom, ViewChange, ViewMoment, ViewQueue, ViewRemoved, ViewText,
};
use servo_agent_plugin_sdk::{
    Event, EventPayload, QueueId, TransientPayload, ViewItem, ViewPages, Viewed, Withdrawal,
};
use tokio::sync::{broadcast, watch};

use super::{Fanout, Live, Record};
use crate::view::{Fold, Said, Wanted, stretches};

/// How many events are read at once to go through the whole log.
const READ_AT_ONCE: usize = 512;

/// The session as of one slot, and what comes after it.
struct Joined {
    live: broadcast::Receiver<Live>,
    slot: u64,
    /// How many events were committed by then.
    committed: usize,
    under_way: Vec<Event>,
    queue: ViewQueue,
}

/// The blocks as of the last change that the reader was given.
struct Pages {
    fanout: Arc<Fanout>,
    fold: Mutex<Fold>,
}

struct Viewing {
    pages: Arc<Pages>,
    live: broadcast::Receiver<Live>,
    ended: watch::Receiver<bool>,
    /// The last slot that was gone through.
    seen: u64,
    /// The messages that no turn will read, since the queue was told last.
    withdrawn: Vec<QueueId>,
    pending: VecDeque<ViewItem>,
}

impl Fanout {
    /// The conversation as blocks, about `limit` of the newest, and what changes after that.
    /// It goes through the whole log, so it is not for a thread that others wait for.
    pub(crate) fn view(self: &Arc<Self>, limit: usize) -> Viewed {
        let ended = self.ended.subscribe();
        let mut fold = Fold::default();
        // Most of the log first, so that little can happen between joining and the end of it.
        let through = self.record().committed.len();
        self.go_through(0..through, |event| fold.apply(event));
        let joined = self.join();
        self.go_through(through..joined.committed, |event| fold.apply(event));
        joined.under_way.iter().for_each(|event| fold.apply(event));
        let position = fold.position();
        let pages = Arc::new(Pages {
            fanout: Arc::clone(self),
            fold: Mutex::new(fold),
        });
        let page = pages.page(BlocksFrom::Newest, limit);
        let viewing = Viewing {
            pages: Arc::clone(&pages),
            live: joined.live,
            ended,
            seen: joined.slot,
            withdrawn: Vec::new(),
            pending: VecDeque::new(),
        };
        Viewed::new(
            ViewMoment::new(page, joined.queue, position),
            stream::unfold(viewing, next_change).fuse().boxed(),
            pages,
        )
    }

    fn record(&self) -> MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn join(&self) -> Joined {
        let record = self.record();
        let (queue, unsent) = record.live.queue();
        Joined {
            live: self.live.subscribe(),
            slot: record.sent,
            committed: record.committed.len(),
            under_way: record.live.events(),
            queue: ViewQueue::new(queue, unsent),
        }
    }

    /// Hand the committed events at the indices `range` to `take`, without holding all of them.
    fn go_through(&self, range: Range<usize>, mut take: impl FnMut(&Arc<Event>)) {
        for start in range.clone().step_by(READ_AT_ONCE) {
            let end = range.end.min(start + READ_AT_ONCE);
            let span = self.record().committed.span(start, end, self.log());
            span.read().0.iter().for_each(&mut take);
        }
    }

    /// Make the blocks that are `wanted`.
    fn made(&self, wanted: Wanted) -> BlockPage {
        let spans: Vec<_> = {
            let record = self.record();
            let committed = &record.committed;
            let spans = stretches(&wanted.events()).into_iter().map(|seqs| {
                let start = committed.up_to(seqs.start.saturating_sub(1));
                let end = committed.up_to(seqs.end.saturating_sub(1));
                committed.span(start, end, self.log())
            });
            spans.collect()
        };
        let events: Vec<_> = spans.into_iter().flat_map(|span| span.read().0).collect();
        wanted.made(events.iter().map(|event| &**event))
    }
}

impl Pages {
    fn fold(&self) -> MutexGuard<'_, Fold> {
        self.fold.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What `said` is to a reader. A block that is not in memory is made again.
    fn change(&self, said: Said) -> Option<ViewChange> {
        Some(match said {
            Said::Block(block) => ViewChange::Block(Box::new(Arc::unwrap_or_clone(block))),
            Said::Again(id) => {
                let wanted = self.fold().one(id);
                let block = self.fanout.made(wanted).blocks.pop()?;
                ViewChange::Block(Box::new(block))
            }
            Said::Text { id, part, add } => ViewChange::Text(ViewText::new(id, part, add)),
            Said::Plan(plan) => ViewChange::Plan(plan),
            Said::Removed(id) => ViewChange::Removed(ViewRemoved::new(id)),
        })
    }
}

impl ViewPages for Pages {
    fn page(&self, from: BlocksFrom, limit: usize) -> BlockPage {
        let wanted = self.fold().page(from, limit);
        self.fanout.made(wanted)
    }
}

impl Viewing {
    fn take(&mut self, live: Live) {
        // The slots between it and the last one hold what never reached the reader.
        if live.at > self.seen + 1 {
            return self.join_again();
        }
        self.seen = live.at;
        let made = Some(live.queued_at_unix_us);
        if let EventPayload::Transient(TransientPayload::QueueChanged { queue, unsent }) =
            &live.event.payload
        {
            let withdrawn = std::mem::take(&mut self.withdrawn);
            let queue = ViewQueue::new(queue.clone(), unsent.clone()).with_withdrawn(withdrawn);
            let item = ViewItem::new(ViewChange::Queue(queue), made);
            return self.pending.push_back(item);
        }
        self.withdraw(&live.event);
        let said = self.pages.fold().watched(&live.event);
        self.tell(said, made);
    }

    /// Remember a message that somebody took back. One that a hook refused has a turn, whose
    /// end says so.
    fn withdraw(&mut self, event: &Event) {
        if let EventPayload::MessageWithdrawn {
            queue_id,
            why: Withdrawal::Taken | Withdrawal::Dropped,
        } = &event.payload
        {
            self.withdrawn.push(queue_id.clone());
        }
    }

    fn tell(&mut self, said: Vec<Said>, made: Option<u64>) {
        let changes = said.into_iter().filter_map(|said| self.pages.change(said));
        self.pending
            .extend(changes.map(|change| ViewItem::new(change, made)));
    }

    /// The reader fell behind: go on from the session as it is now, and tell what is
    /// different.
    fn join_again(&mut self) {
        let fanout = Arc::clone(&self.pages.fanout);
        let joined = fanout.join();
        let after = fanout
            .record()
            .committed
            .up_to(self.pages.fold().position());
        let mut missed = Vec::new();
        fanout.go_through(after..joined.committed, |event| {
            missed.push(Arc::clone(event));
        });
        missed.iter().for_each(|event| self.withdraw(event));
        let said = self.pages.fold().go_on(&missed, &joined.under_way);
        self.tell(said, None);
        let withdrawn = std::mem::take(&mut self.withdrawn);
        let queue = ViewChange::Queue(joined.queue.with_withdrawn(withdrawn));
        self.pending.push_back(ViewItem::new(queue, None));
        self.live = joined.live;
        self.seen = joined.slot;
    }

    /// Give the reader what the session's ending still owes it, then say that it is over.
    fn close_out(mut self) -> Option<(ViewItem, Self)> {
        while self.pending.is_empty() {
            match self.live.try_recv() {
                Ok(live) => self.take(live),
                Err(broadcast::error::TryRecvError::Lagged(_)) => self.join_again(),
                Err(_) => return None,
            }
        }
        self.pending.pop_front().map(|item| (item, self))
    }
}

async fn next_change(mut viewing: Viewing) -> Option<(ViewItem, Viewing)> {
    loop {
        if let Some(item) = viewing.pending.pop_front() {
            return Some((item, viewing));
        }
        if *viewing.ended.borrow() {
            return viewing.close_out();
        }
        let received = tokio::select! {
            _ = viewing.ended.changed() => return viewing.close_out(),
            received = viewing.live.recv() => received,
        };
        match received {
            Ok(live) => viewing.take(live),
            Err(broadcast::error::RecvError::Lagged(_)) => viewing.join_again(),
            Err(broadcast::error::RecvError::Closed) => return viewing.close_out(),
        }
    }
}

#[cfg(test)]
mod tests;
