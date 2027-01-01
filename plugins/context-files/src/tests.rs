use super::*;
use serde_json::{Value, json};

fn config(value: Value) -> PluginConfig {
    match value {
        Value::Object(map) => PluginConfig::new(map),
        _ => PluginConfig::default(),
    }
}

fn registered(value: Value) -> Result<servo_agent_plugin_sdk::Contributions> {
    let mut registry = Registry::new(PLUGIN_ID);
    futures::FutureExt::now_or_never(ContextFiles.register(&mut registry, &config(value)))
        .expect("registration waits on nothing")?;
    Ok(registry.into_contributions())
}

#[test]
fn the_id_is_a_valid_underscore_id() {
    assert!(Manifest::is_valid_id(PLUGIN_ID));
    assert_eq!(ContextFiles.manifest().id, PLUGIN_ID);
}

#[test]
fn defaults_load_the_seven_files_and_all_rule_directories() {
    let resolved = Config::resolve(Settings::default()).unwrap();
    assert_eq!(resolved.files, DEFAULT_FILES);
    assert_eq!(
        resolved.nested_names,
        [
            "AGENTS.md",
            "CLAUDE.md",
            "CLAUDE.local.md",
            "GEMINI.md",
            "CONTEXT.md"
        ]
    );
    assert!(resolved.read_nested);
    assert_eq!(resolved.limits, Limits::new(3500, 200));
    assert_eq!(resolved.limits.bytes, 14_000);
    assert_eq!(resolved.rule_directories, [".cursor/rules"]);
    assert_eq!(resolved.instruction_directories, [".github/instructions"]);
    assert_eq!(resolved.claude_rule_directories, [".claude/rules"]);
}

#[test]
fn a_default_registration_contributes_two_prompt_blocks_and_two_hooks() {
    let contributions = registered(json!({})).unwrap();
    let ids: Vec<&str> = contributions
        .prompts()
        .iter()
        .map(|prompt| prompt.item().id())
        .collect();
    assert_eq!(ids, ["files", "rules"]);
    assert_eq!(contributions.hooks().len(), 3);
}

#[test]
fn turning_everything_off_leaves_only_the_root_block() {
    let contributions = registered(json!({
        "read_nested": false,
        "rule_files": { "enabled": false },
        "instruction_files": { "enabled": false },
        "claude_rules": { "enabled": false },
    }))
    .unwrap();
    assert_eq!(contributions.prompts().len(), 1);
    assert!(contributions.hooks().is_empty());
}

#[test]
fn a_listed_value_replaces_the_default_and_a_partial_block_keeps_the_rest() {
    let resolved = Config::resolve(
        serde_json::from_value(json!({
            "files": ["NOTES.md", "docs/RULES.md"],
            "rule_files": { "directories": ["rules"] },
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(resolved.files, ["NOTES.md", "docs/RULES.md"]);
    assert_eq!(resolved.nested_names, ["NOTES.md"]);
    assert_eq!(resolved.rule_directories, ["rules"]);
    assert_eq!(resolved.instruction_directories, [".github/instructions"]);
}

#[test]
fn an_unknown_key_is_refused_at_every_level() {
    for bad in [
        json!({ "nested": true }),
        json!({ "rule_files": { "dirs": [] } }),
        json!({ "instruction_files": { "enable": true } }),
    ] {
        let error = registered(bad).unwrap_err().to_string();
        assert!(error.contains("plugin settings"), "{error}");
    }
}

#[test]
fn the_read_limits_are_configurable_and_must_be_positive() {
    let resolved = Config::resolve(
        serde_json::from_value(json!({
            "max_context_read_tokens": 100,
            "max_context_read_lines": 10,
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        resolved.limits,
        Limits {
            bytes: 400,
            lines: 10
        }
    );
    for bad in [
        json!({ "max_context_read_tokens": 0 }),
        json!({ "max_context_read_lines": 0 }),
    ] {
        let error = registered(bad).unwrap_err().to_string();
        assert!(error.contains("must be at least 1"), "{error}");
    }
    let error = registered(json!({ "max_context_read_tokens": -5 }))
        .unwrap_err()
        .to_string();
    assert!(error.contains("plugin settings"), "{error}");
}

#[test]
fn directory_settings_must_be_objects() {
    for bad in [
        json!({ "rule_files": [false] }),
        json!({ "instruction_files": [{ "enabled": false }] }),
        json!({ "claude_rules": false }),
    ] {
        let error = registered(bad).unwrap_err().to_string();
        assert!(error.contains("is not an object"), "{error}");
    }
}

#[test]
fn paths_that_leave_the_workspace_are_refused() {
    for bad in [
        json!({ "files": ["../outside.md"] }),
        json!({ "files": ["/etc/passwd"] }),
        json!({ "files": [""] }),
        json!({ "rule_files": { "directories": ["a/../../b"] } }),
    ] {
        let error = registered(bad).unwrap_err().to_string();
        assert!(error.contains("inside the workspace"), "{error}");
    }
}
