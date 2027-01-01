//! Git worktrees: a session of its own in a checkout of its own.
//!
//! The plugin owns what Servo knows about git: which checkout a directory is in
//! ([`git::Checkout`]), and the worktree operations built on the `git` binary.
//! It registers `/worktree` and `/branch`. The CLI calls the same library to
//! create a worktree before a session is built in it, because a session's
//! workspace is fixed once the session exists ([ADR-0028]).
//!
//! [ADR-0028]: https://github.com/brandonburrus/servo/blob/main/spec/adr/0028-worktree-plugin.md

mod activity;
pub mod changes;
mod commands;
pub mod git;
pub mod settings;
mod snapshots;
pub mod taken;

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    Extra, HelpTopic, Manifest, NarrowRule, Plugin, PluginConfig, RegisteredHook, Registry, Result,
    SlashCommandOptions,
};

use commands::{BranchCommand, WorktreeCommand};
pub use commands::{Counts, Removal, assess, counts_of, removed_message};
pub use settings::{ID, Settings};

/// How long the plugin's hooks get. A command waits this long at most for the files of the
/// last turn, and for those of older ones to go. Each is given up sooner than half of that.
const HOOK_TIMEOUT_S: u64 = 25;

/// How much is kept on the owner's disk is not a repository's to say, and neither is where
/// on it Servo makes checkouts, outside the sandbox.
const NARROW_RULES: &[NarrowRule] = &[
    NarrowRule::user_only("root"),
    NarrowRule::user_only("snapshots"),
];

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Worktree)
}

#[derive(Clone, Copy, Debug, Default)]
struct Worktree;

#[async_trait::async_trait]
impl Plugin for Worktree {
    fn manifest(&self) -> Manifest {
        Manifest::new(ID, env!("CARGO_PKG_VERSION"), "Works with git worktrees.")
        .with_hook_timeout_s(HOOK_TIMEOUT_S)
        .with_narrow(NARROW_RULES)
        // What it knows of the turns besides says that their files are gone.
        .with_extras(&[Extra::new("snapshots", &[git::turns::STORE])])
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        // The root only decides which worktrees `/worktree` offers to remove, so a
        // home it cannot resolve leaves it offering none rather than failing the
        // session. Read from the host's own resolved paths, as `skills` does
        // (plugins/skills/src/settings.rs), not from the process environment
        // directly: a host that supplies different paths must not have `/worktree`
        // check the wrong root and hide worktrees it should offer to remove.
        let host = config.host();
        if host.is_chat() {
            return Ok(());
        }
        let root = host
            .servo_home()
            .and_then(|servo_home| settings.root_dir(host.home(), servo_home).ok());
        registry.change_source(Arc::new(changes::Commits { root: root.clone() }));
        registry.register(RegisteredHook::session_end(ID, Arc::new(changes::Tidy)));
        registry.register(RegisteredHook::user_message(ID, Arc::new(taken::Tell)));
        if settings.snapshots > 0 {
            registry.register(RegisteredHook::turn_end(
                ID,
                Arc::new(snapshots::TurnEnd {
                    most: settings.snapshots,
                }),
            ));
            registry.register(RegisteredHook::turn_start(
                ID,
                Arc::new(snapshots::TurnStart),
            ));
            registry.register(RegisteredHook::tool_before(ID, Arc::new(snapshots::Before)));
            registry.register(RegisteredHook::tool_after(ID, Arc::new(snapshots::After)));
        }
        registry.slash_command_with(
            Arc::new(WorktreeCommand::from_host(
                root,
                settings.default_prefix,
                host,
            )),
            SlashCommandOptions::new().topic(HelpTopic::Files),
        );
        registry.slash_command_with(
            Arc::new(BranchCommand::from_host(host)),
            SlashCommandOptions::new().topic(HelpTopic::Files),
        );
        // Shown while the host adds or removes a worktree through this library.
        registry.status(Arc::new(activity::Status));
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<settings::Settings>())
    }
}

#[cfg(test)]
mod tests;
