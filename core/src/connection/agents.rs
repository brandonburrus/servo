//! The session's agents, as its clients list, watch, tell, and stop them.

use std::collections::HashMap;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::stream::Fuse;
use serde::Deserialize;
use servo_agent_plugin_sdk::protocol::connection::AgentTold;
use servo_agent_plugin_sdk::{
    AgentInfo, ChildHandle, Error, EventStream, Result, StreamItem, ViewItem, ViewPages, ViewStream,
};
use tokio::sync::{Mutex, OwnedMutexGuard};

use super::server::Shared;
use super::state::redacted_agent;

/// How often the list is read. No event says that an agent below an agent did something,
/// so the tree is asked, once for every client there is.
const LISTED_EVERY: Duration = Duration::from_millis(500);

/// Which agent a message is about, whatever else it holds.
#[derive(Deserialize)]
pub(super) struct About {
    #[serde(default)]
    pub(super) agent: Option<String>,
}

/// When the agents were last listed. Held while they are.
pub(super) type Listed = Arc<Mutex<Option<Instant>>>;

impl Shared {
    async fn agent(&self, id: &str) -> Result<Arc<dyn ChildHandle>> {
        let agent = if is_name(id) {
            self.session.agent(id).await?
        } else {
            None
        };
        agent.ok_or_else(|| Error::Invalid(format!("this session has no agent {id}")))
    }

    /// List the agents again, unless that is being done or was a moment ago. The first
    /// time can take as long as reading their logs, so nobody waits for it.
    pub(super) fn look_at_agents(self: &Arc<Self>) {
        if let Ok(listed) = Arc::clone(&self.listed).try_lock_owned()
            && listed.is_none_or(|at| at.elapsed() >= LISTED_EVERY)
        {
            let shared = Arc::clone(self);
            tokio::spawn(async move { shared.list_agents(listed).await });
        }
    }

    async fn list_agents(&self, mut listed: OwnedMutexGuard<Option<Instant>>) {
        // What cannot be listed is left as it was.
        if let Ok(agents) = self.session.agents().await {
            self.surfaces.list_agents(agents);
        }
        *listed = Some(Instant::now());
        self.has_listed
            .send_if_modified(|has| !std::mem::replace(has, true));
    }

    /// List the agents as they are now, for a call that changed them or whose client reads
    /// the list next. No client reads after its answer how they were before it.
    pub(super) async fn list_agents_now(&self) {
        let listed = Arc::clone(&self.listed).lock_owned().await;
        self.list_agents(listed).await;
    }
}

/// Whether `id` is spelled as the list spells one. The session also reads `01` as agent
/// 1, and a client would then have the same agent open under two names.
fn is_name(id: &str) -> bool {
    id.split('.')
        .all(|number| number.starts_with(|digit| matches!(digit, '1'..='9')))
}

/// The agent `id` of the session, to be watched or read.
pub(super) async fn find(host: Arc<Shared>, id: String) -> Result<Arc<dyn ChildHandle>> {
    host.agent(&id).await
}

/// Keeps one client's messages to each agent in order. The ones to two agents do not
/// wait for each other, nor for those to the session: an agent that is closing takes a
/// while.
#[derive(Default)]
pub(super) struct Turnstiles(HashMap<String, Arc<Mutex<()>>>);

impl Turnstiles {
    pub(super) fn of(&mut self, agent: &str) -> Arc<Mutex<()>> {
        self.0
            .retain(|_, turnstile| Arc::strong_count(turnstile) > 1);
        Arc::clone(self.0.entry(agent.to_owned()).or_default())
    }
}

/// Tell agent `id` something, once `turnstile` lets this message through. `alone` says
/// that the message is its text and nothing else, which is all an agent is told.
pub(super) async fn tell(
    host: Arc<Shared>,
    turnstile: Arc<Mutex<()>>,
    id: String,
    text: String,
    alone: bool,
) -> Result<AgentTold> {
    let _first = turnstile.lock().await;
    let agent = host.agent(&id).await?;
    if !alone {
        return Err(Error::Invalid(
            "a message to an agent carries no files, names none, has no send_id, and is your own \
             words"
                .to_owned(),
        ));
    }
    let sent = agent.send(&text).await?;
    host.list_agents_now().await;
    Ok(AgentTold::new(sent))
}

/// Stop agent `id` with everything it started, and say how it ended.
pub(super) async fn stop(host: Arc<Shared>, id: String) -> Result<AgentInfo> {
    let agent = host.agent(&id).await?;
    if !agent.info().await.state.is_live() {
        return Err(Error::Invalid(format!("agent {id} has already ended")));
    }
    let ended = agent.stop().await?;
    host.list_agents_now().await;
    Ok(redacted_agent(ended, |text| host.session.redact_text(text)))
}

/// An agent a client has open.
pub(super) struct Followed {
    pub(super) agent: String,
    pub(super) events: Fuse<EventStream>,
}

/// An agent whose conversation a client has open as blocks.
pub(super) struct AgentView {
    pub(super) agent: String,
    /// Nothing once its session has closed. Its blocks can still be read then.
    pub(super) changes: Option<Fuse<ViewStream>>,
    pub(super) pages: Arc<dyn ViewPages>,
}

/// The next change to the blocks of any agent in `views`, as [`next`] takes turns.
pub(super) async fn next_change(views: &mut [AgentView]) -> (String, Option<ViewItem>) {
    futures::future::poll_fn(|cx| {
        for at in 0..views.len() {
            if let Some(changes) = &mut views[at].changes
                && let Poll::Ready(item) = changes.poll_next_unpin(cx)
            {
                let agent = views[at].agent.clone();
                views.rotate_left(at + 1);
                return Poll::Ready((agent, item));
            }
        }
        Poll::Pending
    })
    .await
}

/// The next item of any agent in `followed`, and which one it is of. That agent is the
/// last to be asked next time, so one that says much does not keep the others waiting.
pub(super) async fn next(followed: &mut [Followed]) -> (String, Option<StreamItem>) {
    futures::future::poll_fn(|cx| {
        for at in 0..followed.len() {
            if let Poll::Ready(item) = followed[at].events.poll_next_unpin(cx) {
                let agent = followed[at].agent.clone();
                followed.rotate_left(at + 1);
                return Poll::Ready((agent, item));
            }
        }
        Poll::Pending
    })
    .await
}
