//! Subagents: sessions that work for the session that started them.
//!
//! The model starts one with the `agent` command and the owner with `/agents`. Core
//! runs an agent, queues it, and brings its answer back; this plugin reads what was
//! asked for, joins it with the definition file and the settings that apply, and
//! shows what core reports. It keeps no state: every list and transcript comes from
//! the session.
//!
//! See `spec/tech/subagents.md`.

mod catalog;
mod command;
mod definition;
mod limits;
mod prompt;
mod render;
mod settings;
mod slash;
mod start;
#[cfg(test)]
mod testing;
mod transcript;

use std::sync::Arc;

use servo_agent_sdk::{ChildSpec, Manifest, NarrowRule, Plugin, PluginConfig, Registry, Result};

use crate::catalog::Catalog;
use crate::command::AgentCommand;
use crate::prompt::DefinitionIndex;
use crate::settings::{DEFAULT_CAUTION_AT, DEFAULT_MAX_DEPTH, DEFAULT_MAX_RUNNING};
use crate::slash::AgentsSlash;
use crate::start::Agents;

/// The manifest id, which is also the top-level config key.
pub const PLUGIN_ID: &str = "agents";

/// Settings a project layer may only lower.
const NARROW_RULES: &[NarrowRule] = &[
    NarrowRule::limit_from("max_depth", DEFAULT_MAX_DEPTH as u64),
    NarrowRule::limit_from("caution_at", DEFAULT_CAUTION_AT as u64),
    NarrowRule::limit_from("max_running", DEFAULT_MAX_RUNNING as u64),
    NarrowRule::limit("limits.requests"),
    NarrowRule::limit("limits.tokens"),
    NarrowRule::limit("limits.cost"),
    NarrowRule::user_only("allow_unenforced_read_only"),
    // Trust in a project covers no folder outside it.
    NarrowRule::user_only("global_dirs"),
];

/// The agents plugin, for the CLI composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(AgentsPlugin)
}

/// The definition called `name`, as the setup of a session that runs as it:
/// instructions, model, effort, commands, limits, `read_only`, `worktree`, and
/// whether the user lets it be read-only where nothing enforces that. The task is
/// empty, and `agents.limits` is not in it, because that is what every agent may
/// spend and not what this definition says.
///
/// `model` is the one named on the command line. It wins over the definition's,
/// which is then not looked up.
///
/// # Errors
///
/// Settings that cannot be read, a name no definition has (the message lists the
/// ones there are), and a short model name `agents.models` does not have.
pub fn definition(config: &PluginConfig, name: &str, model: Option<String>) -> Result<ChildSpec> {
    Agents::load(config)?.defined(name, model)
}

#[derive(Clone, Copy, Debug, Default)]
struct AgentsPlugin;

#[async_trait::async_trait]
impl Plugin for AgentsPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Subagents: the model's `agent` command, `/agents`, and agent definition files",
        )
        .with_narrow(NARROW_RULES)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let agents = Arc::new(Agents::load(config)?);
        // Kept when agents are off, so the ones a stored session has stay readable.
        registry.slash_command(Arc::new(AgentsSlash::new(Arc::clone(&agents))));
        if agents.settings.max_depth == 0 {
            return Ok(());
        }
        report(registry, &agents.settings.dirs.warnings, &agents.catalog);
        if let Some(index) = DefinitionIndex::new(&agents.catalog) {
            registry.prompt(Arc::new(index));
        }
        registry.command(Arc::new(AgentCommand::new(agents)));
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_sdk::settings_schema::<settings::Raw>())
    }
}

/// Tell the person which definition files were not used, or not used whole.
fn report(registry: &mut Registry, dirs: &[String], catalog: &Catalog) {
    for warning in dirs {
        registry.warning(
            warning.clone(),
            "set agents.global_dirs to an absolute path or a ~/ path under an existing home",
        );
    }
    if let Some(withheld) = &catalog.withheld {
        registry.warning(
            format!(
                "{} agent definition(s) under {} were not read because it is not trusted",
                withheld.found,
                withheld.root.display()
            ),
            "trust the project with servo trust grant, or move the files into a global agents \
             directory",
        );
    }
    for skipped in &catalog.skipped {
        registry.warning(
            format!(
                "the agent definition {} was not loaded: {}",
                skipped.path.display(),
                skipped.problem
            ),
            "fix the file, or move it out of the agents directory",
        );
    }
    for shadowed in &catalog.shadowed {
        registry.warning(
            format!(
                "two agent definitions are called {}: {} is used and {} is not",
                shadowed.name,
                shadowed.by.display(),
                shadowed.path.display()
            ),
            "rename one of them",
        );
    }
    let mut unused: Vec<&str> = catalog
        .definitions
        .iter()
        .flat_map(|definition| definition.unused.iter().map(String::as_str))
        .collect();
    unused.sort_unstable();
    unused.dedup();
    if !unused.is_empty() {
        registry.warning(
            format!(
                "agent definitions have fields Servo does not use: {}; /agents list says which files",
                unused.join(", ")
            ),
            "an agent has the commands and permissions of the session that starts it; narrow one \
             with commands or read_only",
        );
    }
}

#[cfg(test)]
mod tests;
