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
mod critic;
mod definition;
mod help;
mod limits;
mod mention;
mod pages;
mod program;
mod prompt;
mod render;
mod settings;
mod slash;
mod sources;
mod start;
#[cfg(test)]
mod testing;
mod transcript;
mod writing;

use std::path::PathBuf;
use std::sync::Arc;

use servo_agent_plugin_sdk::{
    AgentProgram, ChildSpec, GivenAgent, HelpTopic, Manifest, NarrowRule, Plugin, PluginConfig,
    Registry, Result, SlashCommandOptions, StepAgent, grouped, joined,
};

use crate::catalog::{Catalog, in_folder};
use crate::command::AgentCommand;
use crate::critic::CriticSlash;
use crate::mention::Mentions;
use crate::prompt::DefinitionIndex;
use crate::settings::{DEFAULT_CAUTION_AT, DEFAULT_MAX_DEPTH, DEFAULT_MAX_RUNNING, Settings};
use crate::slash::AgentsSlash;
use crate::start::Agents;

pub use program::{MARKER, Program, Start};
pub use writing::{defined, defined_at, file_of, hash_of, written};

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
    // They say who gets the code: a short name in `critic_model`, or in one of the
    // owner's definitions, is looked up in `models`.
    NarrowRule::user_only("critic_model"),
    NarrowRule::user_only("models"),
    // Trust in a project covers no folder outside it.
    NarrowRule::user_only("global_dirs"),
    // It names programs that run outside the sandbox.
    NarrowRule::user_only("programs"),
];

/// The agents plugin, for the CLI composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(AgentsPlugin)
}

/// The definition called `name`, as the setup of a session that runs as it:
/// instructions, skills, model, effort, commands, limits, `read_only`, `worktree`, and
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

/// The setup of an agent that does a `step` of a workflow, which works directly below the top
/// session. The task is empty, and its skills are the step's own and the definition's.
///
/// # Errors
///
/// Those of [`definition`], and a definition that wants a worktree, which a step has none of.
pub fn step(config: &PluginConfig, step: &StepAgent) -> Result<ChildSpec> {
    Agents::load(config)?.for_step(step)
}

/// The file that the definition of [`step`] is in, and the skills that it names. `None` when the
/// step has no definition, or one that is nowhere.
#[must_use]
pub fn definition_file(config: &PluginConfig, step: &StepAgent) -> Option<(PathBuf, Vec<String>)> {
    let name = step.definition.as_deref()?;
    let mut own = [&step.folder, &step.holder].into_iter().flatten();
    let own = own.find_map(|folder| in_folder(folder, name));
    let catalog = match own {
        Some(own) => own,
        None => Agents::load(config).ok()?.catalog,
    };
    let definition = catalog.find(name)?;
    Some((definition.path.clone(), definition.skills.clone()))
}

/// The program that `config` has under `name`, which is the one at `found` unless the owner
/// named another.
///
/// # Errors
///
/// Settings that cannot be read, a program that the owner turned off, and one that is not
/// installed.
pub fn program(
    config: &PluginConfig,
    name: AgentProgram,
    found: Option<PathBuf>,
) -> Result<Program> {
    let settings = Settings::read(config)?;
    settings.program(name, found)
}

/// How many agents work at once.
///
/// # Errors
///
/// Settings that cannot be read.
pub fn at_once(config: &PluginConfig) -> Result<usize> {
    Ok(Settings::read(config)?.max_running)
}

/// The name and description of every definition [`definition`] takes, sorted by name.
///
/// # Errors
///
/// Settings that cannot be read.
pub fn definitions(config: &PluginConfig) -> Result<Vec<(String, String)>> {
    let catalog = Agents::load(config)?.catalog;
    let described = catalog.definitions.into_iter();
    Ok(described
        .map(|definition| (definition.name, definition.description))
        .collect())
}

#[derive(Clone, Copy, Debug, Default)]
struct AgentsPlugin;

#[async_trait::async_trait]
impl Plugin for AgentsPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Lets the model start other agents, and adds /agents and /critic.",
        )
        .with_narrow(NARROW_RULES)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        if let Some(agent) = config.host().extension::<GivenAgent>() {
            let defined = &agent.described().subagents;
            let agents = Arc::new(Agents::defined_in_code(config, defined)?);
            if let Some(index) = DefinitionIndex::new(&agents) {
                registry.prompt(Arc::new(index));
                registry.command(Arc::new(AgentCommand::new(agents)));
            }
            return Ok(());
        }
        let agents = Arc::new(Agents::load(config)?);
        registry.service::<dyn servo_agent_plugin_sdk::AgentSources>(Arc::new(sources::Sources(
            agents.settings.dirs.clone(),
        )));
        // Kept when agents are off, so the ones a stored session has stay readable.
        registry.slash_command_with(
            Arc::new(AgentsSlash::new(Arc::clone(&agents))),
            SlashCommandOptions::new().topic(HelpTopic::Background),
        );
        if agents.settings.max_depth == 0 {
            return Ok(());
        }
        registry.slash_command_with(
            Arc::new(CriticSlash::new(Arc::clone(&agents))),
            SlashCommandOptions::new().topic(HelpTopic::Background),
        );
        report(registry, &agents.settings.dirs.warnings, &agents.catalog);
        if let Some(index) = DefinitionIndex::new(&agents) {
            registry.prompt(Arc::new(index));
        }
        registry.name_source(Arc::new(Mentions::new(Arc::clone(&agents))));
        registry.command(Arc::new(AgentCommand::new(agents)));
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<settings::Raw>())
    }
}

/// Tell the person which definition files could not be read or lost their name. A file
/// that is not a definition is no news, and neither is a field Servo does not have:
/// the same directories hold files written for other tools.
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
    let skipped = catalog.skipped.iter();
    let skipped = skipped.map(|it| (it.path.display().to_string(), it.problem.as_str()));
    for (paths, problem) in grouped(skipped) {
        registry.warning(
            format!("no agent was loaded from {}: {problem}", joined(&paths)),
            match paths.len() {
                1 => "fix the file, or move it out of the agents directory",
                _ => "fix the files, or move them out of the agents directory",
            },
        );
    }
    match catalog.shadowed.as_slice() {
        [] => {}
        [one] => registry.warning(
            format!(
                "two agent definitions are called {}: {} is used and {} is not",
                one.name,
                one.by.display(),
                one.path.display()
            ),
            "rename one of them",
        ),
        many => {
            let each: Vec<String> = many
                .iter()
                .map(|it| {
                    let (used, not) = (it.by.display(), it.path.display());
                    format!("{}, where {used} is used and {not} is not", it.name)
                })
                .collect();
            registry.warning(
                format!(
                    "{} agent definitions have a name that is taken: {}",
                    many.len(),
                    each.join("; ")
                ),
                "rename one of each",
            );
        }
    }
}

#[cfg(test)]
mod tests;
