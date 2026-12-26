//! The events of a session in another process, as far as they are here.

use std::sync::Arc;

use servo_agent_sdk::protocol::connection::{Call, History};
use servo_agent_sdk::{EventStream, HistoryPage, Moment, Result, WatchFrom, Watched};
use tokio::sync::Mutex;

use super::super::client::Client;
use crate::events::Fanout;

/// About how many events a page holds when the whole log is read back. The host gives no
/// more than this at once.
pub(super) const PAGE: usize = 4000;

/// The events of a session, or of one of its agents, from some point of the log on.
pub(super) struct Log {
    /// They, and everything after, for whoever reads them in this process.
    pub(super) fanout: Arc<Fanout>,
    /// The `seq` of the first event in `fanout`, or `None` when the log has none before
    /// it. Held while more is read back, so that nothing is asked for twice.
    first: Mutex<Option<u64>>,
}

impl Log {
    pub(super) fn joined(moment: Moment) -> Self {
        let page = &moment.page;
        let first = page.more.then(|| {
            let first = page.events.first().and_then(|event| event.seq());
            first.unwrap_or(moment.position + 1)
        });
        Self {
            fanout: Fanout::joined(moment),
            first: Mutex::new(first),
        }
    }

    /// Read the log back until every event after `since` is here. `ask` says whose it is.
    pub(super) async fn read_back<C>(
        &self,
        client: &Client,
        since: u64,
        ask: impl Fn(History) -> C,
    ) -> Result<()>
    where
        C: Call<Reply = HistoryPage>,
    {
        let mut first = self.first.lock().await;
        let mut start = *first;
        let mut pages = Vec::new();
        while let Some(before) = start.filter(|first| first - 1 > since) {
            let asked = History::new(before).with_limit(Some(PAGE));
            let page = client.call(ask(asked)).await?;
            start = earlier(&page, before);
            pages.push(page.events);
        }
        if !pages.is_empty() {
            pages.reverse();
            self.fanout.restore_history(pages.concat());
            *first = start;
        }
        Ok(())
    }

    pub(super) fn subscribe(&self, since: Option<u64>) -> EventStream {
        self.fanout.subscribe(since)
    }

    pub(super) async fn watch(&self, from: WatchFrom) -> Result<Watched> {
        // Held, so that `more` is said of the page that is given with it.
        let first = self.first.lock().await;
        let mut watched = self.fanout.watch(from)?;
        watched.moment.page.more |= first.is_some();
        Ok(watched)
    }
}

/// Where to go on reading back after `page`, which ends before `before`, if there is more
/// of the log. A page that leads nowhere ends it.
pub(super) fn earlier(page: &HistoryPage, before: u64) -> Option<u64> {
    let start = page.more.then(|| page.events.first()?.seq()).flatten();
    start.filter(|start| *start < before)
}
