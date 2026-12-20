//! Checkpoints and undo: a shadow git repository that records the session's
//! checkout after each bash call, and `/undo` to take a change back.
//!
//! The model has one tool, `bash`, so there is no edit call to watch: after each
//! call the plugin snapshots the checkout into a repository of its own under the
//! session's plugin state directory ([`servo_agent_sdk::PLUGIN_STATE_DIR`]), and
//! `/undo` restores a chosen snapshot. The user's own git history, index, refs and
//! configuration are never written. [`git`] runs the `git` binary against the
//! shadow repository, [`shadow`] keeps the restore points in it, and [`hooks`] and
//! [`undo`] are the plugin's two faces.
//!
//! See `spec/adr/0034-checkpoints-plugin.md`.

mod git;
mod hooks;
mod settings;
mod shadow;
mod summary;
#[cfg(test)]
mod testing;
mod undo;

use std::sync::Arc;

use servo_agent_sdk::{Manifest, Plugin, PluginConfig, Registry, Result};

use hooks::Shared;
pub use settings::ID;
use settings::Settings;
use undo::Undo;

/// How long the plugin's hooks get: the first snapshot of a session hashes every
/// file the checkout does not ignore, which the host's default of five seconds is
/// too short for on a large one.
const HOOK_TIMEOUT_S: u64 = 30;

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Checkpoints)
}

#[derive(Clone, Copy, Debug, Default)]
struct Checkpoints;

impl Plugin for Checkpoints {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Checkpoints: a shadow git repository of each tool call's changes, and /undo",
        )
        .with_hook_timeout_s(HOOK_TIMEOUT_S)
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        let shared = Arc::new(Shared::new(settings));
        for hook in hooks::all(&shared) {
            registry.hook(hook);
        }
        registry.slash_command(Arc::new(Undo));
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
    fn the_manifest_names_the_plugin_and_asks_for_a_longer_hook_timeout() {
        let manifest = plugin().manifest();
        assert_eq!(manifest.id, "checkpoints");
        assert!(Manifest::is_valid_id(manifest.id));
        assert_eq!(manifest.hook_timeout_s, Some(30));
    }

    #[test]
    fn it_adds_undo_and_one_hook_at_each_point_it_watches_and_no_model_command() {
        let contributions = registered(serde_json::json!({})).expect("registers");
        let slash: Vec<&str> = contributions
            .slash_commands()
            .iter()
            .map(|registered| registered.command().name())
            .collect();
        assert_eq!(slash, ["undo"]);
        assert!(
            contributions.commands().is_empty(),
            "the model gets no command"
        );

        let mut points: Vec<HookPoint> = contributions
            .hooks()
            .iter()
            .map(|registered| registered.hook().point())
            .collect();
        points.sort_by_key(|point| point.as_str());
        let mut expected = vec![
            HookPoint::SessionEnd,
            HookPoint::ToolAfter,
            HookPoint::ToolBefore,
            HookPoint::TurnStart,
            HookPoint::UserMessage,
        ];
        expected.sort_by_key(|point| point.as_str());
        assert_eq!(points, expected);
    }

    #[test]
    fn a_setting_it_does_not_have_stops_the_registration() {
        let error = registered(serde_json::json!({"unknown": 1})).unwrap_err();
        assert!(error.to_string().contains("max_history"), "{error}");
    }

    #[test]
    fn a_history_out_of_range_stops_the_registration_naming_the_key() {
        for bad in [0, 1001] {
            let error = registered(serde_json::json!({"max_history": bad})).unwrap_err();
            assert!(
                error.to_string().contains("checkpoints.max_history"),
                "{error}"
            );
        }
        assert!(registered(serde_json::json!({"max_history": 7})).is_ok());
    }
}
