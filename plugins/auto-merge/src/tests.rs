use super::*;
use servo_agent_plugin_sdk::Contributions;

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
fn it_adds_a_command_for_the_owner_one_for_the_model_and_a_line() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "auto_merge");
    assert!(Manifest::is_valid_id(&manifest.id));
    let added = registered(serde_json::json!({ "merge": "auto" })).expect("registers");
    assert_eq!(added.slash_commands().len(), 1);
    assert_eq!(added.commands().len(), 1);
    assert_eq!(added.prompt_adornments().len(), 1);
    assert_eq!(added.hooks().len(), 5);
    assert_eq!(added.child_hooks().len(), 2);
}

#[test]
fn a_setting_it_does_not_have_stops_it() {
    assert!(registered(serde_json::json!({ "auto": true })).is_err());
}
