//! Keeps a session working until a goal that its owner set is met.
//!
//! The owner says with `/goal` what has to be true at the end. Whenever the model ends a turn
//! too early, Servo starts another one. The model says with `goal done` that the goal is met,
//! and Servo looks at that itself: with a command of the owner's, and with a second model that
//! compares what was said with what was run.
//!
//! See `spec/tech/goals.md`.

mod adornment;
mod command;
mod evidence;
mod form;
mod goal;
mod hooks;
mod judge;
mod page;
mod plan;
mod run;
mod settings;
mod slash;
#[cfg(test)]
mod testing;
mod track;
mod words;

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    HelpTopic, Manifest, PlanGoals, Plugin, PluginConfig, PriceTable, Registry, Result,
    SlashCommandOptions,
};

pub use settings::ID;

use track::Hub;

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Goals {
        hub: Arc::default(),
    })
}

/// A session's goal outlives a reload, so it is here and not in what is registered.
struct Goals {
    hub: Arc<Hub>,
}

#[async_trait::async_trait]
impl Plugin for Goals {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Keeps a session working until the goal you set is met.",
        )
        .with_narrow(settings::NARROW)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let limits = settings::Limits::read(config)?;
        let prices = config.host().extension::<PriceTable>().cloned();
        self.hub.set_up(limits, prices, config.host().service());
        registry.command(Arc::new(command::GoalCommand(Arc::clone(&self.hub))));
        registry.slash_command_with(
            Arc::new(slash::GoalSlash(Arc::clone(&self.hub))),
            SlashCommandOptions::new().topic(HelpTopic::Background),
        );
        registry.prompt_adornment(Arc::new(adornment::Line::new(Arc::clone(&self.hub))));
        registry.service::<dyn PlanGoals>(Arc::new(plan::ForPlans(Arc::clone(&self.hub))));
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
