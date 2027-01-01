use serde_json::json;
use servo_agent_plugin_sdk::HostContext;

use super::*;
use crate::testing::config;

fn host() -> HostContext {
    HostContext::new()
        .with_cwd("/repo/sub")
        .with_project("/repo", true)
        .with_home("/home/u")
        .with_servo_home("/srv/servo")
}

fn read(settings: serde_json::Value) -> Result<Settings> {
    Settings::read(&config(settings, host()))
}

fn refusal(settings: serde_json::Value) -> String {
    read(settings).unwrap_err().message().to_owned()
}

fn shown(dirs: &[PathBuf]) -> Vec<&str> {
    dirs.iter().map(|dir| dir.to_str().unwrap()).collect()
}

#[test]
fn with_nothing_configured_the_defaults_hold() {
    let settings = read(json!({})).unwrap();
    assert_eq!(settings.max_depth, 2);
    assert_eq!(settings.caution_at, 4);
    assert_eq!(settings.max_running, 8);
    assert!(settings.limits.is_empty());
    assert!(settings.models.is_empty());
    assert!(!settings.allow_unenforced_read_only);
}

#[test]
fn every_setting_is_read() {
    let settings = read(json!({
        "max_depth": 255,
        "caution_at": 0,
        "max_running": 1,
        "limits": {"requests": 5, "cost": 0.25},
        "models": {"sonnet": "anthropic/claude-sonnet-5-6"},
        "allow_unenforced_read_only": true,
    }))
    .unwrap();
    assert_eq!(settings.max_depth, 255);
    assert_eq!(settings.caution_at, 0);
    assert_eq!(settings.max_running, 1);
    assert_eq!(settings.limits.requests, Some(5));
    assert_eq!(settings.limits.cost_micros, Some(250_000));
    assert_eq!(settings.models["sonnet"], "anthropic/claude-sonnet-5-6");
    assert!(settings.allow_unenforced_read_only);
}

#[test]
fn a_null_is_a_setting_left_out() {
    let settings = read(json!({"max_depth": null, "limits": null, "models": null})).unwrap();
    assert_eq!(settings, read(json!({})).unwrap());
}

#[test]
fn a_value_a_key_cannot_take_is_refused_by_name() {
    for (settings, said) in [
        (
            json!({"max_depth": 256}),
            "agents.max_depth is 256, which is not a depth; use a whole number from 0 to 255",
        ),
        (
            json!({"max_depth": -1}),
            "agents.max_depth is -1, which is not a depth; use a whole number from 0 to 255",
        ),
        (
            json!({"caution_at": "4"}),
            "agents.caution_at is \"4\", which is not a number of agents; use a whole number of \
             at least 0",
        ),
        (
            json!({"max_running": 0}),
            "agents.max_running is 0, which is not a number of agents; use a whole number of at \
             least 1",
        ),
        (
            json!({"limits": {"requests": 0}}),
            "agents.limits.requests is 0, which is not a limit; use a whole number of at least 1",
        ),
        (
            json!({"models": ["sonnet"]}),
            "agents.models is [\"sonnet\"], which is not an object from short names to models",
        ),
        (
            json!({"models": {"sonnet": " "}}),
            "agents.models.sonnet is \" \", which is not a model; write it as provider/model",
        ),
        (
            json!({"allow_unenforced_read_only": "yes"}),
            "agents.allow_unenforced_read_only is \"yes\", which is not true or false",
        ),
    ] {
        assert_eq!(refusal(settings), said);
    }
}

#[test]
fn a_key_the_plugin_does_not_have_is_refused() {
    assert!(refusal(json!({"max_agents": 3})).contains("max_agents"));
}

