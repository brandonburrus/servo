//! The reviewer of the permission mode `auto`: the questions a model answers about a
//! command, and what the answers come to.
//!
//! The host decides which commands are reviewed, what a reviewer sees, and what
//! happens to one that is flagged. The contract is `spec/tech/auto-permissions.md`.

mod questions;

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    Decider, Manifest, Plugin, PluginConfig, Registry, Result, Review, ReviewRequest, Reviewer,
};

/// The plugin id, which is also the config entry it is switched off under.
pub const ID: &str = "reviewer";

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(ReviewerPlugin)
}

#[derive(Clone, Copy, Debug, Default)]
struct ReviewerPlugin;

#[async_trait]
impl Plugin for ReviewerPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Command review: what a model is asked about a command in permission mode auto",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.reviewer(Arc::new(HarmReviewer));
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
    }
}

/// Asks whether a command does harm that the owner did not ask for.
#[derive(Clone, Copy, Debug)]
struct HarmReviewer;

#[async_trait]
impl Reviewer for HarmReviewer {
    async fn review(&self, request: &ReviewRequest, decider: &dyn Decider) -> Result<Review> {
        let decision = decider.decide(questions::asked(request)).await?;
        let reason = questions::flagged_for(request, &decision);
        Ok(Review::new(
            reason.is_some(),
            reason,
            decision,
            questions::WORDING,
        ))
    }
}

#[cfg(test)]
mod tests;
