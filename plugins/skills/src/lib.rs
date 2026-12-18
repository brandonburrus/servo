//! Agent skills: directories of instructions the model loads when a task calls for
//! them, found by the [Agent Skills specification](https://agentskills.io/specification).
//!
//! The prompt lists each skill by name and description. The model runs
//! `skill load <name>` to read one, and a person types `/<name>` to hand one to it.
//! Skills come from the user's own directories and from the project's, and the
//! project's are read only when the project is trusted.

mod catalog;
mod command;
mod load;
mod prompt;
mod settings;
mod skill;
mod slash;

use std::sync::Arc;

use servo_agent_sdk::{Command, CommandSpec, Manifest, Plugin, PluginConfig, Registry, Result};

use crate::catalog::{Catalog, Skill, discover};
pub use crate::command::Audience;
use crate::command::SkillCommand;
use crate::prompt::SkillsIndex;
use crate::settings::Dirs;
use crate::slash::SkillSlash;

/// The manifest id, which is also the top-level config key.
pub const PLUGIN_ID: &str = "skills";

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
/// a skill that is held back from it.
pub fn skill_command(config: &PluginConfig, audience: Audience) -> Result<Arc<dyn Command>> {
    let catalog = Arc::new(discover(&Dirs::resolve(config)?));
    Ok(Arc::new(SkillCommand::new(catalog, audience)))
}

#[derive(Clone, Copy, Debug, Default)]
struct Skills;

impl Plugin for Skills {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Agent skills: loads instructions from skill directories on demand",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let dirs = Dirs::resolve(config)?;
        let catalog = discover(&dirs);
        report(registry, &dirs, &catalog);

        // A person types the name of a skill they may run, and the model loads the ones
        // it may, so each side is registered for its own set. A skill can be both,
        // either, or neither.
        let mut untypeable = Vec::new();
        for skill in catalog.skills.iter().filter(|skill| skill.user_invocable) {
            if CommandSpec::is_valid_spelling(&skill.name) {
                registry.slash_command(Arc::new(SkillSlash::new(skill.clone())));
            } else {
                untypeable.push(skill);
            }
        }
        warn_untypeable(registry, &untypeable);

        // Nothing for the model to load means nothing to tell it and no command to
        // spend an index line on.
        if let Some(index) = SkillsIndex::new(&catalog) {
            registry.prompt(Arc::new(index));
            registry.command(Arc::new(SkillCommand::new(
                Arc::new(catalog),
                Audience::Model,
            )));
        }
        Ok(())
    }
}

