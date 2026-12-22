use servo_agent_sdk::Contributions;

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
fn the_manifest_names_the_btw_entry_and_says_what_it_is_for() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "btw");
    assert_eq!(
        manifest.description,
        "Side questions: /btw asks the model about the conversation without adding to it"
    );
    assert!(Manifest::is_valid_id(&manifest.id));
}

#[test]
fn it_adds_one_slash_command_and_nothing_else() {
    let contributions = registered(serde_json::json!({})).expect("registers");

    let slash: Vec<&str> = contributions
        .slash_commands()
        .iter()
        .map(|registered| registered.item().name())
        .collect();
    assert_eq!(slash, ["btw"]);
    assert!(contributions.hooks().is_empty());
    assert!(contributions.commands().is_empty());
    assert!(contributions.context_policies().is_empty());
}

#[test]
fn a_setting_it_never_asked_for_stops_it_registering() {
    for bad in [
        serde_json::json!({"typo": true}),
        serde_json::json!({"auto": true}),
    ] {
        assert!(registered(bad.clone()).is_err(), "{bad}");
    }
}
