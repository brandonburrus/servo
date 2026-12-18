//! Model-managed context: a `context` command to read how full the window is and
//! to drop, summarize, or pin messages, the policy that applies those edits, and a
//! one-line meter on tool results.

mod command;
mod meter;

use std::sync::Arc;

use servo_agent_sdk::{EditContextPolicy, Manifest, Plugin, PluginConfig, Registry, Result};

use command::ContextCommand;
use meter::{MeterLine, RecordUsage};

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Context)
}

#[derive(Clone, Copy, Debug, Default)]
struct Context;

impl Plugin for Context {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "context",
            env!("CARGO_PKG_VERSION"),
            "Model-managed context: usage, drop, summarize, pin, and a context meter",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.command(Arc::new(ContextCommand));
        registry.context_policy(Arc::new(EditContextPolicy));
        registry.hook(Arc::new(RecordUsage));
        registry.hook(Arc::new(MeterLine));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use servo_agent_sdk::{Contributions, HookPoint, PluginConfig};

    use super::*;

    fn registered(settings: serde_json::Value) -> Result<Contributions> {
        let mut registry = Registry::new("context");
        let serde_json::Value::Object(map) = settings else {
            panic!("settings are an object");
        };
        plugin().register(&mut registry, &PluginConfig::new(map))?;
        Ok(registry.into_contributions())
    }

    #[test]
    fn the_plugin_installs_the_command_the_policy_and_both_hooks() {
        let contributions = registered(serde_json::json!({})).expect("registers");

        let names: Vec<&str> = contributions
            .commands()
            .iter()
            .map(|registered| registered.spec().name.as_str())
            .collect();
        assert_eq!(names, ["context"]);
        let policies: Vec<&str> = contributions
            .context_policies()
            .iter()
            .map(|registered| registered.policy.id())
            .collect();
        assert_eq!(policies, ["core.edits"]);
        let points: Vec<HookPoint> = contributions
            .hooks()
            .iter()
            .map(|registered| registered.hook().point())
            .collect();
        assert_eq!(points, [HookPoint::ModelResponse, HookPoint::ToolAfter]);
    }

    #[test]
    fn a_setting_the_plugin_does_not_have_is_refused_rather_than_ignored() {
        let refused = registered(serde_json::json!({"window": 5})).unwrap_err();
        assert!(refused.to_string().contains("window"), "{refused}");
    }

    #[test]
    fn the_manifest_names_the_plugin_by_the_key_its_config_uses() {
        let manifest = plugin().manifest();
        assert_eq!(manifest.id, "context");
        assert!(Manifest::is_valid_id(manifest.id));
    }
}
