use servo_agent_sdk::{ContextEdit, Contributions, HookPoint};

use super::*;

fn registered(settings: serde_json::Value) -> Result<Contributions> {
    let serde_json::Value::Object(map) = settings else {
        panic!("settings are an object");
    };
    let mut registry = Registry::new("compaction");
    futures::FutureExt::now_or_never(plugin().register(&mut registry, &PluginConfig::new(map)))
        .expect("registration waits on nothing")?;
    Ok(registry.into_contributions())
}

#[test]
fn the_manifest_asks_for_a_long_hook_timeout_and_the_policy_declares_what_it_wraps() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "compaction");
    assert_eq!(
        manifest.priority.get(),
        0,
        "composition is explicit, not priority"
    );
    assert_eq!(manifest.hook_timeout_s, Some(120));
    assert!(Manifest::is_valid_id(&manifest.id));
}

#[test]
fn by_default_it_adds_the_policy_and_the_slash_command_and_no_hook() {
    let contributions = registered(serde_json::json!({})).expect("registers");

    let policies: Vec<&str> = contributions
        .context_policies()
        .iter()
        .map(|registered| registered.item().id())
        .collect();
    assert_eq!(policies, ["compaction"]);
    assert_eq!(
        contributions.context_policies()[0].item().wraps(),
        Some(servo_agent_sdk::EDIT_CONTEXT_POLICY_ID),
    );
    let slash: Vec<&str> = contributions
        .slash_commands()
        .iter()
        .map(|registered| registered.item().name())
        .collect();
    assert_eq!(slash, ["compact"]);
    assert!(
        contributions.hooks().is_empty(),
        "a build that never asked for auto compaction watches nothing"
    );
}

#[test]
fn turning_auto_on_adds_the_turn_start_hook() {
    let contributions = registered(serde_json::json!({"auto": true, "auto_threshold_percent": 70}))
        .expect("registers");

    let points: Vec<HookPoint> = contributions
        .hooks()
        .iter()
        .map(|registered| registered.point())
        .collect();
    assert_eq!(points, [HookPoint::TurnStart]);
}

#[test]
fn a_bad_setting_stops_the_plugin_registering() {
    for bad in [
        serde_json::json!({"auto_threshold_percent": 0}),
        serde_json::json!({"auto_threshold_percent": 101}),
        serde_json::json!({"auto": 1}),
        serde_json::json!({"typo": true}),
    ] {
        assert!(registered(bad.clone()).is_err(), "{bad}");
    }
}

/// The policy shows the model what the committed edits say, so a summary the
/// plugin committed is what replaces the older messages.
#[test]
fn the_policy_applies_the_committed_edits() {
    let snapshot = SessionSnapshot::new(
        SessionSnapshot::default().session,
        vec![
            Message::user("old question"),
            Message::assistant("old answer"),
            Message::user("new question"),
        ],
        vec![
            Some("msg_1".into()),
            Some("msg_2".into()),
            Some("msg_3".into()),
        ],
        SessionSnapshot::default().turns,
        SessionSnapshot::default().last_message_id,
        SessionSnapshot::default().warnings,
        SessionSnapshot::default().model_errors,
        SessionSnapshot::default().retries,
        SessionSnapshot::default().reaped,
        vec![ContextEdit::summarize(
            vec!["msg_1".into(), "msg_2".into()],
            "they greeted",
        )],
        SessionSnapshot::default().approvals,
        SessionSnapshot::default().questions,
    );

    let view = CompactionPolicy.view(&snapshot);

    let texts: Vec<String> = view.iter().map(Message::text).collect();
    assert_eq!(
        texts,
        ["[summary of earlier context]\nthey greeted", "new question"]
    );
    assert_eq!(CompactionPolicy.id(), "compaction");
}
