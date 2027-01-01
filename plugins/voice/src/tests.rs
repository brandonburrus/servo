use servo_agent_plugin_sdk::Contributions;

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
fn it_adds_a_source_of_text_a_command_and_the_status_of_its_model() {
    let contributions = registered(serde_json::json!({})).expect("registers");
    assert_eq!(
        contributions
            .service::<dyn servo_agent_plugin_sdk::Dictation>()
            .unwrap()
            .item()
            .id(),
        "voice"
    );
    let command = contributions.slash_commands()[0].item();
    assert_eq!(command.name(), "voice");
    assert!(command.is_for_surface());
    assert_eq!(contributions.statuses()[0].item().id(), "model");
    assert!(contributions.commands().is_empty(), "nothing for the agent");
    assert!(contributions.hooks().is_empty());
}

#[test]
fn every_setting_is_the_persons_alone() {
    let keys: Vec<_> = NARROW.iter().map(|rule| rule.key.as_ref()).collect();
    assert_eq!(keys, ["language", "record", "max_recording_s"]);
    assert!(Manifest::is_valid_id(&plugin().manifest().id));
}

#[test]
fn a_setting_it_never_asked_for_stops_it_registering() {
    assert!(registered(serde_json::json!({ "typo": true })).is_err());
}
