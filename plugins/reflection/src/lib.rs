//! Reflection: Servo reads a finished session again and keeps what a later one should know.
//!
//! It happens in the background while Servo is open, once nothing has happened in a session for
//! some hours. `/reflect` only shows what came of it. One request to a model names the places where
//! something can be learned, code looks each of them up, and a second request words the note
//! from that evidence alone. What the owner typed or what commands showed is saved as a
//! memory at once, unless it may weaken security, and anything else waits for them in
//! `/memory`. What everybody in the project needs is suggested as a line in its context files,
//! a command that the owner forbids as a
//! permission, work that they directed by hand as a
//! workflow, and a ticket that they corrected as an update of it. `/reflect` shows those, and nothing
//! in the project or outside changes until the owner accepts one. The contract is `spec/tech/reflection.md`.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::helpers::words::line;
use servo_agent_plugin_sdk::{
    HelpTopic, HostContext, Manifest, Memories, MemoryWhat, NarrowRule, Plugin, PluginConfig,
    Registry, Result, SlashCommandOptions,
};

use crate::kept::Kept;
use crate::pass::{Hub, Reflection};
use crate::review::{ReflectCommand, Tells};
use crate::rounds::Rounds;
use crate::settings::{Has, Settings};
use crate::slash::ReflectSlash;
use crate::suggest::State;

mod accept;
mod again;
mod always;
mod app;
mod branch;
mod by_hand;
mod config;
mod entries;
mod files;
mod helpers;
mod here;
mod jobs;
mod kept;
mod observe;
mod outside;
mod page;
mod pass;
mod pull;
mod review;
mod rounds;
mod scripts;
mod settings;
mod setup;
mod slash;
mod suggest;
mod text;
mod upkeep;
mod weaken;
mod write;

pub use crate::app::{Desk, Redact, standing};
pub use crate::config::ProjectConfig;

/// The plugin id, which is also the config entry it is switched off under.
pub const ID: &str = "reflection";

/// A project could otherwise choose who reads the owner's sessions, and spend their money.
const NARROW: &[NarrowRule] = &[
    NarrowRule::user_only("auto"),
    NarrowRule::user_only("model"),
    NarrowRule::user_only("every_minutes"),
    NarrowRule::user_only("idle_hours"),
    NarrowRule::user_only("day_cost"),
    NarrowRule::user_only("changes"),
];

/// The most declined notes that a request tells of, the latest.
const DECLINED: usize = 50;

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(ReflectionPlugin::default())
}

/// How many suggestions for the project in `config` wait for its owner, where `is_on` says
/// which plugins are. None while reflection does not look by itself, as when a session starts.
///
/// # Errors
///
/// When the settings are wrong.
pub fn waiting(config: &PluginConfig, is_on: impl Fn(&str) -> bool) -> Result<usize> {
    let settings = Settings::read(config)?;
    let host = config.host();
    let project = host.project_identity().filter(|_| !host.project_refused());
    let (Some(home), Some(project), true) = (host.servo_home(), project, settings.auto) else {
        return Ok(0);
    };
    let there = Kept::new(home).suggestions(&project.to_string_lossy());
    let has = Has {
        workflows: is_on("workflows"),
        agents: is_on("agents"),
        skills: is_on("skills"),
        hooks: is_on("hooks"),
        servers: is_on("mcp"),
    };
    // While they cannot be read, there are none to show.
    let there = there.unwrap_or_default().into_iter();
    let waits = there.filter(|one| one.state == State::Waits && settings.shows(one, &has));
    Ok(waits.count())
}

/// Reflection for the project of `host`, when it is in one.
fn of_project(
    host: &HostContext,
    home: &Path,
    settings: Settings,
    hub: Arc<Hub>,
) -> Option<Reflection> {
    Some(Reflection {
        kept: Kept::new(home),
        project: host.project_identity()?.to_string_lossy().into_owned(),
        settings,
        memories: host.service(),
        root: host.project_root().or(host.cwd()).map(Path::to_path_buf),
        context: host.service(),
        workflows: host.service(),
        agents: host.service(),
        skills: host.service(),
        hooks: host.service(),
        servers: host.service(),
        github: host.service(),
        hub,
    })
}

#[derive(Default)]
struct ReflectionPlugin {
    /// Kept over a reload, which must not lose a pass that runs.
    hub: Arc<Hub>,
}

#[async_trait]
impl Plugin for ReflectionPlugin {
    fn manifest(&self) -> Manifest {
        let mut manifest = Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Learns from finished sessions, and suggests changes to the project.",
        )
        .with_reads_sessions();
        manifest.narrow = NARROW.into();
        manifest
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        let host = config.host();
        let Some(home) = host.servo_home() else {
            return Ok(());
        };
        let slash = match host.project_refused() {
            true => ReflectSlash::Refused,
            false => {
                let hub = Arc::clone(&self.hub);
                let Some(reflection) = of_project(host, home, settings, hub) else {
                    return Ok(());
                };
                let reflection = Arc::new(reflection);
                self.hub.lock().latest = Some(Arc::clone(&reflection));
                if reflection.settings.auto {
                    let rounds = Arc::new(Rounds(Arc::clone(&reflection)));
                    registry.hook_session_start(rounds.clone());
                    registry.hook_session_end(rounds);
                }
                registry.command(Arc::new(ReflectCommand(Arc::clone(&reflection))));
                registry.hook_user_message(Arc::new(Tells(Arc::clone(&reflection))));
                ReflectSlash::On(reflection)
            }
        };
        registry.slash_command_with(
            Arc::new(slash),
            SlashCommandOptions::new().topic(HelpTopic::Memory),
        );
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<settings::Raw>())
    }
}

/// The JSON object in `text`, which can have a fence or a word around it.
fn answer<T: DeserializeOwned>(text: &str) -> Option<T> {
    let object = text.get(text.find('{')?..=text.rfind('}')?)?;
    serde_json::from_str(object).ok()
}

/// What a change to a note is about, and whether it removes that.
fn says(what: &MemoryWhat) -> (&str, bool) {
    match what {
        MemoryWhat::Save { about, .. } => (about, false),
        MemoryWhat::Remove { about } => (about, true),
        _ => ("something else", false),
    }
}

/// What the owner declined, for a model.
fn declined(memories: &Memories) -> Value {
    let declined = memories.declined.iter().rev().take(DECLINED);
    declined
        .map(|change| match says(&change.what) {
            (about, false) => json!(about),
            (about, true) => json!(format!("the removal of: {about}")),
        })
        .collect()
}

/// An amount of millionths of a US dollar.
fn dollars(micros: u64) -> String {
    match micros {
        1..10_000 => "less than $0.01".to_owned(),
        micros => format!("${:.2}", micros as f64 / 1e6),
    }
}

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
