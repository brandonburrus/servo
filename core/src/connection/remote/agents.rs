//! The agents of a session in another process.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::connection::{
    ForAgent, History, Interrupt, Open, OutputPart, ReadOutput, SendInput,
};
use servo_agent_plugin_sdk::{
    AgentInfo, AgentOutcome, AgentSent, ChildHandle, Event, EventStream, HistoryPage, Moment,
    Result, StreamItem, WatchFrom, Watched,
};

use super::log::{Log, PAGE, earlier};
use super::{RemoteSession, Seen, cannot, lost};

/// How long the host may take to tell how a call left an agent. It lists them twice a
/// second.
const LISTED_WITHIN: Duration = Duration::from_secs(1);

/// The agents whose events the host sends.
#[derive(Default)]
pub(super) struct Agents {
    open: Mutex<HashMap<String, Opened>>,
    /// Held while one is opened, so that each opening knows which answer is its own.
    opening: tokio::sync::Mutex<()>,
}

enum Opened {
    /// The host was asked for it. What it says meanwhile is kept with its place among
    /// all that it says, since only its answer tells what follows that.
    Asked(Vec<(u64, Told)>),
    /// Its events go on from the answer, which was at this place.
    Open(Arc<Log>, u64),
}

/// What the host says of an agent that is open.
pub(super) enum Told {
    Item(StreamItem),
    /// Its session has closed.
    Closed,
}

impl Agents {
    /// Take in what the host said of `agent`, as the `at`th thing it said. What it says of
    /// one that is not open is of no use to anyone.
    pub(super) fn take(&self, agent: &str, at: u64, told: Told) {
        let mut open = self.open();
        match open.get_mut(agent) {
            Some(Opened::Asked(kept)) => kept.push((at, told)),
            Some(Opened::Open(log, place)) => {
                // What came before the answer is of an earlier opening.
                if at >= *place && !tell(log, told) {
                    open.remove(agent);
                }
            }
            None => {}
        }
    }

    /// The connection has ended, and with it every stream.
    pub(super) fn end(&self) {
        for (_, opened) in self.open().iter_mut() {
            match opened {
                Opened::Asked(kept) => kept.push((u64::MAX, Told::Closed)),
                Opened::Open(log, _) => log.fanout.release(),
            }
        }
    }

    /// Go on from `moment`, which the host gave of `agent` as the `place`th thing it said.
    fn follow(&self, agent: &str, place: u64, moment: Moment) -> Arc<Log> {
        let log = Arc::new(Log::joined(moment));
        let mut open = self.open();
        let kept = match open.insert(agent.to_owned(), Opened::Open(Arc::clone(&log), place)) {
            Some(Opened::Asked(kept)) => kept,
            _ => Vec::new(),
        };
        // What came before the answer is of an earlier opening, and part of the moment.
        for (_, told) in kept.into_iter().filter(|(at, _)| *at >= place) {
            if !tell(&log, told) {
                open.remove(agent);
                break;
            }
        }
        log
    }

    fn open(&self) -> MutexGuard<'_, HashMap<String, Opened>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Pass `told` on to whoever reads `log`, and say whether more can follow it.
fn tell(log: &Log, told: Told) -> bool {
    match told {
        Told::Item(StreamItem::Event { event, .. }) => log.write(*event),
        Told::Item(StreamItem::Lagged { dropped }) => log.fanout.lost(dropped),
        Told::Item(_) => {}
        Told::Closed => {
            log.fanout.release();
            return false;
        }
    }
    true
}

/// An agent that is being opened. One whose opening is given up is not open: the host
/// sends its events, and nobody takes them.
struct Asking<'a> {
    agents: &'a Agents,
    agent: &'a str,
}

impl<'a> Asking<'a> {
    fn of(agents: &'a Agents, agent: &'a str) -> Self {
        let asked = Opened::Asked(Vec::new());
        agents.open().insert(agent.to_owned(), asked);
        Self { agents, agent }
    }
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        let mut open = self.agents.open();
        if matches!(open.get(self.agent), Some(Opened::Asked(_))) {
            open.remove(self.agent);
        }
    }
}

/// One agent. It is reached for as long as the session is held.
pub(super) struct Agent {
    session: Weak<RemoteSession>,
    /// As it was when it was looked up.
    info: AgentInfo,
}

