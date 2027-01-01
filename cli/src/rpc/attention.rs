//! What waits for the owner outside of a conversation, for an app.

use std::sync::Arc;

use servo_agent_core::{ProjectConfigPolicy, plugin_config};
use servo_agent_plugin_memory::{self as memory, Memories};
use servo_agent_plugin_reflection as reflection;
use servo_agent_plugin_sdk::Error;
use servo_agent_plugin_sdk::protocol::rpc::{Attention, ReadAttention};

use super::widgets::refused;
use super::workspaces::{Result, beside};
use super::{App, failure};
use crate::app;
use crate::verbs::Load;

pub(super) async fn read(app: Arc<App>, asked: ReadAttention) -> Result<Attention> {
    beside(move || {
        let sources = app.sources(asked.cwd.as_deref(), ProjectConfigPolicy::IgnoreUntrusted)?;
        let loaded = app::load_from(&sources, Load::Listing);
        let (sources, setup, set) = loaded.map_err(|error| failure(&error))?;
        let is_on = |id: &str| set.enabled().any(|plugin| plugin.id == id);
        let host = app::host_context(&sources);
        let memories = match Memories::open(&host).filter(|_| is_on(memory::ID)) {
            Some(memories) => memories.waiting(),
            None => Ok(0),
        };
        let memories = memories.map_err(|why| refused(Error::Other(why)))?;
        let suggestions = match is_on(reflection::ID) {
            true => {
                let config = plugin_config(&setup.plugins, reflection::ID, &host);
                reflection::waiting(&config, is_on).map_err(refused)?
            }
            false => 0,
        };
        Ok(Attention::new(memories as u64, suggestions as u64))
    })
    .await
}
