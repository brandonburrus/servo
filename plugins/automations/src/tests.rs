use std::sync::Arc;

use serde_json::json;
use servo_agent_plugin_sdk::PluginConfig;

use super::*;
use crate::desk::tests::FakeHost;

fn limit(settings: serde_json::Value) -> std::result::Result<u64, String> {
    let config = PluginConfig::new(settings.as_object().expect("an object").clone());
    let made = automations(&config, Arc::new(FakeHost::default()));
    made.map(|made| made.desk.day_cost_micros)
        .map_err(|error| error.to_string())
}

#[test]
fn the_limit_of_all_of_them_is_in_the_settings() {
    assert_eq!(limit(json!({})), Ok(25_000_000));
    assert_eq!(limit(json!({ "day_cost": 2.5 })), Ok(2_500_000));
    for wrong in [json!(0), json!("5"), json!(-1)] {
        let refused = limit(json!({ "day_cost": wrong })).unwrap_err();
        assert!(refused.contains("automations.day_cost"), "{refused}");
    }
    assert!(limit(json!({ "daily": 1 })).is_err());
}

#[tokio::test]
async fn it_adds_its_commands_for_the_model_and_one_for_the_owner() {
    let plugin = plugin(Arc::new(FakeHost::default()));
    let mut registry = Registry::new(PLUGIN_ID);
    let config = PluginConfig::default();
    let registered = plugin.register(&mut registry, &config);
    registered.await.expect("registered");
    let made = registry.into_contributions();
    let commands = made.commands().iter();
    let commands = commands.map(|made| (made.spec().name.as_str(), made.automation_only()));
    let commands: Vec<_> = commands.collect();
    assert_eq!(commands, [("automation", false), ("notify", true)]);
    assert_eq!(made.slash_commands().len(), 1);
}

#[tokio::test]
async fn without_a_home_a_session_starts_with_none_of_them() {
    let host = FakeHost {
        homeless: true,
        ..FakeHost::default()
    };
    let plugin = plugin(Arc::new(host));
    let mut registry = Registry::new(PLUGIN_ID);
    let config = PluginConfig::default();
    let registered = plugin.register(&mut registry, &config);
    registered.await.expect("registered");
    assert!(registry.into_contributions().commands().is_empty());
}
