//! Plans with the owner before the model changes anything, and keeps the tasks of a plan that
//! they approved.
//!
//! While a plan is made, the model's commands can't change the project. The owner reads the plan
//! on the whole screen, and answers it there with notes. Then its tasks are marked one by one,
//! and Servo reminds the model of those that are left.
//!
//! See `spec/tech/plans.md`.

mod adornment;
mod command;
mod files;
mod folder;
mod goal;
mod help;
mod hooks;
mod parse;
mod picture;
mod plan;
mod review;
mod settings;
mod slash;
mod tasks;
#[cfg(test)]
mod testing;
mod track;
mod words;

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    GoalPlans, HelpTopic, Manifest, Plugin, PluginConfig, Registry, Result, SlashCommandOptions,
};

pub use settings::ID;

use track::Hub;

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Plans {
        hub: Arc::default(),
    })
}

/// A session's plan outlives a reload, so it is here and not in what is registered.
struct Plans {
    hub: Arc<Hub>,
}

#[async_trait::async_trait]
impl Plugin for Plans {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Plans with you before Servo changes anything, and keeps the plan's tasks.",
        )
        .with_narrow(settings::NARROW)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let raw: settings::Raw = config.parse()?;
        self.hub.set_up(raw.model_starts, config.host().service());
        registry.command(Arc::new(command::PlanCommand(Arc::clone(&self.hub))));
        registry.slash_command_with(
            Arc::new(slash::PlanSlash(Arc::clone(&self.hub))),
            SlashCommandOptions::new().topic(HelpTopic::Conversation),
        );
        registry.prompt_adornment(Arc::new(adornment::Line::new(Arc::clone(&self.hub))));
        registry.service::<dyn GoalPlans>(Arc::new(goal::ForGoals(Arc::clone(&self.hub))));
        hooks::register(registry, &self.hub);
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<settings::Raw>())
    }
}

#[cfg(test)]
mod tests;
