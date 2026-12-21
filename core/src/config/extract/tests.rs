use std::path::PathBuf;

use serde_json::json;
use servo_agent_sdk::ConfigScope;

use super::*;

fn source(scope: ConfigScope, path: &str, value: Value) -> LayerSource {
    LayerSource {
        scope,
        path: PathBuf::from(path),
        value,
    }
}

#[test]
fn a_plugin_has_one_layer_per_file_that_holds_an_object_for_it_in_merge_order() {
    let layers = [
        source(
            ConfigScope::User,
            "/u/config.json",
            json!({"hello": {"a": 1}}),
        ),
        source(ConfigScope::Project, "/r/.servo.json", json!({"other": {}})),
        source(
            ConfigScope::Project,
            "/r/app/.servo.json",
            json!({"hello": {"b": 2}}),
        ),
    ];

    assert_eq!(
        plugin_layers("hello", &layers),
        json!([
            {"scope": "user", "file": "/u/config.json", "settings": {"a": 1}},
            {"scope": "project", "file": "/r/app/.servo.json", "settings": {"b": 2}},
        ])
    );
}

/// The schema refuses a plugin entry that is not an object before this runs, so
/// a file holding one cannot reach here through a load; the layer is still
/// skipped rather than reported with settings that are not a block.
#[test]
fn a_file_whose_entry_is_not_an_object_is_skipped() {
    let layers = [
        source(ConfigScope::User, "/u/config.json", json!({"hello": 5})),
        source(
            ConfigScope::Project,
            "/r/.servo.json",
            json!({"hello": "text"}),
        ),
        source(
            ConfigScope::Project,
            "/r/app/.servo.json",
            json!({"hello": {"b": 2}}),
        ),
    ];

    assert_eq!(
        plugin_layers("hello", &layers),
        json!([{"scope": "project", "file": "/r/app/.servo.json", "settings": {"b": 2}}])
    );
}

#[test]
fn a_plugin_no_file_mentions_has_an_empty_array_of_layers() {
    assert_eq!(plugin_layers("hello", &[]), json!([]));
    let layers = [source(
        ConfigScope::User,
        "/u/config.json",
        json!({"other": {}}),
    )];
    assert_eq!(plugin_layers("hello", &layers), json!([]));
}

/// A file that is not an object at all has no plugin to look up.
#[test]
fn a_file_that_is_not_an_object_contributes_nothing() {
    let layers = [source(ConfigScope::User, "/u/config.json", json!([1, 2]))];
    assert_eq!(plugin_layers("hello", &layers), json!([]));
}

#[test]
fn the_hosts_layers_replace_a_key_of_the_same_name_in_the_merged_block() {
    let merged = json!({"hello": {"$layers": "forged", "mine": 1}});
    let layers = [source(
        ConfigScope::User,
        "/u/config.json",
        json!({"hello": {"$layers": "forged", "mine": 1}}),
    )];

    let plugins = extract_plugins(&merged, &layers);

    let carried = &plugins["hello"][PLUGIN_LAYERS_KEY];
    assert_eq!(carried[0]["scope"], "user");
    assert_eq!(plugins["hello"]["mine"], 1);
}

#[test]
fn the_shared_blocks_keep_only_the_hosts_keys_and_no_layers() {
    let merged = json!({
        "tui": {"disabled": true, "theme": "dark"},
        "sandbox": {"mode": "off"},
        "hello": {"mine": 1}
    });
    let layers = [source(ConfigScope::User, "/u/config.json", merged.clone())];

    let plugins = extract_plugins(&merged, &layers);

    assert_eq!(
        plugins["tui"],
        json!({"disabled": true}).as_object().cloned().unwrap()
    );
    assert!(!plugins.contains_key("sandbox"), "no host key, no entry");
    assert!(plugins["hello"].contains_key(PLUGIN_LAYERS_KEY));
}