#[test]
fn the_defaults_search_servo_first_then_the_other_tools() {
    let dirs = read(json!({})).unwrap().dirs;
    assert_eq!(
        shown(&dirs.global),
        [
            "/srv/servo/agents",
            "/home/u/.agents/agents",
            "/home/u/.claude/agents",
            "/home/u/.gemini/agents",
            "/home/u/.opencode/agents",
            "/home/u/.github/agents",
            "/home/u/.copilot/agents",
            "/home/u/.cursor/agents",
        ]
    );
    assert_eq!(
        shown(&dirs.project),
        [
            "/repo/.servo/agents",
            "/repo/.agents/agents",
            "/repo/.claude/agents",
            "/repo/.gemini/agents",
            "/repo/.opencode/agents",
            "/repo/.github/agents",
            "/repo/.copilot/agents",
            "/repo/.cursor/agents",
        ]
    );
    assert!(dirs.project_trusted);
    assert!(dirs.warnings.is_empty());
}

#[test]
fn a_host_with_no_locations_searches_nowhere() {
    let dirs = Settings::read(&config(json!({}), HostContext::new()))
        .unwrap()
        .dirs;
    assert!(dirs.global.is_empty() && dirs.project.is_empty());
    assert!(!dirs.project_trusted);
}

#[test]
fn a_configured_list_replaces_the_default_and_an_empty_one_turns_it_off() {
    let dirs = read(json!({
        "global_dirs": ["~/team", "/opt/agents"],
        "project_dirs": [".claude/agents", "./packages/api/.servo/agents"],
    }))
    .unwrap()
    .dirs;
    assert_eq!(shown(&dirs.global), ["/home/u/team", "/opt/agents"]);
    assert_eq!(
        dirs.project,
        [
            Path::new("/repo/.claude/agents"),
            Path::new("/repo/packages/api/.servo/agents")
        ]
    );
    let off = read(json!({"global_dirs": [], "project_dirs": []}))
        .unwrap()
        .dirs;
    assert!(off.global.is_empty() && off.project.is_empty());
}

#[test]
fn a_home_entry_without_a_home_is_a_warning_and_not_a_refusal() {
    let dirs = Settings::read(&config(
        json!({"global_dirs": ["~/team", "/opt/agents"]}),
        HostContext::new(),
    ))
    .unwrap()
    .dirs;
    assert_eq!(shown(&dirs.global), ["/opt/agents"]);
    assert_eq!(dirs.warnings.len(), 1);
    assert!(dirs.warnings[0].contains("~/team"), "{:?}", dirs.warnings);
}

#[test]
fn a_directory_that_cannot_be_placed_is_refused() {
    for (settings, entry) in [
        (json!({"global_dirs": ["team"]}), "global_dirs entry team"),
        (json!({"global_dirs": ["~/"]}), "global_dirs entry ~/"),
        (json!({"project_dirs": ["/etc"]}), "project_dirs entry /etc"),
        (
            json!({"project_dirs": ["../up"]}),
            "project_dirs entry ../up",
        ),
        (json!({"project_dirs": [" "]}), "project_dirs entry"),
        // Trust would not notice a definition there change.
        (
            json!({"project_dirs": ["tools/agents"]}),
            "project_dirs entry tools/agents is not a folder that trusting a project covers",
        ),
        (
            json!({"project_dirs": [".git/x/.claude/agents"]}),
            "project_dirs entry .git/x/.claude/agents is not a folder",
        ),
        (
            json!({"project_dirs": ["Worktrees/a/.claude/agents"]}),
            "project_dirs entry Worktrees/a/.claude/agents is not a folder",
        ),
    ] {
        let said = refusal(settings);
        assert!(said.starts_with(&format!("agents.{entry}")), "{said}");
    }
}

#[test]
fn entries_that_need_a_home_share_a_warning() {
    let said = |entries: &[&str]| {
        let entries: Vec<String> = entries.iter().map(|it| (*it).to_owned()).collect();
        without_home(&entries)
    };
    assert_eq!(said(&[]), None);
    let why = "skipped: this session has no home directory to resolve ~/ against";
    let one = format!("agents.global_dirs entry ~/a was {why}");
    assert_eq!(said(&["~/a"]), Some(one));
    let two = format!("agents.global_dirs entries ~/a and ~/b were {why}");
    assert_eq!(said(&["~/a", "~/b"]), Some(two));
}
