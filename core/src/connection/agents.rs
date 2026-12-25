//! The session's agents, as its clients list, watch, tell, and stop them.

use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::stream::Fuse;
use serde::Deserialize;
use servo_agent_sdk::protocol::connection::{AgentTold, AttachmentId};
use servo_agent_sdk::{AgentInfo, ChildHandle, Error, EventStream, Result, StreamItem};
use tokio::sync::{Mutex, OwnedMutexGuard};

use super::server::Shared;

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
        self.session
            .agent(id)
            .await?
            .ok_or_else(|| Error::Invalid(format!("this session has no agent {id}")))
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
    }

    /// List the agents as a call left them, so that no client reads after its answer how
    /// they were before it.
    async fn list_agents_now(&self) {
        let listed = Arc::clone(&self.listed).lock_owned().await;
        self.list_agents(listed).await;
    }
}

/// The agent `id` of the session, to be watched or read.
pub(super) async fn find(host: Arc<Shared>, id: String) -> Result<Arc<dyn ChildHandle>> {
    host.agent(&id).await
}

/// Tell agent `id` something. `turnstile` keeps one client's messages in order: they do
/// not queue with the ones for the session, since one that is closing takes a while.
pub(super) async fn tell(
    host: Arc<Shared>,
    turnstile: Arc<Mutex<()>>,
    id: String,
    text: String,
    attachments: Vec<AttachmentId>,
) -> Result<AgentTold> {
    let _first = turnstile.lock().await;
    let agent = host.agent(&id).await?;
    if !attachments.is_empty() {
        return Err(Error::Invalid(
            "a message to an agent carries no files".to_owned(),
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
    Ok(ended)
}

/// An agent a client has open.
pub(super) struct Followed {
    pub(super) agent: String,
    pub(super) events: Fuse<EventStream>,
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
