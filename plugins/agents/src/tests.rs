use std::fs;
use std::path::PathBuf;

use serde_json::json;
use servo_agent_plugin_sdk::{Contributions, Error, HostContext, NarrowCheck, PromptEnv};

use super::*;
use crate::testing::config;

/// A user's home and a project, each with one definition.
struct Workspace {
    tmp: tempfile::TempDir,
}

impl Workspace {
    fn new() -> Self {
        let workspace = Self {
            tmp: tempfile::tempdir().unwrap(),
        };
        workspace.write("home/.claude/agents/mine.md", "mine", "");
        workspace.write("project/.servo/agents/ours.md", "ours", "");
        workspace
    }

    fn path(&self, path: &str) -> PathBuf {
        self.tmp.path().join(path)
    }

    fn write(&self, path: &str, name: &str, fields: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            format!("---\nname: {name}\ndescription: The {name} one.\n{fields}---\nWork.\n"),
        )
        .unwrap();
    }

    fn config(&self, trusted: bool, settings: serde_json::Value) -> PluginConfig {
        config(
            settings,
            HostContext::new()
                .with_project(self.path("project"), trusted)
                .with_home(self.path("home"))
                .with_servo_home(self.path("home/.servo")),
        )
    }
}

fn register(config: &PluginConfig) -> Result<Contributions> {
    let mut registry = Registry::new(PLUGIN_ID);
    futures::FutureExt::now_or_never(plugin().register(&mut registry, config))
        .expect("registration waits on nothing")?;
    Ok(registry.into_contributions())
}

fn commands(contributions: &Contributions) -> Vec<&str> {
    contributions
        .commands()
        .iter()
        .map(|registered| registered.spec().name.as_str())
        .collect()
}

fn slash_commands(contributions: &Contributions) -> Vec<&str> {
    contributions
        .slash_commands()
        .iter()
        .map(|registered| registered.item().name())
        .collect()
}

fn warnings(contributions: &Contributions) -> Vec<&str> {
    contributions
        .warnings()
        .iter()
        .map(|warning| warning.warning.message.as_str())
        .collect()
}

fn block(contributions: &Contributions) -> Option<String> {
    let env = PromptEnv::new("macos", "aarch64", "/repo");
    let registered = contributions.prompts().first()?;
    futures::FutureExt::now_or_never(registered.item().render(&env))
        .expect("the block waits on nothing")
        .map(|block| block.text)
}

#[test]
fn the_manifest_is_the_config_key_and_says_what_a_project_may_only_lower() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "agents");
    assert!(Manifest::is_valid_id(&manifest.id));
    let rules: Vec<(&str, NarrowCheck, Option<u64>)> = manifest
        .narrow
        .iter()
        .map(|rule| (&*rule.key, rule.check, rule.default))
        .collect();
    assert_eq!(
        rules,
        [
            // A cap the owner never set is still one a project cannot raise.
            ("max_depth", NarrowCheck::Limit, Some(2)),
            ("caution_at", NarrowCheck::Limit, Some(4)),
            ("max_running", NarrowCheck::Limit, Some(8)),
            ("limits.requests", NarrowCheck::Limit, None),
            ("limits.tokens", NarrowCheck::Limit, None),
            ("limits.cost", NarrowCheck::Limit, None),
            ("allow_unenforced_read_only", NarrowCheck::UserOnly, None),
            ("critic_model", NarrowCheck::UserOnly, None),
            ("models", NarrowCheck::UserOnly, None),
            ("global_dirs", NarrowCheck::UserOnly, None),
            ("programs", NarrowCheck::UserOnly, None),
        ]
    );
}

#[test]
fn a_trusted_project_adds_its_definitions_to_the_users() {
    let workspace = Workspace::new();
    let contributions = register(&workspace.config(true, json!({}))).unwrap();
    assert_eq!(commands(&contributions), ["agent"]);
    assert_eq!(slash_commands(&contributions), ["agents", "critic"]);
    let block = block(&contributions).unwrap();
    assert!(block.contains("- mine: The mine one."), "{block}");
    assert!(block.contains("- ours: The ours one."), "{block}");
    assert!(!block.contains("Work."), "no instructions: {block}");
    assert!(warnings(&contributions).is_empty());
}

#[test]
fn a_project_that_is_not_trusted_is_named_and_not_used() {
    let workspace = Workspace::new();
    let contributions = register(&workspace.config(false, json!({}))).unwrap();
    assert!(!block(&contributions).unwrap().contains("ours"));
    assert_eq!(
        warnings(&contributions),
        [format!(
            "1 agent definition(s) under {} were not read because it is not trusted",
            workspace.path("project").display()
        )]
    );
}

#[test]
fn with_no_definitions_there_is_a_command_and_no_block() {
    let contributions = register(&config(json!({}), HostContext::new())).unwrap();
    assert_eq!(commands(&contributions), ["agent"]);
    assert!(block(&contributions).is_none());
}

