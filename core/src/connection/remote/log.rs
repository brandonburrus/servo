//! The events of a session in another process, as far as they are here.

use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::connection::{Call, History};
use servo_agent_plugin_sdk::{
    Event, EventSink as _, EventStream, HistoryPage, Moment, Result, WatchFrom, Watched,
};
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
    /// it. Held while more is read back, so that nothing is asked for twice, and until
    /// what was read is with who asked, so that none of it is let go of.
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

    /// Take in the next event. When there are many here, the old ones are let go of, and
    /// asked for again by whoever wants them.
    pub(super) fn write(&self, event: Event) {
        // It is written nowhere but here, so there is nothing to fail.
        let _ = self.fanout.write(event);
        // Not while somebody counts on them, who holds this.
        if let Ok(mut first) = self.first.try_lock()
            && let Some(start) = self.fanout.let_go_of_old()
        {
            *first = Some(start);
        }
    }

    /// Read the log back until every event after `since` is here, and give what `then`
    /// makes of them, with whether there are more before them. `ask` says whose it is.
    pub(super) async fn since<C, T>(
        &self,
        client: &Client,
        since: u64,
        ask: impl Fn(History) -> C,
        then: impl FnOnce(&Arc<Fanout>, bool) -> T,
    ) -> Result<T>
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
        Ok(then(&self.fanout, first.is_some()))
    }

    /// The events from `since` on, or from now.
    pub(super) async fn subscribe<C>(
        &self,
        client: &Client,
        since: Option<u64>,
        ask: impl Fn(History) -> C,
    ) -> Result<EventStream>
    where
        C: Call<Reply = HistoryPage>,
    {
        let Some(after) = since else {
            return Ok(self.fanout.subscribe(None));
        };
        self.since(client, after, ask, |fanout, _| fanout.subscribe(since))
            .await
    }

    pub(super) async fn watch<C>(
        &self,
        client: &Client,
        from: WatchFrom,
        ask: impl Fn(History) -> C,
    ) -> Result<Watched>
    where
        C: Call<Reply = HistoryPage>,
    {
        let since = match from {
            WatchFrom::After(since) => since,
            // What is here is the newest there is.
            _ => u64::MAX,
        };
        self.since(client, since, ask, |fanout, more| {
            let mut watched = fanout.watch(from)?;
            watched.moment.page.more |= more;
            Ok(watched)
        })
        .await?
    }
}

/// Where to go on reading back after `page`, which ends before `before`, if there is more
/// of the log. A page that leads nowhere ends it.
pub(super) fn earlier(page: &HistoryPage, before: u64) -> Option<u64> {
    let start = page.more.then(|| page.events.first()?.seq()).flatten();
    start.filter(|start| *start < before)
}
