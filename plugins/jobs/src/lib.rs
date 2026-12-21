//! Background jobs: the `job` command, `/jobs`, and session-job bookkeeping.
//!
//! Core supervises session-owned background processes and owns their private,
//! capped log files. This plugin supplies the model-facing `job` command, the
//! `/jobs` slash command, the private metadata store under `plugins/jobs/`, and
//! the session lifecycle hooks that reconcile that store.
//!
//! See `spec/adr/0036-session-owned-background-jobs.md`.

mod command;
mod hooks;
mod manager;
mod render;
mod settings;
mod slash;

use std::sync::Arc;

use servo_agent_sdk::{Manifest, Plugin, PluginConfig, Registry, Result};

use command::JobCommand;
pub use settings::ID;
use settings::Settings;
use slash::JobsSlash;

/// How long the lifecycle hooks get: ending a session may wait two seconds per
/// live job after TERM before the host escalates to KILL.
const HOOK_TIMEOUT_S: u64 = 30;

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Jobs)
}

#[derive(Clone, Copy, Debug, Default)]
struct Jobs;

impl Plugin for Jobs {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Background jobs: the model's `job` command, `/jobs`, and job lifecycle bookkeeping",
        )
        .with_hook_timeout_s(HOOK_TIMEOUT_S)
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        registry.command(Arc::new(JobCommand::new(settings.clone())));
        registry.slash_command(Arc::new(JobsSlash));
        for hook in hooks::all(settings) {
            registry.hook(hook);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use servo_agent_sdk::{Contributions, HookPoint};

    use super::*;

    fn registered(settings: serde_json::Value) -> Result<Contributions> {
        let serde_json::Value::Object(map) = settings else {
            panic!("settings are an object");
        };
        let mut registry = Registry::new(ID);
        plugin().register(&mut registry, &PluginConfig::new(map))?;
        Ok(registry.into_contributions())
    }

    #[test]
    fn manifest_names_the_plugin_and_asks_for_a_longer_hook_timeout() {
        let manifest = plugin().manifest();
        assert_eq!(manifest.id, "jobs");
        assert!(Manifest::is_valid_id(manifest.id));
        assert_eq!(manifest.hook_timeout_s, Some(30));
    }

    #[test]
    fn registers_one_model_command_one_slash_command_and_lifecycle_hooks() {
        let contributions = registered(serde_json::json!({})).expect("registers");
        let commands: Vec<String> = contributions
            .commands()
            .iter()
            .map(|registered| registered.command().spec().name)
            .collect();
        assert_eq!(commands, ["job"]);
        let slash: Vec<&str> = contributions
            .slash_commands()
            .iter()
            .map(|registered| registered.command().name())
            .collect();
        assert_eq!(slash, ["jobs"]);
        let mut points: Vec<HookPoint> = contributions
            .hooks()
            .iter()
            .map(|registered| registered.hook().point())
            .collect();
        points.sort_by_key(|point| point.as_str());
        let mut expected = vec![HookPoint::SessionEnd, HookPoint::SessionStart];
        expected.sort_by_key(|point| point.as_str());
        assert_eq!(points, expected);
    }

    #[test]
    fn bad_settings_refuse_registration() {
        assert!(registered(serde_json::json!({"max_log_bytes": "big"})).is_err());
    }
}
