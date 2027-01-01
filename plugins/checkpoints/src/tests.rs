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
fn the_manifest_names_the_plugin_and_asks_for_a_longer_hook_timeout() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "checkpoints");
    assert!(Manifest::is_valid_id(&manifest.id));
    assert_eq!(manifest.hook_timeout_s, Some(30));
    assert_eq!(manifest.extras.len(), 1);
    assert_eq!(manifest.extras[0].name, "checkpoints");
}

#[test]
fn only_the_owner_says_how_much_history_is_kept() {
    let manifest = plugin().manifest();
    assert_eq!(
        *manifest.narrow,
        [
            NarrowRule::user_only("max_history"),
            NarrowRule::user_only("max_file_size")
        ]
    );
}

#[test]
fn it_adds_undo_and_one_hook_at_each_point_it_watches_and_no_model_command() {
    let contributions = registered(serde_json::json!({})).expect("registers");
    let slash: Vec<&str> = contributions
        .slash_commands()
        .iter()
        .map(|registered| registered.item().name())
        .collect();
    assert_eq!(slash, ["undo"]);
    assert!(
        contributions.commands().is_empty(),
        "the model gets no command"
    );

    let mut points: Vec<HookPoint> = contributions
        .hooks()
        .iter()
        .map(|registered| registered.point())
        .collect();
    points.sort_by_key(|point| point.as_str());
    let mut expected = vec![
        HookPoint::SessionEnd,
        HookPoint::ToolAfter,
        HookPoint::ToolBefore,
        HookPoint::TurnStart,
        HookPoint::TurnEnd,
        HookPoint::UserMessage,
    ];
    expected.sort_by_key(|point| point.as_str());
    assert_eq!(points, expected);
}

#[test]
fn a_setting_it_does_not_have_stops_the_registration() {
    let error = registered(serde_json::json!({"unknown": 1})).unwrap_err();
    assert!(error.to_string().contains("max_history"), "{error}");
}

#[test]
fn a_history_out_of_range_stops_the_registration_naming_the_key() {
    for bad in [0, 1001] {
        let error = registered(serde_json::json!({"max_history": bad})).unwrap_err();
        assert!(
            error.to_string().contains("checkpoints.max_history"),
            "{error}"
        );
    }
    assert!(registered(serde_json::json!({"max_history": 7})).is_ok());
}
