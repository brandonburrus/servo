//! Agent skills: directories of instructions the model loads when a task calls for
//! them, found by the [Agent Skills specification](https://agentskills.io/specification).
//!
//! The prompt lists each skill by name and description. The model runs
//! `skill <name>` to read one, and a person types `/<name>` to hand one to it.
//! Skills come from the user's own directories and from the project's, and the
//! project's are read only when the project is trusted.

mod arguments;
mod catalog;
mod command;
mod files;
mod load;
mod packaged;
mod preload;
mod prompt;
mod settings;
mod skill;
mod slash;
mod sources;
mod writing;

use std::path::PathBuf;
use std::sync::Arc;

use servo_agent_plugin_sdk::{
    Command, CommandSpec, Manifest, NarrowRule, Plugin, PluginConfig, Registry, Result,
    SkillSources, SlashCommandOptions,
};

use crate::catalog::{Catalog, SKILL_FILE, Skill, discover};
pub use crate::command::{Audience, DrawTable};
use crate::command::{Form, SkillCommand};
use crate::files::CommandFiles;
pub use crate::files::FOLDER as COMMANDS_FOLDER;
pub use crate::preload::{preload, preload_from};
use crate::prompt::SkillsIndex;
use crate::settings::Dirs;
use crate::slash::SkillSlash;
use crate::sources::Sources;
pub use crate::writing::{defined, defined_at, written};

/// The manifest id, which is also the top-level config key.
pub const PLUGIN_ID: &str = "skills";

/// Trust in a project covers no folder outside it.
const NARROW_RULES: &[NarrowRule] = &[NarrowRule::user_only("global_dirs")];

/// The skills plugin, for the CLI composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Skills)
}

/// The `skill` command over the skills this config and workspace find, whether or
/// not there are any, as `audience` sees them.
///
/// The plugin only installs the command for a model when there is a skill to load,
/// because an index line for a command that can load nothing is a cost every
/// session pays. A person running `servo skill ls` still wants the answer "none,
/// and here is where I looked", which is what this serves. The same command run
/// from the model's own shell is the model's audience, so it cannot be used to load
/// a skill that is held back from it. `draw` lays out the listing, so that it looks like
/// the caller's other ones.
pub fn skill_command(
    config: &PluginConfig,
    audience: Audience,
    draw: DrawTable,
) -> Result<Arc<dyn Command>> {
    let catalog = Arc::new(discover(&Dirs::resolve(config)?));
    Ok(Arc::new(
        SkillCommand::new(catalog, audience, Form::Cli).drawn_by(draw),
    ))
}

/// The name and description of every skill a person can load, in the order of a listing.
pub fn skills(config: &PluginConfig) -> Result<Vec<(String, String)>> {
    let catalog = discover(&Dirs::resolve(config)?);
    let described = catalog.skills.into_iter();
    Ok(described
        .map(|skill| (skill.name, skill.description))
        .collect())
}

/// The file of the skill `name`, one of [`skills`].
#[must_use]
pub fn skill_file(config: &PluginConfig, name: &str) -> Option<PathBuf> {
    let catalog = discover(&Dirs::resolve(config).ok()?);
    let mut skills = catalog.skills.into_iter();
    let skill = skills.find(|skill| skill.name == name)?;
    Some(skill.dir.join(SKILL_FILE))
}

#[derive(Clone, Copy, Debug, Default)]
struct Skills;

#[async_trait::async_trait]
impl Plugin for Skills {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Loads your skills and suggests them.",
        )
        .with_narrow(NARROW_RULES)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let dirs = Dirs::resolve(config)?;
        let catalog = discover(&dirs);
        report(registry, &dirs, &catalog);

        // A person types the name of a skill they may run, and the model loads the ones
        // it may, so each side is registered for its own set. A skill can be both,
        // either, or neither.
        let mut untypeable = Vec::new();
        for skill in catalog.skills.iter().filter(|skill| skill.user_invocable) {
            if CommandSpec::is_valid_spelling(&skill.name) || skill.package.is_some() {
                registry.slash_command_with(
                    Arc::new(SkillSlash::new(skill.clone())),
                    SlashCommandOptions::default().yielding().with_kind("Skill"),
                );
            } else {
                untypeable.push(skill);
            }
        }
        warn_untypeable(registry, &untypeable);
        registry.service::<dyn SkillSources>(Arc::new(Sources(Dirs::resolve(config)?)));
        packaged::register(registry, &dirs.packages, &catalog);
        packaged::register_files(registry, &catalog.commands.found);

        // Nothing for the model to load means nothing to tell it and no command to
        // spend an index line on.
        if let Some(index) = SkillsIndex::new(&catalog) {
            registry.prompt(Arc::new(index));
            registry.command(Arc::new(SkillCommand::new(
                Arc::new(catalog),
                Audience::Model,
                Form::Model,
            )));
        }
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<settings::Settings>())
    }
}