/// The slash command stays, because a stored session may still have agents to show.
#[test]
fn a_depth_of_zero_turns_agents_off() {
    let workspace = Workspace::new();
    let contributions = register(&workspace.config(false, json!({"max_depth": 0}))).unwrap();
    assert!(commands(&contributions).is_empty());
    assert!(block(&contributions).is_none());
    assert!(warnings(&contributions).is_empty());
    assert_eq!(slash_commands(&contributions), ["agents"]);
}

#[test]
fn what_was_left_out_is_reported_once_with_what_to_do() {
    let workspace = Workspace::new();
    let binary = workspace.path("home/.claude/agents/binary.md");
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, [0xff, 0xfe]).unwrap();
    workspace.write("home/.agents/agents/ours.md", "ours", "");
    // Neither is news: a file that is no definition, and fields of another tool.
    workspace.write("home/.claude/agents/bad.md", "Bad Name", "");
    workspace.write("home/.claude/agents/a.md", "a", "tools: Read\ncolor: red\n");
    let contributions = register(&workspace.config(true, json!({}))).unwrap();
    let path = |path: &str| workspace.path(path).display().to_string();
    assert_eq!(
        warnings(&contributions),
        [
            format!(
                "no agent was loaded from {}: it is not valid UTF-8",
                binary.display()
            ),
            format!(
                "two agent definitions are called ours: {} is used and {} is not",
                path("project/.servo/agents/ours.md"),
                path("home/.agents/agents/ours.md")
            ),
        ]
    );
    assert!(
        contributions
            .warnings()
            .iter()
            .all(|warning| !warning.warning.hint.is_empty())
    );
}

#[test]
fn a_directory_with_no_home_to_be_in_is_reported() {
    let contributions = register(&config(
        json!({"global_dirs": ["~/team"]}),
        HostContext::new(),
    ))
    .unwrap();
    assert_eq!(warnings(&contributions).len(), 1);
}

#[test]
fn bad_settings_refuse_registration() {
    let refused = register(&config(json!({"max_depth": "deep"}), HostContext::new()));
    assert!(matches!(refused, Err(Error::Invalid(_))));
}

#[test]
fn a_whole_run_can_be_set_up_from_a_definition() {
    let workspace = Workspace::new();
    workspace.write(
        "home/.claude/agents/full.md",
        "full",
        "model: sonnet\neffort: high\nread_only: true\ncommands: [skill]\nmaxTurns: 7\n",
    );
    let settings = json!({
        "models": {"sonnet": "anthropic/claude-sonnet-5-6"},
        "limits": {"tokens": 5},
        "allow_unenforced_read_only": true,
    });
    let config = workspace.config(true, settings);
    let spec = definition(&config, "full", None).unwrap();
    assert_eq!(spec.task, "");
    assert_eq!(spec.instructions.as_deref(), Some("Work."));
    assert_eq!(spec.model.as_deref(), Some("anthropic/claude-sonnet-5-6"));
    assert_eq!(
        spec.effort.as_ref().map(|effort| effort.as_str()),
        Some("high")
    );
    assert!(
        spec.read_only
            && spec.allow_unenforced_read_only
            && spec.workspace == servo_agent_plugin_sdk::AgentWorkspace::Given
    );
    assert!(spec.commands.allows("skill") && !spec.commands.allows("agent"));
    assert_eq!(spec.limits.requests, Some(7));
    assert_eq!(spec.limits.tokens, None, "that is what an agent may spend");
    let named = definition(&config, "full", Some("a/b".to_owned())).unwrap();
    assert_eq!(named.model.as_deref(), Some("a/b"));
    let unknown = definition(&config, "nobody", None).unwrap_err();
    assert_eq!(
        unknown.message(),
        "no agent definition is called nobody; there is full, mine, ours"
    );
}

/// A folder of files with one problem is one warning that names each of them.
#[test]
fn files_with_the_same_problem_share_a_warning() {
    let workspace = Workspace::new();
    for name in ["one", "two"] {
        let binary = workspace.path(&format!("home/.claude/agents/{name}.md"));
        std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
        std::fs::write(&binary, [0xff, 0xfe]).unwrap();
        workspace.write(
            &format!("home/.servo/agents/x{name}.md"),
            &format!("x{name}"),
            "",
        );
        workspace.write(
            &format!("project/.servo/agents/x{name}.md"),
            &format!("x{name}"),
            "",
        );
    }
    let contributions = register(&workspace.config(true, json!({}))).unwrap();
    let path = |path: &str| workspace.path(path).display().to_string();
    let said = warnings(&contributions);
    assert_eq!(
        said[0],
        format!(
            "no agent was loaded from {} and {}: it is not valid UTF-8",
            path("home/.claude/agents/one.md"),
            path("home/.claude/agents/two.md")
        )
    );
    assert!(said[1].starts_with("2 agent definitions have a name that is taken: xone, where "));
    assert!(said[1].contains("; xtwo, where "), "{said:?}");
    assert_eq!(said.len(), 2, "{said:?}");
}
