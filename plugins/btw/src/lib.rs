//! Side questions: `/btw` asks the model about the conversation without adding
//! to it.

mod command;

use std::sync::Arc;

use servo_agent_sdk::{
    HelpTopic, Manifest, Plugin, PluginConfig, Registry, Result, SlashCommandOptions,
};

use command::SideQuestion;

/// The plugin id, which is also the config entry it is switched off under.
pub const ID: &str = "btw";

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Btw)
}

#[derive(Clone, Copy, Debug, Default)]
struct Btw;

#[async_trait::async_trait]
impl Plugin for Btw {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Side questions: /btw asks the model about the conversation without adding to it",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.slash_command_with(
            Arc::new(SideQuestion),
            SlashCommandOptions::new().topic(HelpTopic::Conversation),
        );
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
    }
}

#[cfg(test)]
mod tests;
