//! Background jobs: the `job` command, `/jobs`, and session-job bookkeeping.
//!
//! Core supervises session-owned background processes and owns their private,
//! capped log files. It holds the session's agents beside them, under the same ids.
//! This plugin supplies the model-facing `job` command, the `/jobs` slash command,
//! the private metadata store under `plugins/jobs/`, and the session lifecycle
//! hooks that reconcile that store.
//!
//! See `spec/adr/0036-session-owned-background-jobs.md`.

mod agents;
mod app;
mod command;
mod hooks;
mod manager;
mod page;
mod pages;
mod render;
mod settings;
mod slash;
#[cfg(test)]
mod stubs;
mod timer;

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    HelpTopic, Manifest, Plugin, PluginConfig, Registry, Result, SessionJobs, SlashCommandOptions,
};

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

#[async_trait::async_trait]
impl Plugin for Jobs {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Lets the model keep commands running in the background.",
        )
        .with_hook_timeout_s(HOOK_TIMEOUT_S)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        registry.command(Arc::new(JobCommand::new(settings.clone())));
        registry.slash_command_with(
            Arc::new(JobsSlash),
            SlashCommandOptions::new().topic(HelpTopic::Background),
        );
        registry.service::<dyn SessionJobs>(Arc::new(app::App));
        registry.prompt_adornment(Arc::new(timer::Readout::default()));
        for hook in hooks::all(settings) {
            registry.register(hook);
        }
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<settings::Raw>())
    }
}

#[cfg(test)]
mod tests;
