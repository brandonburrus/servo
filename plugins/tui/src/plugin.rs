//! Registering the surface.

use std::sync::Arc;

use servo_agent_sdk::{Manifest, Plugin, PluginConfig, Registry, Result};

use crate::commands;
use crate::frontend::Interactive;

/// The terminal frontend as a plugin.
#[derive(Debug)]
pub(crate) struct Tui;

#[async_trait::async_trait]
impl Plugin for Tui {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "tui",
            env!("CARGO_PKG_VERSION"),
            "The terminal surface: an interactive session with a transcript, tool output, and streaming replies",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.frontend(Arc::new(Interactive::default()));
        let build_info = config.host().build_info().cloned();
        for command in commands::builtins_with(build_info) {
            registry.slash_command_with(command.command(), command.options().clone());
        }
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
    }
}

/// The plugin, ready to be linked into a build.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Tui)
}
