use servo_agent_plugin_sdk::{Contributions, HookPoint, PluginConfig};

use super::*;

fn registered(settings: serde_json::Value) -> Result<Contributions> {
    let mut registry = Registry::new("context");
    let serde_json::Value::Object(map) = settings else {
        panic!("settings are an object");
    };
    futures::FutureExt::now_or_never(plugin().register(&mut registry, &PluginConfig::new(map)))
        .expect("registration waits on nothing")?;
    Ok(registry.into_contributions())
}

#[test]
fn the_plugin_installs_the_command_the_policy_and_its_hooks() {
    let contributions = registered(serde_json::json!({})).expect("registers");

    let names: Vec<&str> = contributions
        .commands()
        .iter()
        .map(|registered| registered.spec().name.as_str())
        .collect();
    assert_eq!(names, ["context"]);
    let policies: Vec<&str> = contributions
        .context_policies()
        .iter()
        .map(|registered| registered.item().id())
        .collect();
    assert_eq!(policies, ["core.edits"]);
    let points: Vec<HookPoint> = contributions
        .hooks()
        .iter()
        .map(|registered| registered.point())
        .collect();
    assert_eq!(points, [HookPoint::ModelResponse, HookPoint::ToolAfter]);
}

#[test]
fn a_setting_the_plugin_does_not_have_is_refused_rather_than_ignored() {
    let refused = registered(serde_json::json!({"window": 5})).unwrap_err();
    assert!(refused.to_string().contains("window"), "{refused}");
}

#[test]
fn the_manifest_names_the_plugin_by_the_key_its_config_uses() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "context");
    assert!(Manifest::is_valid_id(&manifest.id));
}
