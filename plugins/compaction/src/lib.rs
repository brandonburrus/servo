//! Context compaction: summarize the older part of a conversation with a child
//! session on the summarizer model, and commit one edit that replaces it.

mod auto;
mod command;
mod compact;
mod settings;

use std::sync::Arc;

use servo_agent_sdk::{
    ContextPolicy, EditContextPolicy, Manifest, Message, Plugin, PluginConfig, Registry, Result,
    SessionSnapshot,
};

use auto::{AutoCompact, RecordUsage};
use command::Compact;
use settings::Settings;

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Compaction)
}

#[derive(Clone, Copy, Debug, Default)]
struct Compaction;

impl Plugin for Compaction {
    fn manifest(&self) -> Manifest {
        let mut manifest = Manifest::new(
            "compaction",
            env!("CARGO_PKG_VERSION"),
            "Context compaction: /compact and optional automatic summarizing of older turns",
        )
        // Above the `context` plugin, whose policy this one wraps, so the host
        // selects this one when both are installed.
        .with_hook_timeout_s(120);
        manifest.priority = 100;
        manifest
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        registry.context_policy(Arc::new(CompactionPolicy));
        registry.slash_command(Arc::new(Compact));
        // Without `auto` there is nothing to watch: no hook runs on any turn.
        if settings.auto {
            registry.hook(Arc::new(RecordUsage));
            registry.hook(Arc::new(AutoCompact {
                threshold_percent: settings.auto_threshold_percent,
            }));
        }
        Ok(())
    }
}

/// The view the session shows the model: the committed edits, applied by the
/// SDK's policy. Compaction commits its summaries as edits, so wrapping that
/// policy is all the view needs; registering it is what raises the host's
/// selection above the `context` plugin's.
#[derive(Clone, Copy, Debug, Default)]
struct CompactionPolicy;

impl ContextPolicy for CompactionPolicy {
    fn id(&self) -> &str {
        "compaction"
    }

    fn view(&self, snapshot: &SessionSnapshot) -> Vec<Message> {
        EditContextPolicy.view(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use servo_agent_sdk::{ContextEdit, Contributions, HookPoint};

    use super::*;

    fn registered(settings: serde_json::Value) -> Result<Contributions> {
        let serde_json::Value::Object(map) = settings else {
            panic!("settings are an object");
        };
        let mut registry = Registry::new("compaction");
        plugin().register(&mut registry, &PluginConfig::new(map))?;
        Ok(registry.into_contributions())
    }

    #[test]
    fn the_manifest_outranks_the_context_plugin_and_asks_for_a_long_hook_timeout() {
        let manifest = plugin().manifest();
        assert_eq!(manifest.id, "compaction");
        assert!(manifest.priority > 0, "the context plugin is at 0");
        assert_eq!(manifest.hook_timeout_s, Some(120));
        assert!(Manifest::is_valid_id(manifest.id));
    }

    #[test]
    fn by_default_it_adds_the_policy_and_the_slash_command_and_no_hook() {
        let contributions = registered(serde_json::json!({})).expect("registers");

        let policies: Vec<&str> = contributions
            .context_policies()
            .iter()
            .map(|registered| registered.policy.id())
            .collect();
        assert_eq!(policies, ["compaction"]);
        let slash: Vec<&str> = contributions
            .slash_commands()
            .iter()
            .map(|registered| registered.command().name())
            .collect();
        assert_eq!(slash, ["compact"]);
        assert!(
            contributions.hooks().is_empty(),
            "a build that never asked for auto compaction watches nothing"
        );
    }

    #[test]
    fn turning_auto_on_adds_the_usage_and_turn_start_hooks() {
        let contributions =
            registered(serde_json::json!({"auto": true, "auto_threshold_percent": 70}))
                .expect("registers");

        let points: Vec<HookPoint> = contributions
            .hooks()
            .iter()
            .map(|registered| registered.hook().point())
            .collect();
        assert_eq!(points, [HookPoint::ModelResponse, HookPoint::TurnStart]);
    }

    #[test]
    fn a_bad_setting_stops_the_plugin_registering() {
        for bad in [
            serde_json::json!({"auto_threshold_percent": 0}),
            serde_json::json!({"auto_threshold_percent": 101}),
            serde_json::json!({"auto": 1}),
            serde_json::json!({"typo": true}),
        ] {
            assert!(registered(bad.clone()).is_err(), "{bad}");
        }
    }

    /// The policy shows the model what the committed edits say, so a summary the
    /// plugin committed is what replaces the older messages.
    #[test]
    fn the_policy_applies_the_committed_edits() {
        let snapshot = SessionSnapshot {
            messages: vec![
                Message::user("old question"),
                Message::assistant("old answer"),
                Message::user("new question"),
            ],
            ids: vec![
                Some("msg_1".into()),
                Some("msg_2".into()),
                Some("msg_3".into()),
            ],
            edits: vec![ContextEdit::summarize(
                vec!["msg_1".into(), "msg_2".into()],
                "they greeted",
            )],
            ..SessionSnapshot::default()
        };

        let view = CompactionPolicy.view(&snapshot);

        let texts: Vec<String> = view.iter().map(Message::text).collect();
        assert_eq!(
            texts,
            ["[summary of earlier context]\nthey greeted", "new question"]
        );
        assert_eq!(CompactionPolicy.id(), "compaction");
    }
}
