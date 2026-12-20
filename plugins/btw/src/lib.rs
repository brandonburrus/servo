//! Side questions: `/btw` asks the model about the conversation without adding
//! to it.

mod command;

use std::sync::Arc;

use servo_agent_sdk::{Manifest, Plugin, PluginConfig, Registry, Result};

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

impl Plugin for Btw {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Side questions: /btw asks the model about the conversation without adding to it",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.slash_command(Arc::new(SideQuestion));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use servo_agent_sdk::Contributions;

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
    fn the_manifest_names_the_btw_entry_and_says_what_it_is_for() {
        let manifest = plugin().manifest();
        assert_eq!(manifest.id, "btw");
        assert_eq!(
            manifest.description,
            "Side questions: /btw asks the model about the conversation without adding to it"
        );
        assert!(Manifest::is_valid_id(manifest.id));
    }

    #[test]
    fn it_adds_one_slash_command_and_nothing_else() {
        let contributions = registered(serde_json::json!({})).expect("registers");

        let slash: Vec<&str> = contributions
            .slash_commands()
            .iter()
            .map(|registered| registered.command().name())
            .collect();
        assert_eq!(slash, ["btw"]);
        assert!(contributions.hooks().is_empty());
        assert!(contributions.commands().is_empty());
        assert!(contributions.context_policies().is_empty());
    }

    #[test]
    fn a_setting_it_never_asked_for_stops_it_registering() {
        for bad in [
            serde_json::json!({"typo": true}),
            serde_json::json!({"auto": true}),
        ] {
            assert!(registered(bad.clone()).is_err(), "{bad}");
        }
    }
}