/// Say which skills asked to be a slash command and cannot be one, because a name
/// that starts with a digit or runs past 32 characters is not something to type.
fn warn_untypeable(registry: &mut Registry, untypeable: &[&Skill]) {
    let names = |skills: Vec<&&Skill>| {
        skills
            .iter()
            .map(|skill| format!("`{}`", skill.name))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let (loadable, stranded): (Vec<_>, Vec<_>) =
        untypeable.iter().partition(|skill| skill.model_invocable);
    if !loadable.is_empty() {
        registry.warning(format!(
            "{} cannot be typed as a slash command, so only the model can load it",
            names(loadable)
        ));
    }
    if !stranded.is_empty() {
        registry.warning(format!(
            "{} cannot be typed as a slash command and is hidden from the model, so only \
             `servo skill load` can read it",
            names(stranded)
        ));
    }
}

/// Tell the person what was left out, once per kind: the detail is in
/// `servo skill ls`, so a library with many bad files does not print a line each
/// time a session starts.
fn report(registry: &mut Registry, dirs: &Dirs, catalog: &Catalog) {
    for warning in &dirs.warnings {
        registry.warning(warning.clone());
    }
    if let Some(withheld) = &catalog.withheld {
        registry.warning(format!(
            "{} project skill(s) under `{}` were not loaded because it is not trusted; \
             run `servo trust grant` there to load them",
            withheld.found,
            withheld.root.display()
        ));
    }
    if !catalog.skipped.is_empty() {
        registry.warning(format!(
            "{} skill(s) were skipped as invalid; `servo skill ls` says why",
            catalog.skipped.len()
        ));
    }
    if !catalog.shadowed.is_empty() {
        registry.warning(format!(
            "{} skill(s) share a name with one that loads first and were not loaded; \
             `servo skill ls` says which",
            catalog.shadowed.len()
        ));
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use serde_json::json;
    use servo_agent_sdk::{HostContext, PromptEnv};

    use super::*;

    fn write_skill(root: &Path, name: &str) {
        write_skill_with(root, name, "");
    }

    /// A skill whose frontmatter carries `extra` lines after its description.
    fn write_skill_with(root: &Path, name: &str, extra: &str) {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: The {name} skill.\n{extra}\n---\nBody.\n"),
        )
        .unwrap();
    }

    /// A user home and a project, each with one skill under `.agents/skills`.
    struct Workspace {
        _tmp: tempfile::TempDir,
        home: std::path::PathBuf,
        project: std::path::PathBuf,
    }

    fn workspace() -> Workspace {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let project = tmp.path().join("project");
        write_skill(&home.join(".agents/skills"), "from-home");
        write_skill(&project.join(".agents/skills"), "from-project");
        Workspace {
            home,
            project,
            _tmp: tmp,
        }
    }

    fn register(workspace: &Workspace, trusted: bool, settings: serde_json::Value) -> Registry {
        let host = HostContext::new()
            .with_cwd(&workspace.project)
            .with_project(&workspace.project, trusted)
            .with_home(&workspace.home)
            .with_servo_home(workspace.home.join(".servo"));
        let config = PluginConfig::new(settings.as_object().cloned().unwrap()).with_host(host);
        let mut registry = Registry::new(PLUGIN_ID);
        plugin().register(&mut registry, &config).unwrap();
        registry
    }

    #[test]
    fn the_manifest_is_the_config_key() {
        let manifest = plugin().manifest();
        assert_eq!(manifest.id, "skills");
        assert!(Manifest::is_valid_id(manifest.id));
    }

    #[test]
    fn a_trusted_project_contributes_the_command_the_index_and_a_slash_command_per_skill() {
        let workspace = workspace();
        let contributions = register(&workspace, true, json!({})).into_contributions();

        let commands: Vec<&str> = contributions
            .commands()
            .iter()
            .map(|registered| registered.spec().name.as_str())
            .collect();
        assert_eq!(commands, ["skill"]);

        let mut slash: Vec<&str> = contributions
            .slash_commands()
            .iter()
            .map(|registered| registered.command().name())
            .collect();
        slash.sort_unstable();
        assert_eq!(slash, ["from-home", "from-project"]);

        let env = PromptEnv::new("macos", "aarch64", "/repo", "2026-12-17");
        let block = contributions.prompts()[0]
            .contribution()
            .render(&env)
            .unwrap();
        assert!(
            block.contains("- from-home: The from-home skill."),
            "{block}"
        );
        assert!(
            block.contains("- from-project: The from-project skill."),
            "{block}"
        );
        assert!(
            contributions.warnings().is_empty(),
            "{:?}",
            contributions.warnings()
        );
    }

    #[test]
    fn an_untrusted_project_contributes_only_the_users_skills_and_says_so() {
        let workspace = workspace();
        let contributions = register(&workspace, false, json!({})).into_contributions();

        let slash: Vec<&str> = contributions
            .slash_commands()
            .iter()
            .map(|registered| registered.command().name())
            .collect();
        assert_eq!(slash, ["from-home"]);
        let warnings = contributions.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].message.contains("1 project skill(s) under"),
            "{warnings:?}"
        );
        assert!(
            warnings[0].message.contains("servo trust grant"),
            "{warnings:?}"
        );
        assert_eq!(warnings[0].plugin, "skills");
    }

    #[test]
    fn no_skills_contributes_nothing_to_the_prompt_or_the_command_index() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = Workspace {
            home: tmp.path().join("home"),
            project: tmp.path().join("project"),
            _tmp: tmp,
        };
        let contributions = register(&workspace, true, json!({})).into_contributions();
        assert!(contributions.commands().is_empty());
        assert!(contributions.prompts().is_empty());
        assert!(contributions.slash_commands().is_empty());
        assert!(contributions.warnings().is_empty());
    }

    #[test]
    fn configured_directories_replace_the_defaults() {
        let workspace = workspace();
        let settings = json!({ "global_dirs": [], "project_dirs": [".agents/skills"] });
        let contributions = register(&workspace, true, settings).into_contributions();
        let slash: Vec<&str> = contributions
            .slash_commands()
            .iter()
            .map(|registered| registered.command().name())
            .collect();
        assert_eq!(slash, ["from-project"]);
    }

    #[test]
    fn invalid_and_shadowed_skills_are_reported_once_each_not_per_file() {
        let workspace = workspace();
        let user = workspace.home.join(".agents/skills");
        let repo = workspace.project.join(".agents/skills");
        write_skill(&user, "dup");
        write_skill(&repo, "dup");
        for bad in ["bad-one", "bad-two"] {
            fs::create_dir_all(user.join(bad)).unwrap();
            fs::write(user.join(bad).join("SKILL.md"), "no frontmatter").unwrap();
        }
        let contributions = register(&workspace, true, json!({})).into_contributions();
        let said: Vec<&str> = contributions
            .warnings()
            .iter()
            .map(|warning| warning.message.as_str())
            .collect();
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(
            said.iter()
                .any(|m| m.starts_with("2 skill(s) were skipped as invalid")),
            "{said:?}"
        );
        assert!(
            said.iter()
                .any(|m| m.starts_with("1 skill(s) share a name")),
            "{said:?}"
        );
    }

    #[test]
    fn a_skill_whose_name_cannot_be_typed_is_loadable_but_has_no_slash_command() {
        let workspace = workspace();
        write_skill(&workspace.project.join(".agents/skills"), "3d-model");
        let contributions = register(&workspace, true, json!({})).into_contributions();
        let slash: Vec<&str> = contributions
            .slash_commands()
            .iter()
            .map(|registered| registered.command().name())
            .collect();
        assert!(!slash.contains(&"3d-model"), "{slash:?}");
        let said = contributions.warnings()[0].message.as_str();
        assert!(
            said.contains("`3d-model` cannot be typed as a slash command"),
            "{said}"
        );
        let env = PromptEnv::new("macos", "aarch64", "/repo", "2026-12-17");
        let block = contributions.prompts()[0]
            .contribution()
            .render(&env)
            .unwrap();
        assert!(
            block.contains("- 3d-model:"),
            "the model still sees it: {block}"
        );
    }

    #[test]
    fn bad_settings_stop_registration_with_a_message_naming_the_entry() {
        let config = PluginConfig::new(
            json!({ "project_dirs": ["../x"] })
                .as_object()
                .cloned()
                .unwrap(),
        );
        let mut registry = Registry::new(PLUGIN_ID);
        let error = plugin().register(&mut registry, &config).unwrap_err();
        assert!(error.to_string().contains("project_dirs"), "{error}");
    }

    #[test]
    fn the_command_for_a_person_exists_even_when_there_is_nothing_to_load() {
        let tmp = tempfile::tempdir().unwrap();
        let host = HostContext::new()
            .with_project(tmp.path(), true)
            .with_home(tmp.path());
        let config = PluginConfig::default().with_host(host);
        let command = skill_command(&config, Audience::Person).unwrap();
        assert_eq!(command.spec().name, "skill");
    }
    fn slash_names(contributions: &servo_agent_sdk::Contributions) -> Vec<String> {
        let mut names: Vec<String> = contributions
            .slash_commands()
            .iter()
            .map(|registered| registered.command().name().to_owned())
            .collect();
        names.sort();
        names
    }

    fn prompt_text(contributions: &servo_agent_sdk::Contributions) -> Option<String> {
        let env = PromptEnv::new("macos", "aarch64", "/repo", "2026-12-17");
        contributions
            .prompts()
            .first()
            .and_then(|prompt| prompt.contribution().render(&env))
    }

    #[test]
    fn a_skill_only_the_user_may_run_is_typed_but_never_offered_to_the_model() {
        let workspace = workspace();
        let skills = workspace.project.join(".agents/skills");
        write_skill_with(&skills, "deploy", "disable-model-invocation: true");
        let contributions = register(&workspace, true, json!({})).into_contributions();

        assert!(slash_names(&contributions).contains(&"deploy".to_owned()));
        let block = prompt_text(&contributions).unwrap();
        assert!(!block.contains("deploy"), "{block}");
        assert!(
            block.contains("- from-home:"),
            "the others are still named: {block}"
        );
    }

    #[test]
    fn a_skill_only_the_model_may_run_is_offered_but_has_no_slash_command() {
        let workspace = workspace();
        let skills = workspace.project.join(".agents/skills");
        write_skill_with(&skills, "background", "user-invocable: false");
        let contributions = register(&workspace, true, json!({})).into_contributions();

        assert!(!slash_names(&contributions).contains(&"background".to_owned()));
        assert!(
            prompt_text(&contributions)
                .unwrap()
                .contains("- background:")
        );
        assert!(
            contributions.warnings().is_empty(),
            "a choice is not a warning"
        );
    }

    #[test]
    fn with_only_skills_the_model_may_not_run_there_is_no_prompt_block_and_no_command() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = Workspace {
            home: tmp.path().join("home"),
            project: tmp.path().join("project"),
            _tmp: tmp,
        };
        let skills = workspace.project.join(".agents/skills");
        write_skill_with(&skills, "deploy", "disable-model-invocation: true");
        let contributions = register(&workspace, true, json!({})).into_contributions();

        assert!(
            contributions.commands().is_empty(),
            "no index line for a command with nothing to load"
        );
        assert!(contributions.prompts().is_empty());
        assert_eq!(
            slash_names(&contributions),
            ["deploy"],
            "the person can still run it"
        );
    }

    #[test]
    fn a_skill_nobody_may_invoke_registers_nothing_but_is_still_listed_to_a_person() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = Workspace {
            home: tmp.path().join("home"),
            project: tmp.path().join("project"),
            _tmp: tmp,
        };
        let skills = workspace.project.join(".agents/skills");
        write_skill_with(
            &skills,
            "dormant",
            "disable-model-invocation: true\nuser-invocable: false",
        );
        let contributions = register(&workspace, true, json!({})).into_contributions();
        assert!(contributions.commands().is_empty());
        assert!(contributions.prompts().is_empty());
        assert!(contributions.slash_commands().is_empty());
    }

    #[test]
    fn the_argument_hint_is_what_help_shows_after_the_name() {
        let workspace = workspace();
        let skills = workspace.project.join(".agents/skills");
        write_skill_with(&skills, "fix", "argument-hint: [issue-number]");
        let contributions = register(&workspace, true, json!({})).into_contributions();
        let usage: Vec<(String, String)> = contributions
            .slash_commands()
            .iter()
            .map(|registered| {
                (
                    registered.command().name().to_owned(),
                    registered.command().usage().to_owned(),
                )
            })
            .collect();
        assert!(
            usage.contains(&("fix".to_owned(), "[issue-number]".to_owned())),
            "{usage:?}"
        );
        assert!(
            usage.contains(&("from-home".to_owned(), "[args]".to_owned())),
            "{usage:?}"
        );
    }

    #[test]
    fn a_name_that_cannot_be_typed_is_reported_by_who_can_still_reach_it() {
        let workspace = workspace();
        let skills = workspace.project.join(".agents/skills");
        write_skill(&skills, "3d-open");
        write_skill_with(&skills, "3d-hidden", "disable-model-invocation: true");
        write_skill_with(&skills, "3d-model-only", "user-invocable: false");
        let contributions = register(&workspace, true, json!({})).into_contributions();
        let said: Vec<&str> = contributions
            .warnings()
            .iter()
            .map(|warning| warning.message.as_str())
            .collect();
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(
            said.iter()
                .any(|message| message.starts_with("`3d-open` cannot be typed")
                    && message.ends_with("so only the model can load it")),
            "{said:?}"
        );
        assert!(
            said.iter()
                .any(|message| message.starts_with("`3d-hidden` cannot be typed")
                    && message
                        .contains("hidden from the model, so only `servo skill load` can read it")),
            "{said:?}"
        );
    }
}
