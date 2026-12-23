//! User-configured command and HTTP hooks at session lifecycle points.

mod config;
mod hook;

use std::sync::Arc;

use servo_agent_sdk::{Manifest, Plugin, PluginConfig, Registry, Result};

use config::Settings;
use hook::ConfiguredHandler;

/// The plugin id, which is also the top-level config key.
pub const PLUGIN_ID: &str = "hooks";

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Hooks)
}

#[derive(Clone, Copy, Debug, Default)]
struct Hooks;

#[async_trait::async_trait]
impl Plugin for Hooks {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "User-configured command and HTTP hooks at lifecycle points",
        )
        .with_hook_timeout_s(600)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        if settings.handlers.is_empty() {
            return Ok(());
        }
        let secrets = config.host().secrets();
        for (index, entry) in settings.handlers.into_iter().enumerate() {
            registry.hook_configured(Arc::new(ConfiguredHandler::new(
                index,
                entry,
                secrets.clone(),
            )));
        }
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_sdk::settings_schema::<config::BlockKeys>())
    }
}

#[cfg(test)]
mod tests;
