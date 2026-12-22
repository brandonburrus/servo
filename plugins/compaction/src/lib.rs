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

use auto::AutoCompact;
use command::Compact;
use settings::Settings;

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
            "compaction",
            env!("CARGO_PKG_VERSION"),
            "Context compaction: /compact and optional automatic summarizing of older turns",
        )
        .with_hook_timeout_s(120)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        registry.context_policy(Arc::new(CompactionPolicy));
        registry.slash_command(Arc::new(Compact));
        // Without `auto` there is nothing to watch: no hook runs on any turn.
        if settings.auto {
            registry.hook_turn_start(Arc::new(AutoCompact {
                threshold_percent: settings.auto_threshold_percent,
            }));
        }
        Ok(())
    }
}

/// The view the session shows the model: the committed edits, applied by the
/// SDK's policy. Compaction commits its summaries as edits, so wrapping that
/// policy is all the view needs; `wraps` names it explicitly.
#[derive(Clone, Copy, Debug, Default)]
struct CompactionPolicy;

impl ContextPolicy for CompactionPolicy {
    fn id(&self) -> &str {
        "compaction"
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
