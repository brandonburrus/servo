//! Context compaction: have the summarizer model summarize older parts of a
//! conversation, and commit an edit for each summary that puts it in their place.

mod activity;
mod auto;
mod auto_setting;
mod command;
mod compact;
#[cfg(test)]
mod fake;
mod fit;
mod full_window;
mod per_message;
mod settings;
mod strategy;
mod view;

use std::sync::Arc;

use servo_agent_sdk::{
    ContextPolicy, EditContextPolicy, HelpTopic, Manifest, Message, Plugin, PluginConfig, Registry,
    Result, SessionSnapshot, SlashCommandOptions,
};

use activity::Activity;
use auto::AutoCompact;
use auto_setting::AutoSetting;
use command::Compact;
use settings::Settings;

/// The id of the plugin, which its warnings are logged under.
const ID: &str = "compaction";

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Compaction)
}

#[derive(Clone, Copy, Debug, Default)]
struct Compaction;

#[async_trait::async_trait]
impl Plugin for Compaction {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Context compaction: /compact and optional automatic summarizing of older turns",
        )
        .with_hook_timeout_s(120)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        registry.context_policy(Arc::new(CompactionPolicy));
        let activity = Activity::default();
        let auto = Arc::new(AutoSetting::new(settings.auto, config));
        registry.status(Arc::new(activity.clone()));
        registry.slash_command_with(
            Arc::new(Compact {
                settings,
                auto: Arc::clone(&auto),
                activity: activity.clone(),
            }),
            SlashCommandOptions::new().topic(HelpTopic::Conversation),
        );
        // Registered whether or not `auto` is on, because `/compact auto` can turn it
        // on in the middle of a session. Off, it returns before it reads anything.
        registry.hook_turn_start(Arc::new(AutoCompact {
            settings,
            auto,
            activity,
        }));
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_sdk::settings_schema::<settings::Settings>())
    }
}

/// The view the session shows the model: the committed edits, applied by the
/// SDK's policy. Compaction commits its summaries as edits, so wrapping that
/// policy is all the view needs; `wraps` names it explicitly.
#[derive(Clone, Copy, Debug, Default)]
struct CompactionPolicy;

impl ContextPolicy for CompactionPolicy {
    fn id(&self) -> &str {
        ID
    }

    fn wraps(&self) -> Option<&str> {
        Some(servo_agent_sdk::EDIT_CONTEXT_POLICY_ID)
    }

    fn view(&self, snapshot: &SessionSnapshot) -> Vec<Message> {
        EditContextPolicy.view(snapshot)
    }
}

#[cfg(test)]
mod tests;