impl Agent {
    pub(super) fn new(session: Weak<RemoteSession>, info: AgentInfo) -> Self {
        Self { session, info }
    }

    fn session(&self) -> Result<Arc<RemoteSession>> {
        self.session.upgrade().ok_or_else(lost)
    }

    fn about<T>(&self, call: T) -> ForAgent<T> {
        ForAgent::new(self.info.id.clone(), call)
    }

    /// Its events, with those after `since` when it is opened by this. One that is open
    /// already is not opened again.
    async fn log(&self, session: &RemoteSession, since: Option<u64>) -> Result<Arc<Log>> {
        let open = Open::default().with_after(since);
        let agents = &session.agents;
        let _one = agents.opening.lock().await;
        if let Some(Opened::Open(log, _)) = agents.open().get(&self.info.id) {
            return Ok(Arc::clone(log));
        }
        let _asking = Asking::of(agents, &self.info.id);
        let (place, moment) = session.client.call_in_place(self.about(open)).await?;
        Ok(agents.follow(&self.info.id, place, moment))
    }
}

/// How the host lists `agent`.
fn listed<'a>(seen: &'a Seen, agent: &str) -> Option<&'a AgentInfo> {
    let agents = seen.state.agents.as_ref()?;
    agents.list.iter().find(|info| info.id == agent)
}

#[async_trait]
impl ChildHandle for Agent {
    async fn info(&self) -> AgentInfo {
        self.session
            .upgrade()
            .and_then(|session| listed(&session.seen.borrow(), &self.info.id).cloned())
            .unwrap_or_else(|| self.info.clone())
    }

    async fn send(&self, message: &str) -> Result<AgentSent> {
        let session = self.session()?;
        let told = session.call(self.about(SendInput::new(message))).await?;
        Ok(told.delivery)
    }

    async fn stop(&self) -> Result<AgentInfo> {
        let session = self.session()?;
        let stopped = session.call(self.about(Interrupt::default())).await;
        // The answer can be ahead of the list. The host refuses to stop one that has ended,
        // which the list tells apart from any other reason.
        let mut seen = session.seen.subscribe();
        let ended = seen.wait_for(|seen| {
            let live = listed(seen, &self.info.id).is_some_and(|info| info.state.is_live());
            seen.over || !live
        });
        let ended = match tokio::time::timeout(LISTED_WITHIN, ended).await {
            Ok(Ok(seen)) if !seen.over => listed(&seen, &self.info.id).cloned(),
            _ => None,
        };
        stopped.or_else(|refused| ended.ok_or(refused))
    }

    /// The host gives an agent's answer to the session that started it.
    async fn wait(&self) -> Result<AgentOutcome> {
        Err(cannot("wait for an agent"))
    }

    async fn events(&self) -> Result<Vec<Event>> {
        let mut before = Some(u64::MAX);
        let mut pages = Vec::new();
        while let Some(end) = before {
            let page = self.history(end, PAGE).await?;
            before = earlier(&page, end);
            pages.push(page.events);
        }
        pages.reverse();
        Ok(pages.concat())
    }

    async fn subscribe(&self, since: Option<u64>) -> Result<EventStream> {
        let session = self.session()?;
        let log = self.log(&session, since).await?;
        let ask = |asked: History| self.about(asked);
        log.subscribe(&session.client, since, ask).await
    }

    async fn watch(&self, from: WatchFrom) -> Result<Watched> {
        let session = self.session()?;
        let since = match from {
            WatchFrom::After(since) => Some(since),
            _ => None,
        };
        let log = self.log(&session, since).await?;
        let ask = |asked: History| self.about(asked);
        log.watch(&session.client, from, ask).await
    }

    async fn history(&self, before: u64, limit: usize) -> Result<HistoryPage> {
        let asked = History::new(before).with_limit(Some(limit));
        self.session()?.call(self.about(asked)).await
    }

    async fn read_output(&self, seq: u64, offset: u64, limit: Option<usize>) -> Result<OutputPart> {
        let asked = ReadOutput::new(seq, offset).with_limit(limit);
        self.session()?.call(self.about(asked)).await
    }
}

#[cfg(test)]
mod tests;
