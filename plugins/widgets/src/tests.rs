use super::*;
use crate::testing::World;
use servo_agent_plugin_sdk::Contributions;

fn registered(settings: serde_json::Value) -> Result<Contributions> {
    let serde_json::Value::Object(map) = settings else {
        panic!("settings are an object");
    };
    let world = World::new();
    let mut registry = Registry::new(ID);
    let plugin = plugin(world.host.clone());
    futures::FutureExt::now_or_never(plugin.register(&mut registry, &PluginConfig::new(map)))
        .expect("registration waits on nothing")?;
    Ok(registry.into_contributions())
}

/// An agent has none of it.
#[test]
fn it_adds_a_command_for_the_owner_and_one_for_the_model() {
    let added = registered(serde_json::json!({})).unwrap();
    assert_eq!(added.slash_commands().len(), 1);
    assert_eq!(added.commands().len(), 1);
    assert_eq!(added.hooks().len(), 7);
    assert!(added.child_hooks().is_empty());
}

#[test]
fn a_setting_it_does_not_have_stops_it() {
    assert!(registered(serde_json::json!({ "most": 3 })).is_err());
}
