use serde_json::{Value, json};
use servo_agent_plugin_sdk::{Contributions, HostContext};

use super::*;

async fn registered(settings: Value) -> Result<Contributions> {
    let Value::Object(settings) = settings else {
        panic!("an object");
    };
    let config = PluginConfig::new(settings).with_host(HostContext::new());
    let mut registry = Registry::new(ID);
    plugin().register(&mut registry, &config).await?;
    Ok(registry.into_contributions())
}

#[tokio::test]
async fn it_adds_the_commands_and_withholds_the_variables_of_its_keys() {
    let added = registered(json!({"tavily": {"api_key_env": "MY_TAVILY"}})).await;
    let added = added.expect("registered");
    let names = added.commands().iter().map(|command| {
        assert!(command.command().honors_read_only());
        command.command().spec().name
    });
    assert_eq!(names.collect::<Vec<_>>(), ["search", "fetch"]);
    assert_eq!(added.secret_env(), ["MY_TAVILY"]);
    assert!(registered(json!({"strategy": "bing"})).await.is_err());
}

#[test]
fn a_project_decides_none_of_it() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "search");
    assert_eq!(manifest.narrow.len(), 6);
}
