//! Automations: tasks that start without the owner.
//!
//! Each is one file in Servo's home. This plugin reads it, shows the owner all of it before it
//! is turned on, finds its times, and holds its runs to their limits. The host starts the
//! sessions and runs the service that calls [`Automations::tick`].
//!
//! See `spec/tech/automations.md`.

mod app;
mod check;
mod command;
mod desk;
mod file;
mod form;
mod limits;
mod listing;
mod log;
mod manage;
mod notify;
mod schedule;
mod settings;
mod slash;
mod state;
mod trial;
mod words;

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    HelpTopic, Manifest, NarrowRule, Plugin, PluginConfig, Registry, Result, RunHost,
    SlashCommandOptions,
};

pub use listing::{DrawTable, Form, LOGGED, Table, plain_table};
pub use manage::{Automations, NotStarted, Proposal};
pub use trial::Trial;
pub use words::{Paint, uncolored};

/// The manifest id, which is also the top-level config key.
pub const PLUGIN_ID: &str = "automations";

/// One limit is for the automations of every project, so no project has a say in it.
const NARROW_RULES: &[NarrowRule] = &[NarrowRule::user_only("day_cost")];

/// The automations plugin, for the composition root, whose `host` starts the sessions.
#[must_use]
pub fn plugin(host: Arc<dyn RunHost>) -> Arc<dyn Plugin> {
    Arc::new(AutomationsPlugin { host })
}

/// The owner's automations, with the limit that `config` sets for all of them.
///
/// # Errors
///
/// Settings that cannot be read, and a Servo home that is not known.
pub fn automations(config: &PluginConfig, host: Arc<dyn RunHost>) -> Result<Automations> {
    Automations::new(host, settings::day_cost_micros(config)?)
}

struct AutomationsPlugin {
    host: Arc<dyn RunHost>,
}

#[async_trait::async_trait]
impl Plugin for AutomationsPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Starts tasks by itself, at set times or when something new turns up, and adds /automation.",
        )
        .with_narrow(NARROW_RULES)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let day_cost = settings::day_cost_micros(config)?;
        // Where Servo has no home there are none, and a session can go on without them.
        let Ok(automations) = Automations::new(Arc::clone(&self.host), day_cost) else {
            return Ok(());
        };
        registry.slash_command_with(
            Arc::new(slash::AutomationSlash::new(automations.clone())),
            SlashCommandOptions::new().topic(HelpTopic::Background),
        );
        registry.command(Arc::new(command::AutomationCommand::new(automations)));
        registry.command(Arc::new(notify::Notify::new(Arc::clone(&self.host))));
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<settings::Raw>())
    }
}

#[cfg(test)]
mod tests;
