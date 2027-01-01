use servo_agent_plugin_sdk::HostContext;

use super::*;

async fn has(host: HostContext, config: &str) -> Result<(usize, usize, usize)> {
    let mut registry = Registry::new(ID);
    let config = PluginConfig::new(serde_json::from_str(config).unwrap()).with_host(host);
    plugin().register(&mut registry, &config).await?;
    let made = registry.into_contributions();
    Ok((
        made.commands().len(),
        made.opening_texts().len(),
        made.hooks().len(),
    ))
}

#[tokio::test]
async fn it_works_in_a_plain_folder_and_not_in_a_refused_project() {
    let nothing = "{}";
    let host = || {
        HostContext::default()
            .with_project("/work/shop", false)
            .with_servo_home("/home/me/.servo")
    };
    assert_eq!(has(host(), nothing).await.unwrap(), (1, 1, 3));
    let refused = host().with_refused_project();
    assert_eq!(has(refused, nothing).await.unwrap(), (0, 0, 0));
    assert_eq!(
        has(HostContext::default(), nothing).await.unwrap(),
        (0, 0, 0)
    );
    assert!(has(host(), r#"{"approve": "model"}"#).await.is_ok());
    assert!(has(host(), r#"{"approve": "all"}"#).await.is_err());
    assert_eq!(
        has(host(), r#"{"remind": false}"#).await.unwrap(),
        (1, 1, 1)
    );
}
