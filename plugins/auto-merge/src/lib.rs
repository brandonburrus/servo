//! Takes a session's pull request to a merge.
//!
//! Servo watches GitHub, wakes the session's model for what is new, and merges never, after a
//! question, or by itself. The model fixes, pushes and answers, with a command that has Servo do
//! it with the owner's own login. A text on GitHub never decides anything here.
//!
//! See `spec/tech/auto-merge.md`.

mod act;
mod adornment;
mod app;
mod ask;
mod brief;
mod command;
mod events;
mod form;
mod git;
mod hooks;
mod pages;
mod pull;
mod settings;
mod slash;
mod start;
#[cfg(test)]
mod testing;
mod track;
mod words;
mod work;
mod write;

use std::sync::Arc;

use servo_agent_sdk::{
    HelpTopic, Manifest, Plugin, PluginConfig, Registry, Result, SlashCommandOptions,
};

pub use settings::ID;

use track::{Around, Hub};
use write::Programs;

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    // Looked up once, so that no command of a session can change which ones are used.
    Arc::new(AutoMerge {
        hub: Arc::new(Hub::new(Programs::look_up())),
    })
}

/// What a session follows outlives a reload, so it is here and not in what is registered.
struct AutoMerge {
    hub: Arc<Hub>,
}

#[async_trait::async_trait]
impl Plugin for AutoMerge {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Has the model take a pull request to a merge: fixes, pushes, and answers to comments.",
        )
        .with_narrow(settings::NARROW)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let read = settings::Config::read(config)?;
        let host = config.host();
        self.hub.set_up(read, host.service());
        let around = Around {
            trusted: host.project_trusted(),
            claims: host.servo_home().map(|home| home.join("auto-merge")),
        };
        registry.command(Arc::new(command::AutoMerge(Arc::clone(&self.hub))));
        registry.slash_command_with(
            Arc::new(slash::AutoMergeSlash {
                hub: Arc::clone(&self.hub),
                around: around.clone(),
            }),
            SlashCommandOptions::new().topic(HelpTopic::Files),
        );
        registry.prompt_adornment(Arc::new(adornment::Line {
            hub: Arc::clone(&self.hub),
            around: around.clone(),
        }));
        registry.service::<dyn servo_agent_sdk::AutoMerge>(Arc::new(app::App {
            hub: Arc::clone(&self.hub),
            around: around.clone(),
        }));
        hooks::register(registry, &self.hub, &around);
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_sdk::settings_schema::<settings::Raw>())
    }
}

#[cfg(test)]
mod tests;