/// Say which skills asked to be a slash command and cannot be one, because a name
/// that starts with a digit or runs past 32 characters is not something to type.
fn warn_untypeable(registry: &mut Registry, untypeable: &[&Skill]) {
    let names = |skills: Vec<&&Skill>| {
        skills
            .iter()
            .map(|skill| skill.name.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let (loadable, stranded): (Vec<_>, Vec<_>) =
        untypeable.iter().partition(|skill| skill.model_invocable);
    if !loadable.is_empty() {
        registry.warning(
            format!(
                "{} cannot be typed as a slash command, so only the model can load it",
                names(loadable)
            ),
            "rename each skill to a valid command name: lower-case letters, digits, and hyphens, \
             starting with a letter and at most 32 characters",
        );
    }
    if !stranded.is_empty() {
        registry.warning(
            format!(
                "{} cannot be typed as a slash command and is hidden from the model, so only \
                 servo skill load can read it",
                names(stranded)
            ),
            "rename each skill to a valid command name, or load it by path with servo skill load",
        );
    }
}

/// Tell the person what was left out, once per kind: the detail is in
/// `servo skill ls`, so a library with many bad files does not print a line each
/// time a session starts.
fn report(registry: &mut Registry, dirs: &Dirs, catalog: &Catalog) {
    for warning in &dirs.warnings {
        registry.warning(
            warning.clone(),
            "set skills.global_dirs to an absolute path or a ~/ path under an existing home",
        );
    }
    if let Some(withheld) = &catalog.withheld {
        registry.warning(
            format!(
                "{} project skill(s) under {} were not loaded because it is not trusted; \
                 run servo trust grant there to load them",
                withheld.found,
                withheld.root.display()
            ),
            "trust the project with servo trust grant, or move the skills into a global skills \
             directory",
        );
    }
    report_commands(registry, dirs, &catalog.commands);
    if !catalog.skipped.is_empty() {
        registry.warning(
            format!(
                "{} skill(s) were skipped as invalid; servo skill ls says why",
                catalog.skipped.len()
            ),
            "run servo skill ls, then fix each listed file's frontmatter",
        );
    }
    if !catalog.shadowed.is_empty() {
        registry.warning(
            format!(
                "{} skill(s) share a name with one that loads first and were not loaded; \
                 servo skill ls says which",
                catalog.shadowed.len()
            ),
            "run servo skill ls and rename the shadowed skills so their names are unique",
        );
    }
}

/// The same for the commands that are files.
fn report_commands(registry: &mut Registry, dirs: &Dirs, commands: &CommandFiles) {
    if let Some(root) = dirs.project_root.as_ref().filter(|_| commands.withheld > 0) {
        registry.warning(
            format!(
                "{} command(s) in {} were not loaded because it is not trusted; run servo trust \
                 grant there to load them",
                commands.withheld,
                root.join(files::FOLDER).display()
            ),
            "trust the project with servo trust grant, or move the commands into \
             ~/.claude/commands",
        );
    }
    if !commands.skipped.is_empty() {
        registry.warning(
            format!(
                "{} command file(s) were skipped as invalid; servo skill ls says why",
                commands.skipped.len()
            ),
            "run servo skill ls, then fix or rename each listed file",
        );
    }
    if !commands.shadowed.is_empty() {
        registry.warning(
            format!(
                "{} command file(s) share a name with a skill or another command and were not \
                 loaded; servo skill ls says which",
                commands.shadowed.len()
            ),
            "run servo skill ls and rename the shadowed files so their names are unique",
        );
    }
}

#[cfg(test)]
mod tests;
