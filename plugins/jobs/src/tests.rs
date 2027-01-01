use servo_agent_plugin_sdk::{Contributions, HookPoint};

use super::*;

fn registered(settings: serde_json::Value) -> Result<Contributions> {
    let serde_json::Value::Object(map) = settings else {
        panic!("settings are an object");
    };
    let mut registry = Registry::new(ID);
    futures::FutureExt::now_or_never(plugin().register(&mut registry, &PluginConfig::new(map)))
        .expect("registration waits on nothing")?;
    Ok(registry.into_contributions())
}

#[test]
fn manifest_names_the_plugin_and_asks_for_a_longer_hook_timeout() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "jobs");
    assert!(Manifest::is_valid_id(&manifest.id));
    assert_eq!(manifest.hook_timeout_s, Some(30));
}

#[test]
fn registers_one_model_command_one_slash_command_and_lifecycle_hooks() {
    let contributions = registered(serde_json::json!({})).expect("registers");
    let commands: Vec<String> = contributions
        .commands()
        .iter()
        .map(|registered| registered.spec().name.clone())
        .collect();
    assert_eq!(commands, ["job"]);
    let slash: Vec<&str> = contributions
        .slash_commands()
        .iter()
        .map(|registered| registered.item().name())
        .collect();
    assert_eq!(slash, ["jobs"]);
    let mut points: Vec<HookPoint> = contributions
        .hooks()
        .iter()
        .map(|registered| registered.point())
        .collect();
    points.sort_by_key(|point| point.as_str());
    let mut expected = vec![
        HookPoint::SessionEnd,
        HookPoint::SessionStart,
        HookPoint::ToolAfter,
    ];
    expected.sort_by_key(|point| point.as_str());
    assert_eq!(points, expected);
}

#[test]
fn bad_settings_refuse_registration() {
    assert!(registered(serde_json::json!({"max_log_bytes": "big"})).is_err());
}
