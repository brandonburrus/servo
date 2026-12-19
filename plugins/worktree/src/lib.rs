//! Git worktrees: a session of its own in a checkout of its own.
//!
//! The plugin owns what Servo knows about git: which checkout a directory is in
//! ([`git::Checkout`]), and the worktree operations built on the `git` binary.
//! It registers `/worktree` and `/branch`. The CLI calls the same library to
//! create a worktree before a session is built in it, because a session's
//! workspace is fixed once the session exists ([ADR-0028]).
//!
//! [ADR-0028]: https://github.com/brandonburrus/servo/blob/main/spec/adr/0028-worktree-plugin.md

mod commands;
pub mod git;
pub mod settings;

use std::path::PathBuf;
use std::sync::Arc;

use servo_agent_sdk::{Manifest, Plugin, PluginConfig, Registry, Result};

use commands::{BranchCommand, WorktreeCommand};
pub use settings::{ID, Settings};

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Worktree)
}

#[derive(Clone, Copy, Debug, Default)]
struct Worktree;

impl Plugin for Worktree {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Git worktrees: /worktree, /branch, and a checkout of its own per session",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        // The root only decides which worktrees `/worktree` offers to remove, so a
        // home it cannot resolve leaves it offering none rather than failing the
        // session.
        let root = servo_home()
            .and_then(|servo_home| settings.root_dir(home().as_deref(), &servo_home).ok());
        registry.slash_command(Arc::new(WorktreeCommand { root }));
        registry.slash_command(Arc::new(BranchCommand));
        Ok(())
    }
}

/// The home directory, as the host reads it: `HOME`, verbatim.
fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

/// The Servo home, as the host reads it: `SERVO_HOME`, else `~/.servo`.
fn servo_home() -> Option<PathBuf> {
    std::env::var_os("SERVO_HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".servo")))
}

#[cfg(test)]
mod tests {
    use servo_agent_sdk::Contributions;

    use super::*;

    fn registered(settings: serde_json::Value) -> Result<Contributions> {
        let serde_json::Value::Object(map) = settings else {
            panic!("settings are an object");
        };
        let mut registry = Registry::new(ID);
        plugin().register(&mut registry, &PluginConfig::new(map))?;
        Ok(registry.into_contributions())
    }

    #[test]
    fn the_manifest_names_the_worktree_entry() {
        let manifest = plugin().manifest();
        assert_eq!(manifest.id, "worktree");
        assert!(Manifest::is_valid_id(manifest.id));
    }

    #[test]
    fn it_adds_the_two_slash_commands_and_nothing_the_model_can_run() {
        let contributions = registered(serde_json::json!({"auto": true})).expect("registers");
        let slash: Vec<&str> = contributions
            .slash_commands()
            .iter()
            .map(|registered| registered.command().name())
            .collect();
        assert_eq!(slash, ["worktree", "branch"]);
        assert!(contributions.commands().is_empty());
        assert!(contributions.hooks().is_empty());
    }

    #[test]
    fn settings_it_does_not_have_stop_the_registration() {
        let error = registered(serde_json::json!({"root": "relative"})).unwrap_err();
        assert!(error.to_string().contains("worktree.root"), "{error}");
        assert!(registered(serde_json::json!({"unknown": 1})).is_err());
    }
}
