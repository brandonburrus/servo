use std::fs;
use std::path::Path;

use serde_json::json;
use servo_agent_plugin_sdk::{HostContext, PromptEnv};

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
    futures::FutureExt::now_or_never(plugin().register(&mut registry, &config))
        .expect("registration waits on nothing")
        .unwrap();
    registry
}

#[test]
fn the_manifest_is_the_config_key() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "skills");
    assert!(Manifest::is_valid_id(&manifest.id));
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
        .map(|registered| registered.item().name())
        .collect();
    slash.sort_unstable();
    assert_eq!(slash, ["from-home", "from-project"]);

    let block = prompt_text(&contributions).unwrap();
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
        .map(|registered| registered.item().name())
        .collect();
    assert_eq!(slash, ["from-home"]);
    let warnings = contributions.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0]
            .warning
            .message
            .contains("1 project skill(s) under"),
        "{warnings:?}"
    );
    assert!(
        warnings[0].warning.message.contains("servo trust grant"),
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
        .map(|registered| registered.item().name())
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
        .map(|warning| warning.warning.message.as_str())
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
        .map(|registered| registered.item().name())
        .collect();
    assert!(!slash.contains(&"3d-model"), "{slash:?}");
    let said = contributions.warnings()[0].warning.message.as_str();
    assert!(
        said.contains("3d-model cannot be typed as a slash command"),
        "{said}"
    );
    let block = prompt_text(&contributions).unwrap();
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
    let error = futures::FutureExt::now_or_never(plugin().register(&mut registry, &config))
        .expect("registration waits on nothing")
        .unwrap_err();
    assert!(error.to_string().contains("project_dirs"), "{error}");
}

#[test]
fn the_command_for_a_person_exists_even_when_there_is_nothing_to_load() {
    let tmp = tempfile::tempdir().unwrap();
    let host = HostContext::new()
        .with_project(tmp.path(), true)
        .with_home(tmp.path());
    let config = PluginConfig::default().with_host(host);
    let command = skill_command(&config, Audience::Person, crate::command::plain_table).unwrap();
    assert_eq!(command.spec().name, "skill");
}
fn slash_names(contributions: &servo_agent_plugin_sdk::Contributions) -> Vec<String> {
    let mut names: Vec<String> = contributions
        .slash_commands()
        .iter()
        .map(|registered| registered.item().name().to_owned())
        .collect();
    names.sort();
    names
}

fn prompt_text(contributions: &servo_agent_plugin_sdk::Contributions) -> Option<String> {
    let env = PromptEnv::new("macos", "aarch64", "/repo");
    contributions
        .prompts()
        .first()
        .and_then(|prompt| {
            futures::FutureExt::now_or_never(prompt.item().render(&env))
                .expect("the index is built at registration")
        })
        .map(|block| block.text)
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
                registered.item().name().to_owned(),
                registered.item().usage().to_owned(),
            )
        })
        .collect();
    assert!(
        usage.contains(&("fix".to_owned(), "[issue-number]".to_owned())),
        "{usage:?}"
    );
    assert!(
        usage.contains(&("from-home".to_owned(), String::new())),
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
        .map(|warning| warning.warning.message.as_str())
        .collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        said.iter()
            .any(|message| message.starts_with("3d-open cannot be typed")
                && message.ends_with("so only the model can load it")),
        "{said:?}"
    );
    assert!(
        said.iter()
            .any(|message| message.starts_with("3d-hidden cannot be typed")
                && message.contains("hidden from the model, so only servo skill load can read it")),
        "{said:?}"
    );
}

#[test]
fn a_project_cannot_choose_folders_outside_it() {
    let rules = plugin().manifest().narrow;
    let keys: Vec<_> = rules.iter().map(|rule| (&*rule.key, rule.check)).collect();
    let user_only = servo_agent_plugin_sdk::NarrowCheck::UserOnly;
    assert_eq!(keys, [("global_dirs", user_only)]);
}

#[test]
fn a_command_file_is_typed_and_the_model_is_not_told() {
    let workspace = workspace();
    let commands = workspace.project.join(".claude/commands");
    fs::create_dir_all(commands.join("db")).unwrap();
    fs::write(commands.join("db/migrate.md"), "Look at !`git status`").unwrap();
    fs::write(commands.join("from-project.md"), "never").unwrap();
    fs::write(commands.join("2.md"), "never").unwrap();
    let contributions = register(&workspace, true, json!({})).into_contributions();
    let typed: Vec<&str> = contributions
        .slash_commands()
        .iter()
        .map(|command| command.item().name())
        .collect();
    assert_eq!(typed, ["from-home", "from-project", "db:migrate"]);
    let warned: Vec<&str> = contributions
        .warnings()
        .iter()
        .map(|warning| warning.warning.message.as_str())
        .collect();
    assert_eq!(
        warned,
        [
            "1 command file(s) were skipped as invalid; servo skill ls says why",
            "1 command file(s) share a name with a skill or another command and were not loaded; \
             servo skill ls says which",
        ]
    );

    let contributions = register(&workspace, false, json!({})).into_contributions();
    let warned = contributions.warnings();
    let warned = warned.iter().map(|warning| &warning.warning.message);
    let warned: Vec<&String> = warned.collect();
    assert_eq!(warned.len(), 2, "{warned:?}");
    assert!(warned[1].starts_with("3 command(s) in "), "{warned:?}");
}
