//! The slash commands that act on a session: the model it asks, what it may do, what
//! is in it, what stored ones take on disk, and the config and plugins it runs with.
//!
//! They are written against [`FrontendServices`](servo_agent_plugin_sdk::FrontendServices) and
//! the session's handle rather than against a surface, so the same `/model` runs in a
//! surface that draws its transcript with another toolkit, and in a process that links
//! none.

mod apply;
mod config;
mod effort;
mod fork;
mod import;
mod inspect;
mod model;
mod names;
mod permissions;
mod plugin;
mod provider;
mod reload;
mod rename;
mod sandbox;
mod storage;
#[cfg(test)]
mod testing;
mod text;
mod turn;
mod update;

pub use inspect::records;

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    HelpTopic, Manifest, Plugin, PluginConfig, PriceTable, Registry, Result, SlashCommand,
    SlashCommandOptions,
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
            "The commands that act on the session.",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        // A price change reaches a session with a reload, like every other setting.
        let prices = config.host().extension::<PriceTable>();
        for (topic, command) in by_topic(prices.cloned().unwrap_or_default()) {
            let options = SlashCommandOptions::new().topic(topic);
            let options = match command.name() {
                // What they put up is drawn by the terminal's own process, and what they need
                // of the session they ask it.
                // What `/update` replaces is the program that the terminal was started from.
                import::NAME | model::NAME | provider::NAME | update::NAME => options.for_surface(),
                _ => options,
            };
            registry.slash_command_with(command, options);
        }
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
    }
}

/// The commands this plugin contributes, in the order it registers them, each with where
/// `/help` lists it.
fn by_topic(prices: PriceTable) -> Vec<(HelpTopic, Arc<dyn SlashCommand>)> {
    vec![
        (HelpTopic::Sessions, Arc::new(fork::Fork)),
        (HelpTopic::Sessions, Arc::new(rename::Rename)),
        (HelpTopic::Model, Arc::new(model::Model)),
        (
            HelpTopic::Conversation,
            Arc::new(inspect::Inspect { prices }),
        ),
        (HelpTopic::Model, Arc::new(effort::Effort)),
        (HelpTopic::Model, Arc::new(provider::Provider)),
        (HelpTopic::Setup, Arc::new(import::Import)),
        (HelpTopic::Setup, Arc::new(plugin::Plugin)),
        (HelpTopic::Permissions, Arc::new(permissions::Permissions)),
        (HelpTopic::Permissions, Arc::new(sandbox::Sandbox)),
        (HelpTopic::Setup, Arc::new(storage::Storage)),
        (HelpTopic::Setup, Arc::new(config::Config)),
        (HelpTopic::Setup, Arc::new(reload::Reload)),
        (HelpTopic::Setup, Arc::new(update::Update)),
    ]
}

#[cfg(test)]
fn builtins(prices: PriceTable) -> Vec<Arc<dyn SlashCommand>> {
    by_topic(prices)
        .into_iter()
        .map(|(_, command)| command)
        .collect()
}

#[cfg(test)]
mod tests;
