//! GitHub Copilot as a provider.
//!
//! Copilot's models are asked through GitHub's own runtime, the `copilot` program,
//! which this plugin starts and speaks to with GitHub's SDK. The runtime sends the model
//! requests and, for Copilot Fusion, decides which models take which step. Every
//! command a model wants to run comes back here as a call of Servo's one tool.

mod body;
mod decode;
mod factory;
mod live;
mod runtime;

use std::sync::Arc;

use servo_agent_plugin_sdk::{Manifest, Plugin, PluginConfig, Registry, Result};

use factory::CopilotFactory;

/// The plugin id, which is also the config entry it is switched off under.
pub const ID: &str = "copilot";

/// The `api` value a provider entry names to be served by this plugin.
pub const API: &str = "copilot";

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Copilot)
}

#[derive(Clone, Copy, Debug, Default)]
struct Copilot;

#[async_trait::async_trait]
impl Plugin for Copilot {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "GitHub Copilot: its models and Copilot Fusion as a provider, through the copilot program",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.provider(Arc::new(CopilotFactory::shared()));
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
    }
}

#[cfg(test)]
mod tests;
