//! Checkpoints and undo: a shadow git repository that records the session's
//! checkout after each bash call, and `/undo` to take a change back.
//!
//! The model has one tool, `bash`, so there is no edit call to watch: after each
//! call the plugin snapshots the checkout into a repository of its own under the
//! session's plugin state directory ([`servo_agent_plugin_sdk::PLUGIN_STATE_DIR`]), and
//! `/undo` restores a chosen snapshot. The user's own git history, index, refs and
//! configuration are never written. [`git`] runs the `git` binary against the
//! shadow repository, [`shadow`] keeps the restore points in it, and [`hooks`] and
//! [`undo`] are the plugin's two faces.
//!
//! See `spec/adr/0034-checkpoints-plugin.md`.

mod changes;
mod git;
mod hooks;
mod settings;
mod shadow;
mod summary;
#[cfg(test)]
mod testing;
mod undo;

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    Extra, HelpTopic, Manifest, NarrowRule, Plugin, PluginConfig, Registry, Result,
    SlashCommandOptions,
};

pub use changes::{commands_of, file_of};
use hooks::Shared;
pub use settings::ID;

/// Name the checkout of a session that is about to be moved, so its undo history
/// starts over in the new folder. `plugin_dir` is this plugin's directory of the
/// session, and `folder` the one the session is in now.
///
/// # Errors
///
/// The name could not be written.
pub fn remember_checkout(
    plugin_dir: &std::path::Path,
    folder: &std::path::Path,
) -> std::io::Result<()> {
    shadow::remember_checkout(plugin_dir, &hooks::checkout_root(folder))
}
use settings::Settings;
use undo::Undo;

/// How long the plugin's hooks get: the first snapshot of a session hashes every
/// file the checkout does not ignore, which the host's default of five seconds is
/// too short for on a large one.
const HOOK_TIMEOUT_S: u64 = 30;

/// How much can be taken back is the owner's to say, not a repository's.
const NARROW_RULES: &[NarrowRule] = &[
    NarrowRule::user_only("max_history"),
    NarrowRule::user_only("max_file_size"),
];

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Checkpoints)
}

#[derive(Clone, Copy, Debug, Default)]
struct Checkpoints;

#[async_trait::async_trait]
impl Plugin for Checkpoints {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Records the files before each change, so you can go back.",
        )
        .with_hook_timeout_s(HOOK_TIMEOUT_S)
        .with_narrow(NARROW_RULES)
        // The other files here say whose history it was, and that it is gone.
        .with_extras(&[Extra::new("checkpoints", &["repo", "index"])])
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        if config.host().is_chat() {
            return Ok(());
        }
        let shared = Arc::new(Shared::new(settings));
        for hook in hooks::all(&shared) {
            registry.register(hook);
        }
        registry.undo_check(Arc::new(hooks::Undoable));
        registry.slash_command_with(
            Arc::new(Undo),
            SlashCommandOptions::new().topic(HelpTopic::Files),
        );
        registry.change_source(Arc::new(changes::Turns));
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<settings::Raw>())
    }
}

#[cfg(test)]
mod tests;
