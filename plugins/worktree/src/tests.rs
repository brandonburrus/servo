use servo_agent_plugin_sdk::{Contributions, HookPoint, NarrowRule};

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
fn the_manifest_names_the_worktree_entry() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "worktree");
    assert!(Manifest::is_valid_id(&manifest.id));
}

#[test]
fn it_adds_the_two_slash_commands_and_nothing_the_model_can_run() {
    let contributions = registered(serde_json::json!({"auto": true})).expect("registers");
    let slash: Vec<&str> = contributions
        .slash_commands()
        .iter()
        .map(|registered| registered.item().name())
        .collect();
    assert_eq!(slash, ["worktree", "branch"]);
    let statuses: Vec<&str> = contributions
        .statuses()
        .iter()
        .map(|registered| registered.item().id())
        .collect();
    assert_eq!(statuses, ["activity"]);
    assert!(contributions.commands().is_empty());
    // What `/diff` compares, the hook that takes its files away with the session, the one
    // that says what a take changed, and those that keep the files of each turn.
    let sources: Vec<&str> = contributions
        .change_sources()
        .iter()
        .map(|registered| registered.item().id())
        .collect();
    assert_eq!(sources, ["commits"]);
    let points = |contributions: &Contributions| -> Vec<HookPoint> {
        let hooks = contributions.hooks().iter();
        hooks.map(|hook| hook.point()).collect()
    };
    assert_eq!(
        points(&contributions),
        [
            HookPoint::SessionEnd,
            HookPoint::UserMessage,
            HookPoint::TurnEnd,
            HookPoint::TurnStart,
            HookPoint::ToolBefore,
            HookPoint::ToolAfter
        ]
    );
    let none = registered(serde_json::json!({"snapshots": 0})).unwrap();
    assert_eq!(
        points(&none),
        [HookPoint::SessionEnd, HookPoint::UserMessage]
    );
}

#[test]
fn settings_it_does_not_have_stop_the_registration() {
    let error = registered(serde_json::json!({"root": "relative"})).unwrap_err();
    assert!(error.to_string().contains("worktree.root"), "{error}");
    assert!(registered(serde_json::json!({"unknown": 1})).is_err());
}

#[test]
fn where_worktrees_go_and_how_many_snapshots_are_kept_are_the_owners_to_say() {
    let manifest = super::plugin().manifest();
    assert_eq!(
        manifest.narrow[..],
        [
            NarrowRule::user_only("root"),
            NarrowRule::user_only("snapshots")
        ]
    );
}
