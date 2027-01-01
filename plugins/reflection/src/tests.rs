use servo_agent_plugin_sdk::{Contributions, HostContext};

use super::*;

async fn registered(settings: Value, host: HostContext) -> Result<Contributions> {
    let Value::Object(map) = settings else {
        panic!("settings are an object");
    };
    let config = PluginConfig::new(map).with_host(host);
    let mut registry = Registry::new(ID);
    plugin().register(&mut registry, &config).await?;
    Ok(registry.into_contributions())
}

fn host() -> HostContext {
    HostContext::new()
        .with_servo_home("/home/me/.servo")
        .with_project("/work/shop", true)
}

#[test]
fn it_says_that_it_reads_sessions_and_only_the_owner_sets_it() {
    let manifest = plugin().manifest();
    assert!(manifest.reads_sessions && Manifest::is_valid_id(&manifest.id));
    assert_eq!(manifest.narrow.len(), 6);
}

#[tokio::test]
async fn nothing_runs_by_itself_until_it_is_on() {
    // Only what a review needs, which the owner starts.
    let off = registered(json!({}), host()).await.unwrap();
    assert_eq!((off.slash_commands().len(), off.hooks().len()), (1, 1));
    let on = registered(json!({ "auto": true }), host()).await.unwrap();
    assert_eq!((on.slash_commands().len(), on.hooks().len()), (1, 3));
    assert!(on.child_hooks().is_empty());
}

#[tokio::test]
async fn without_a_place_for_it_there_is_nothing() {
    let nowhere = registered(json!({ "auto": true }), HostContext::new())
        .await
        .unwrap();
    assert!(nowhere.slash_commands().is_empty() && nowhere.hooks().is_empty());
    assert!(registered(json!({ "changes": [] }), host()).await.is_err());
}

#[test]
fn a_line_is_cut_and_an_amount_is_short() {
    assert_eq!(line(" a\n b\u{7} ", 80).lines().count(), 1);
    assert_eq!(line("abcdef", 4), "abc\u{2026}");
    let amounts = [0, 1, 9_999, 10_000, 1_250_000].map(dollars);
    let shown = [
        "$0.00",
        "less than $0.01",
        "less than $0.01",
        "$0.01",
        "$1.25",
    ];
    assert_eq!(amounts, shown);
}
