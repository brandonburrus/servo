//! Canvas: what an agent shows and uses in an app.
//!
//! It has the `browser` command, which passes each line to the browser of the Servo app that
//! has the session open. The app reads the line and does what it says, and the session asks
//! its owner about each site. Without an app that offers a browser there is no command.

mod browser;
mod pages;

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{BrowserLink, Manifest, Plugin, PluginConfig, Registry, Result};

use browser::BrowserCommand;

/// The id of the plugin.
pub const ID: &str = "canvas";

/// The plugin.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Canvas)
}

#[derive(Clone, Copy, Debug)]
struct Canvas;

#[async_trait]
impl Plugin for Canvas {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Lets the model use the browser of the Servo app.",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        if let Some(link) = config.host().extension::<BrowserLink>()
            && link.is_offered()
        {
            registry.command(Arc::new(BrowserCommand(link.clone())));
        }
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
    }
}

#[cfg(test)]
mod tests;
