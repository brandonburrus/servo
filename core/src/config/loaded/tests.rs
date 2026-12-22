use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use super::*;
use crate::config::{ModelCatalog, load, load_prompt_config, load_sandbox_config, load_tui_config};

fn write_config(dir: &Path, value: &Value) {
    fs::write(dir.join("config.json"), value.to_string()).expect("write the config");
}

fn user_config(model: &str) -> Value {
    json!({
        "model": {"default": format!("openai/{model}")},
        "providers": {"openai": {"base_url": "https://configured.example/v1", "api_key_env": "K"}},
        "bash": {"default_timeout_s": 7},
        "tui": {"bash_verbosity": "output"}
    })
}

fn workspace(config: &Value) -> (tempfile::TempDir, Sources) {
    let dir = tempfile::tempdir().expect("temp dir");
    write_config(dir.path(), config);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("config.json"))
        .with_env("SERVO_HOME", &dir.path().to_string_lossy())
        .with_env("K", "sk-test");
    (dir, sources)
}

fn cache_window(home: &Path, window: u64) {
    let text = json!({"openai": {"models": {"first": {"limit": {"context": window}}}}});
    ModelCatalog::from_catalog(&text.to_string(), 1)
        .expect("a catalog")
        .save(&ModelCatalog::cache_path(home))
        .expect("save the cache");
}

fn window_of(config: &Config) -> Option<u64> {
    config.reasoning_profile(&config.model).context_window
}

#[test]
fn every_view_says_what_its_own_loader_says() {
    let (_dir, sources) = workspace(&user_config("first"));
    let loaded = LoadedConfig::read(&sources).expect("reads");

    let config = loaded.config(None).expect("a model");
    let alone = load(&sources, None).expect("loads");
    assert_eq!(config.model, alone.model);
    assert_eq!(config.endpoint, alone.endpoint);
    assert_eq!(config.bash, alone.bash);
    assert_eq!(
        loaded.prompt_setup(),
        load_prompt_config(&sources).expect("loads")
    );
    assert_eq!(
        loaded.sandbox_setup().sandbox,
        load_sandbox_config(&sources).expect("loads").sandbox
    );
    assert_eq!(loaded.tui(), load_tui_config(&sources).expect("loads"));
}

#[test]
fn a_file_that_does_not_load_fails_the_read() {
    let (_dir, sources) = workspace(&json!({"nonsense": true}));
    assert!(LoadedConfig::read(&sources).is_err());
}

#[test]
fn a_missing_model_fails_only_the_view_that_needs_one() {
    let (_dir, sources) = workspace(&json!({}));
    let loaded = LoadedConfig::read(&sources).expect("reads");

    let error = loaded.config(None).expect_err("no model");
    assert_eq!(error.problem(), "model is not set");
    assert!(loaded.prompt_setup().pricing.is_empty());
}

/// The views are one snapshot; an edit is seen by the next read and never lost
/// to an earlier one.
#[test]
fn an_edit_is_seen_by_the_next_read_and_not_by_views_of_this_one() {
    let (dir, sources) = workspace(&user_config("first"));
    let loaded = LoadedConfig::read(&sources).expect("reads");

    write_config(dir.path(), &user_config("second"));

    assert_eq!(loaded.config(None).expect("a model").model.id, "first");
    let again = LoadedConfig::read(&sources).expect("reads");
    assert_eq!(again.config(None).expect("a model").model.id, "second");
}

#[test]
fn the_catalog_is_read_once_and_a_new_read_sees_a_refreshed_one() {
    let (dir, sources) = workspace(&user_config("first"));
    cache_window(dir.path(), 1000);
    let loaded = LoadedConfig::read(&sources).expect("reads");
    assert_eq!(
        window_of(&loaded.config(None).expect("a model")),
        Some(1000)
    );

    cache_window(dir.path(), 2000);

    assert_eq!(
        window_of(&loaded.config(None).expect("a model")),
        Some(1000)
    );
    let again = LoadedConfig::read(&sources).expect("reads");
    assert_eq!(window_of(&again.config(None).expect("a model")), Some(2000));
}

#[test]
fn a_second_selection_can_drop_the_default_endpoint_overrides() {
    let (_dir, sources) = workspace(&user_config("first"));
    let sources = sources.with_env("SERVO_BASE_URL", "https://override.example/v1");
    let loaded = LoadedConfig::read(&sources).expect("reads");
    assert_eq!(
        loaded.config(None).expect("a model").endpoint.base_url,
        "https://override.example/v1"
    );

    let without = loaded.without_default_overrides();

    assert_eq!(
        without.config(None).expect("a model").endpoint.base_url,
        "https://configured.example/v1"
    );
    assert!(!without.sources().env.contains_key("SERVO_BASE_URL"));
}

#[test]
fn its_debug_form_prints_no_environment_value() {
    let (dir, sources) = workspace(&user_config("first"));
    let shown = format!("{:?}", LoadedConfig::read(&sources).expect("reads"));

    assert!(shown.contains(&*dir.path().to_string_lossy()), "{shown}");
    assert!(!shown.contains("sk-test"), "{shown}");
}
