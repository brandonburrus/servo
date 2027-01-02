//! User-configured command and HTTP hooks at session lifecycle points, and those of Agent
//! Plugins.

mod config;
mod hook;
mod packaged;
mod process;

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    CommandHook, HookSources, Manifest, NarrowRule, Plugin, PluginConfig, Registry, Result,
};

use config::Settings;
use hook::ConfiguredHandler;

/// The plugin id, which is also the top-level config key.
pub const PLUGIN_ID: &str = "hooks";

const NARROW_RULES: &[NarrowRule] = &[NarrowRule::user_only(config::OUTSIDE)];

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Hooks)
}

/// What the config's handlers run.
struct Programs {
    always: Vec<CommandHook>,
    all: Vec<CommandHook>,
}

impl HookSources for Programs {
    fn find(&self) -> Vec<CommandHook> {
        self.always.clone()
    }

    fn find_all(&self) -> Vec<CommandHook> {
        self.all.clone()
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Hooks;

#[async_trait::async_trait]
impl Plugin for Hooks {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Runs your own scripts when something happens in a session.",
        )
        .with_hook_timeout_s(600)
        .with_narrow(NARROW_RULES)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        let secrets = config.host().secrets();
        registry.service::<dyn HookSources>(Arc::new(Programs {
            always: settings.programs(false),
            all: settings.programs(true),
        }));
        for (index, entry) in settings.handlers.into_iter().enumerate() {
            registry.hook_configured(Arc::new(ConfiguredHandler::new(
                index,
                entry,
                secrets.clone(),
            )));
        }
        // After the owner's own, whose refusal then comes first.
        for handler in packaged::handlers(config.host()) {
            registry.hook_configured(handler);
        }
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<config::BlockKeys>())
    }
}

#[cfg(test)]
mod tests;
