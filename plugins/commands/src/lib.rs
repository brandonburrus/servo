//! The slash commands that act on a session: the model it asks, what it may do, what
//! is in it, what stored ones take on disk, and the config and plugins it runs with.
//!
//! They are written against [`FrontendServices`](servo_agent_sdk::FrontendServices) and
//! the session's handle rather than against a surface, so the same `/model` runs in a
//! surface that draws its transcript with another toolkit, and in a process that links
//! none.

mod config;
mod effort;
mod fork;
mod inspect;
mod model;
mod permissions;
mod plugin;
mod reload;
mod rename;
mod sandbox;
mod storage;
mod system_prompt;
#[cfg(test)]
mod testing;
mod text;
mod turn;

use std::sync::Arc;

use servo_agent_sdk::{
    HelpTopic, Manifest, Plugin, PluginConfig, Registry, Result, SlashCommand, SlashCommandOptions,
};

/// The plugin id, which is also the config entry it is switched off under.
pub const ID: &str = "commands";

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Commands)
}

#[derive(Clone, Copy, Debug, Default)]
struct Commands;

#[async_trait::async_trait]
impl Plugin for Commands {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "The slash commands that act on a session: its model, its permissions, its config, and what is in it",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        for (topic, command) in by_topic() {
            registry.slash_command_with(command, SlashCommandOptions::new().topic(topic));
        }
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
    }
}

/// The commands this plugin contributes, in the order it registers them, each with where
/// `/help` lists it.
fn by_topic() -> Vec<(HelpTopic, Arc<dyn SlashCommand>)> {
    vec![
        (HelpTopic::Sessions, Arc::new(fork::Fork)),
        (HelpTopic::Sessions, Arc::new(rename::Rename)),
        (HelpTopic::Sessions, Arc::new(storage::Sessions)),
        (HelpTopic::Model, Arc::new(model::Model)),
        (HelpTopic::Model, Arc::new(system_prompt::SystemPrompt)),
        (HelpTopic::Conversation, Arc::new(inspect::Inspect)),
        (HelpTopic::Model, Arc::new(effort::Effort)),
        (HelpTopic::Setup, Arc::new(plugin::Plugin)),
        (HelpTopic::Permissions, Arc::new(permissions::Permissions)),
        (HelpTopic::Permissions, Arc::new(sandbox::Sandbox)),
        (HelpTopic::Setup, Arc::new(storage::Storage)),
        (HelpTopic::Setup, Arc::new(config::Config)),
        (HelpTopic::Setup, Arc::new(reload::Reload)),
    ]
}

#[cfg(test)]
fn builtins() -> Vec<Arc<dyn SlashCommand>> {
    by_topic().into_iter().map(|(_, command)| command).collect()
}

#[cfg(test)]
mod tests;
