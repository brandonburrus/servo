use std::path::Path;

use serde_json::Map;
use servo_agent_plugin_sdk::packages::{PackageSkill, Packages};
use servo_agent_plugin_sdk::{Contributions, HostContext, PluginConfig};

use super::*;

/// A package whose root is `root`, with the skill `both` and the command `both` and `go`.
fn package(root: &Path) -> Package {
    let skill = root.join("skills/both");
    fs::create_dir_all(&skill).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        "# Does both\n\nSee ${CLAUDE_SKILL_DIR}/more.md for $1",
    )
    .unwrap();
    fs::write(
        root.join("go.md"),
        "---\ndescription: d\n---\nLook at !`git status`, then $1",
    )
    .unwrap();
    let mut package = Package::new("demo", root, root.join("data"));
    package.skills = vec![PackageSkill::new("demo:both", skill)];
    let command = |name: &str, text| {
        let hint = Some("[what]".to_owned());
        PackageCommand::new(name, text, Some("Does\nit".to_owned()), hint)
    };
    package.commands = vec![
        command("demo:both", PackageText::Inline("never".to_owned())),
        command("demo:db:go", PackageText::File(root.join("go.md"))),
    ];
    package
}

fn contributions(package: Package) -> Contributions {
    let host = HostContext::new().with_extension(Packages::new(vec![package], Vec::new()));
    let config = PluginConfig::new(Map::new()).with_host(host);
    let mut registry = Registry::new(crate::PLUGIN_ID);
    futures::FutureExt::now_or_never(crate::plugin().register(&mut registry, &config))
        .expect("registration waits on nothing")
        .unwrap();
    registry.into_contributions()
}

#[test]
fn a_package_brings_its_skills_and_commands() {
    let tmp = tempfile::tempdir().unwrap();
    let contributions = contributions(package(tmp.path()));
    let commands: Vec<(&str, &str, &str)> = contributions
        .slash_commands()
        .iter()
        .map(|command| command.item())
        .map(|command| (command.name(), command.summary(), command.usage()))
        .collect();
    assert_eq!(
        commands,
        [
            ("demo:both", "Does both", ""),
            ("demo:db:go", "Does it", "[what]")
        ]
    );
    let warnings = contributions.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(
        contributions.commands().len(),
        1,
        "the model can load the skill"
    );
}

#[test]
fn a_command_is_sent_with_its_arguments_and_runs_nothing_itself() {
    let tmp = tempfile::tempdir().unwrap();
    let package = package(tmp.path());
    let command = package.commands[1].clone();
    let prompt = Prompt::new(Arc::new(package), command);
    assert_eq!(
        prompt.turn("the diff").unwrap(),
        "<skill name=\"demo:db:go\">\nLook at (run `git status` and use what it prints), then \
         the\n</skill>"
    );
    fs::remove_file(tmp.path().join("go.md")).unwrap();
    assert!(prompt.turn("").is_err());
}

#[test]
fn a_skill_of_a_package_names_its_own_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let mut dirs = crate::settings::Dirs::resolve(&PluginConfig::new(Map::new())).unwrap();
    dirs.packages = vec![Arc::new(package(tmp.path()))];
    let catalog = crate::catalog::discover(&dirs);
    let skill = catalog.find("demo:both").unwrap();
    let loaded = crate::load::render(skill).unwrap();
    let folder = tmp.path().join("skills/both").display().to_string();
    assert!(
        loaded.contains(&format!("See {folder}/more.md for $1")),
        "{loaded}"
    );
}

#[test]
fn only_a_command_in_backticks_becomes_a_request() {
    for text in ["wow!`x`", "a !`` b", "a !`open", "a !`x\ny`"] {
        assert_eq!(without_execution(text), text);
    }
    assert_eq!(
        without_execution("!`a` !`b`"),
        "(run `a` and use what it prints) (run `b` and use what it prints)"
    );
}

#[test]
fn a_file_is_read_when_it_is_sent_and_only_inside_the_project() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("project");
    fs::create_dir(&root).unwrap();
    let file = root.join("fix.md");
    fs::write(
        &file,
        "---\nmodel: opus\n---\nFix $1, then ${CLAUDE_PLUGIN_ROOT}",
    )
    .unwrap();
    let prompt = Prompt::of_file(&CommandFile {
        name: "fix".to_owned(),
        description: "Fixes\nit".to_owned(),
        argument_hint: None,
        file: file.clone(),
        within: Some(root),
    });
    assert_eq!(prompt.summary, "Fixes it");
    assert_eq!(
        prompt.turn("12").unwrap(),
        "<skill name=\"fix\">\nFix 12, then ${CLAUDE_PLUGIN_ROOT}\n</skill>"
    );
    fs::write(tmp.path().join("secret"), "secret").unwrap();
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink("../secret", &file).unwrap();
    let error = prompt.turn("").unwrap_err().to_string();
    assert!(error.contains("it resolves outside its project"), "{error}");
}
