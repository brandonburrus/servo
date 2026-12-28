//! Holds the published config schema to the code, and to configs Servo loads.
//!
//! `docs/public/config.json` is what `getservo.dev/config.json` serves, and
//! `cli/src/config/schema.json` is the same for the binary, which `/config` lists the
//! settings from; `task docs:config` rewrites both.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;

const USER: &str = include_str!("config_schema_tests/user.json");
const PROJECT: &str = include_str!("config_schema_tests/project.json");

fn published_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/public/config.json")
}

/// The copy within this crate, because a published crate holds nothing outside it.
fn embedded_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/config/schema.json")
}

fn published() -> Value {
    let text = std::fs::read_to_string(published_path()).expect("the published schema");
    serde_json::from_str(&text).expect("JSON")
}

fn generated() -> String {
    let schema = servo_agent_core::config_json_schema(&builtins());
    let mut text = serde_json::to_string_pretty(&schema).expect("serializes");
    text.push('\n');
    text
}

/// Why `schema` refuses `config`, or `None` when it takes it. Compiling checks the
/// schema against the draft it names.
fn refusal(schema: &Value, config: &Value) -> Option<String> {
    let mut schemas = boon::Schemas::new();
    let mut compiler = boon::Compiler::new();
    compiler
        .add_resource("config.json", schema.clone())
        .expect("a resource");
    let compiled = compiler
        .compile("config.json", &mut schemas)
        .expect("a valid schema");
    schemas
        .validate(config, compiled)
        .err()
        .map(|error| error.to_string())
}

fn accepts(config: &Value) -> bool {
    refusal(&published(), config).is_none()
}

fn parsed(text: &str) -> Value {
    serde_json::from_str(text).expect("JSON")
}

/// `config` with `value` at `path`, a number naming an array index.
fn with(mut config: Value, path: &str, value: Value) -> Value {
    let mut slot = &mut config;
    for segment in path.split('/') {
        slot = match segment.parse::<usize>() {
            Ok(index) => &mut slot[index],
            Err(_) => slot
                .as_object_mut()
                .unwrap_or_else(|| panic!("{path} passes through a value that is no object"))
                .entry(segment)
                .or_insert_with(|| json!({})),
        };
    }
    *slot = value;
    config
}

#[test]
fn the_published_config_schema_is_what_the_code_gives() {
    let fresh = generated();
    if std::env::var_os("UPDATE_CONFIG_DOCS").is_some() {
        std::fs::write(published_path(), &fresh).expect("write the schema");
        std::fs::write(embedded_path(), fresh).expect("write the schema");
        return;
    }
    let published = std::fs::read_to_string(published_path()).expect("the published schema");
    let stale = published
        .lines()
        .zip(fresh.lines())
        .find(|(old, new)| old != new);
    assert!(
        published == fresh,
        "docs/public/config.json is stale; run `task docs:config`. First difference: {stale:#?}"
    );
    let embedded = std::fs::read_to_string(embedded_path()).expect("the embedded schema");
    assert!(
        embedded == fresh,
        "cli/src/config/schema.json is stale; run `task docs:config`"
    );
}

/// A plugin that states no schema takes any key, so a typo in its block would pass.
#[test]
fn every_builtin_states_a_schema_of_a_closed_block() {
    for plugin in builtins() {
        let id = plugin.manifest().id;
        let schema = plugin
            .config_schema()
            .unwrap_or_else(|| panic!("`{id}` states no config schema"));
        assert_eq!(schema["type"], "object", "{id}");
        assert_eq!(schema["additionalProperties"], json!(false), "{id}");
    }
}

/// The two samples are loaded as a session loads them, so what the schema is held
/// to is config Servo takes.
#[test]
fn the_sample_user_and_project_configs_load_and_pass_the_schema() {
    let dir = tempfile::tempdir().expect("temp dir");
    for (path, text) in [
        ("home/config.json", USER),
        (".servo.json", PROJECT),
        (".git/HEAD", ""),
    ] {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }
    let home = dir.path().join("servo-home");
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("SERVO_HOME", home.to_str().expect("utf8"))
        .with_env("HOME", dir.path().to_str().expect("utf8"))
        .with_env("OPENAI_API_KEY", "sk-test");
    let store = servo_agent_core::TrustStore::for_env(&sources.env).expect("store");
    let content = servo_agent_core::ProjectContent::resolve(dir.path()).expect("content");
    store.grant(&content).expect("grant");

    servo_agent_core::load(&sources, None).expect("the session loader takes them");
    load_validated(&sources, true).expect("every plugin takes them");

    let schema = published();
    for text in [USER, PROJECT] {
        assert_eq!(refusal(&schema, &parsed(text)), None);
    }
}

