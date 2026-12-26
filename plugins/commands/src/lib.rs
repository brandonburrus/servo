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
mod provider;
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
    Manifest, Plugin, PluginConfig, PriceTable, Registry, Result, SlashCommand, SlashCommandOptions,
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
        // A price change reaches a session with a reload, like every other setting.
        let prices = config.host().extension::<PriceTable>();
        for command in builtins(prices.cloned().unwrap_or_default()) {
            let options = match command.name() {
                // What they put up is drawn by the terminal's own process, and what they need
                // of the session they ask it.
                model::NAME | provider::NAME => SlashCommandOptions::new().for_surface(),
                _ => SlashCommandOptions::new(),
            };
            registry.slash_command_with(command, options);
        }
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
    }
}

/// The commands this plugin contributes, in the order it registers them.
fn builtins(prices: PriceTable) -> Vec<Arc<dyn SlashCommand>> {
    vec![
        Arc::new(fork::Fork),
        Arc::new(rename::Rename),
        Arc::new(storage::Sessions),
        Arc::new(model::Model),
        Arc::new(system_prompt::SystemPrompt),
        Arc::new(inspect::Inspect { prices }),
        Arc::new(effort::Effort),
        Arc::new(provider::Provider),
        Arc::new(plugin::Plugin),
        Arc::new(permissions::Permissions),
        Arc::new(sandbox::Sandbox),
        Arc::new(storage::Storage),
        Arc::new(config::Config),
        Arc::new(reload::Reload),
    ]
}

#[cfg(test)]
mod tests;
