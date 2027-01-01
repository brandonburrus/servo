//! The MCP servers that a client gives a session.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use servo_agent_plugin_sdk::protocol::connection::{GivenServer, ServerReached, ServersGiven};
use servo_agent_plugin_sdk::{ConfigApplied, Error, GivenServers, Result};

use super::server::Shared;
use crate::provider::is_loopback_url;

/// One client, as whoever gave the servers.
pub(super) struct Giver {
    id: u64,
    /// Set once it gave any.
    gave: OnceLock<(GivenServers, Arc<Shared>)>,
}

impl Default for Giver {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            gave: OnceLock::new(),
        }
    }
}

impl Giver {
    /// Give `servers` to the session that `shared` serves.
    pub(super) async fn give(
        &self,
        shared: &Arc<Shared>,
        servers: Vec<GivenServer>,
    ) -> Result<ServersGiven> {
        let session = &shared.session;
        let given = shared.frontend.given_servers();
        let given =
            given.ok_or_else(|| Error::Invalid("this session takes no MCP servers".to_owned()))?;
        let _ = self.gave.set((given.clone(), Arc::clone(shared)));
        let mut waits = false;
        if given.give(self.id, servers) {
            waits = !matches!(session.apply_config().await?, ConfigApplied::Now(_));
        }
        let cwd = session.cwd().unwrap_or_default();
        Ok(match given.outcomes(&cwd) {
            Some(servers) => ServersGiven::new(waits, servers),
            // Those that came just before still wait too.
            None => ServersGiven::new(!given.servers().is_empty(), Vec::new()),
        })
    }
}

impl Drop for Giver {
    /// What this client served itself on the loopback is not reached any more: another program
    /// can listen there next, and would be sent the same key.
    fn drop(&mut self) {
        let Some((given, shared)) = self.gave.take() else {
            return;
        };
        let is_local = |server: &GivenServer| match &server.reached {
            ServerReached::Http { url, .. } | ServerReached::Sse { url, .. } => {
                is_loopback_url(url)
            }
            _ => false,
        };
        if !given.leave(self.id, is_local) {
            return;
        }
        // Without a runtime the whole process is ending.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                // One that has ended has nothing to load again.
                let _ = shared.running().await.apply_config().await;
            });
        }
    }
}