/// Every block a plugin of this build has works under `experimental`, beside settings
/// that only another build knows.
#[test]
fn the_plugins_say_what_this_build_takes_under_experimental() {
    let mut block = parsed(USER);
    block
        .as_object_mut()
        .expect("a block")
        .remove("experimental");
    let known = json!({ "experimental": block });
    let unknown = with(known.clone(), "experimental/jobs/new", json!(1));
    let unknown = with(unknown, "experimental/new_plugin/key", json!(1));
    let unknown = with(unknown, "experimental/providers/new/api", json!("new_api"));
    for (config, ignored) in [
        (known, &[][..]),
        (
            unknown,
            &[
                "experimental.jobs.new",
                "experimental.new_plugin",
                "experimental.providers.new",
            ][..],
        ),
    ] {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.json");
        std::fs::write(&path, config.to_string()).expect("write");
        let mut sources = Sources::new(dir.path())
            .with_user_config(path)
            .with_env("HOME", dir.path().to_str().expect("utf8"))
            .with_plugins_check(takes);

        let (setup, _) = load_validated(&sources, false).expect("every plugin takes it");
        assert_eq!(setup.plugins["jobs"]["max_log_bytes"], 1_048_576);
        let diagnosis = servo_agent_core::diagnose_config(&mut sources);
        assert_eq!(diagnosis.layers[0].ignored_keys, ignored);
    }
}

/// Each sample holds a block for every plugin that reads one, so a plugin added
/// without settings in them is noticed.
#[test]
fn the_sample_user_config_names_every_builtin_that_is_a_block_of_its_own() {
    let user = parsed(USER);
    for plugin in builtins() {
        let id = plugin.manifest().id;
        if !REQUIRED.contains(&&*id) {
            assert!(user.get(&*id).is_some(), "add `{id}` to the sample");
        }
    }
}

#[test]
fn a_misspelled_key_is_flagged_in_every_known_block() {
    for block in [
        "model",
        "providers/openai",
        "providers/openai/capabilities",
        "providers/openai/capabilities/reasoning",
        "providers/openai/pricing",
        "providers/openai/caching",
        "providers/openai/models/gpt-5",
        "providers/openai/models/gpt-5/request",
        "providers/openai/models/gpt-5/request/response_format/json_schema",
        "budgets",
        "bash",
        "sandbox",
        "sandbox/network",
        "tui",
        "telemetry",
        "telemetry/otlp",
        "logging",
        "update",
        "session",
        "trust",
        "permissions",
        "permissions/approval",
        "secrets",
        "context",
        "compaction",
        "worktree",
        "checkpoints",
        "jobs",
        "btw",
        "commands",
        "context_files",
        "context_files/rule_files",
        "skills",
        "agents",
        "agents/limits",
        "github",
        "mcp",
        "mcp/servers/local",
        "mcp/servers/local/env/TOKEN",
        "mcp/servers/remote",
        "mcp/servers/remote/oauth",
        "budgeting",
        "budgeting/limits",
        "hooks",
        "automations",
        "hooks/handlers/0",
        "hooks/handlers/1/headers/X-Token",
    ] {
        let typo = with(parsed(USER), &format!("{block}/zz_typo"), json!(1));
        assert!(!accepts(&typo), "a typo in {block} is not flagged");
    }
}

#[test]
fn a_wrong_value_is_flagged() {
    for (path, value) in [
        ("model", json!("openai/gpt-5")),
        ("providers/openai/caching/mode", json!("marker")),
        ("providers/openai/capabilities/reasoning/echo", json!(true)),
        ("providers/openai/capabilities/parts/0", json!("video")),
        (
            "providers/openai/models/gpt-5/request/tool_choice",
            json!("any"),
        ),
        ("providers/openai/pricing", json!({ "input_per_mtok": 1 })),
        ("bash/default_timeout_s", json!("120")),
        ("sandbox/network/mode", json!("on")),
        ("compaction/strategy", json!("full")),
        ("compaction/auto_threshold_percent", json!(101)),
        ("checkpoints/max_history", json!(0)),
        ("budgeting/limits/cost", json!(0)),
        ("jobs/max_log_bytes", json!(-1)),
        ("agents/max_depth", json!(256)),
        ("agents/max_running", json!(0)),
        ("agents/limits/turns", json!(3)),
        ("agents/limits/cost", json!(0)),
        ("agents/models/small", json!(["openai/gpt-5-mini"])),
        ("mcp/servers/local", json!({ "args": [] })),
        ("mcp/servers/remote/type", json!("ws")),
        ("hooks/handlers/0/event", json!("tool_befor")),
        ("plugins", json!({})),
    ] {
        let wrong = with(parsed(USER), path, value.clone());
        assert!(!accepts(&wrong), "{path} = {value} is not flagged");
    }
}

/// External plugins add top-level blocks the published schema cannot know.
#[test]
fn a_plugin_this_build_does_not_ship_is_taken() {
    let config = with(parsed(USER), "weather/city", json!("Oslo"));
    assert_eq!(refusal(&published(), &config), None);
    assert!(!accepts(&with(parsed(USER), "weather", json!(3))));
    assert!(!accepts(&with(
        parsed(USER),
        "weather/disabled",
        json!("no")
    )));
}
