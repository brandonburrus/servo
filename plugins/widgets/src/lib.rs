//! Widgets: small programs that Servo writes for its owner, which add a line, a few words, a
//! page, or a slash command to the interface.
//!
//! A widget runs in a sandbox of its own, apart from Servo. It is told what happens in the
//! session as far as the owner said yes to that, and it describes rows that a surface draws.
//! It has no say in permissions, and what it puts in the message field is for the owner to
//! send.
//!
//! See `spec/tech/widgets.md`.

mod ask;
mod check;
mod command;
mod diff;
mod facts;
mod folder;
mod hooks;
mod hub;
mod library;
mod manifest;
mod page;
mod project;
mod rows;
mod run;
mod slash;
mod source;
mod store;
#[cfg(test)]
mod testing;
mod words;

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    HelpTopic, Manifest, Plugin, PluginConfig, Registry, Result, SlashCommandOptions, WidgetHost,
    Widgets,
};

use hub::{Hub, Shown};

pub use library::Library;

/// The id of the plugin, and the name of its slash command.
pub const ID: &str = "widgets";

/// The plugin handle for the composition root. `host` starts the programs.
#[must_use]
pub fn plugin(host: Arc<dyn WidgetHost>) -> Arc<dyn Plugin> {
    Arc::new(WidgetsPlugin {
        hub: Arc::new(Hub::new(host)),
    })
}

/// What runs outlives a reload, so it is here and not in what is registered.
struct WidgetsPlugin {
    hub: Arc<Hub>,
}

#[async_trait::async_trait]
impl Plugin for WidgetsPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Runs small programs that add lines, pages, and commands to the interface.",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        self.hub.set_up(config.host().service());
        registry.command(Arc::new(command::WidgetCommand(Arc::clone(&self.hub))));
        registry.slash_command_with(
            Arc::new(slash::WidgetsSlash(Arc::clone(&self.hub))),
            SlashCommandOptions::new().topic(HelpTopic::Setup),
        );
        registry.slash_command_source(Arc::new(source::Commands(Arc::clone(&self.hub))));
        registry.service::<dyn Widgets>(Arc::new(Shown(Arc::clone(&self.hub))));
        hooks::register(registry, &self.hub);
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
    }
}

#[cfg(test)]
mod tests;
