//! Model-managed context: a `context` command to read how full the window is and
//! to drop, summarize, or pin messages, the policy that applies those edits, and a
//! one-line meter on tool results.

mod command;
mod meter;

use std::sync::Arc;

use servo_agent_sdk::{EditContextPolicy, Manifest, Plugin, PluginConfig, Registry, Result};

use command::ContextCommand;
use meter::{MeterLine, RefusalNote};

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Context)
}

#[derive(Clone, Copy, Debug, Default)]
struct Context;

#[async_trait::async_trait]
impl Plugin for Context {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "context",
            env!("CARGO_PKG_VERSION"),
            "Model-managed context: usage, drop, summarize, pin, and a context meter",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.command(Arc::new(ContextCommand));
        registry.context_policy(Arc::new(EditContextPolicy));
        registry.hook_model_response(Arc::new(RefusalNote));
        registry.hook_tool_after(Arc::new(MeterLine));
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
    }
}

#[cfg(test)]
mod tests;
