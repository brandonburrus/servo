use super::*;
use serde_json::json;
use servo_agent_plugin_sdk::{Contributions, HostContext};
use std::path::Path;

async fn registered(settings: serde_json::Value, host: HostContext) -> Result<Contributions> {
    let serde_json::Value::Object(settings) = settings else {
        panic!("settings are an object");
    };
    let config = PluginConfig::new(settings).with_host(host);
    let mut registry = Registry::new(ID);
    plugin().register(&mut registry, &config).await?;
    Ok(registry.into_contributions())
}

fn trusted(folder: &Path) -> HostContext {
    HostContext::new()
        .with_cwd(folder)
        .with_project(folder, true)
}

/// A clone that nobody trusts yet does not get to say where the owner's login is used.
#[tokio::test]
async fn it_does_nothing_in_a_project_that_is_not_trusted() {
    let folder = tempfile::tempdir().expect("a folder");
    let repo = json!({"repo": "acme/api"});
    let untrusted = trusted(folder.path()).with_project(folder.path(), false);
    for host in [untrusted, HostContext::new()] {
        let registry = registered(repo.clone(), host).await.expect("it registers");
        assert!(registry.name_sources().is_empty());
    }
    let registry = registered(repo, trusted(folder.path()))
        .await
        .expect("it registers");
    assert_eq!(registry.name_sources().len(), 1);
}

#[tokio::test]
async fn a_wrong_setting_is_refused_by_name() {
    let folder = tempfile::tempdir().expect("a folder");
    for (settings, named) in [
        (
            json!({"repo": "https://github.com/acme/api"}),
            "github.repo",
        ),
        (json!({"repo": 7}), "github.repo"),
        (json!({"include_body": "yes"}), "github.include_body"),
        (json!({"limit": 3}), "limit"),
    ] {
        let refused = registered(settings, trusted(folder.path())).await;
        let Err(refused) = refused else {
            panic!("{named} is taken");
        };
        let refused = refused.to_string();
        assert!(refused.contains(named), "{refused}");
    }
}

#[test]
fn the_manifest_says_whose_each_setting_is() {
    let manifest = plugin().manifest();
    assert_eq!(manifest.id, "github");
    let rules: Vec<_> = manifest
        .narrow
        .iter()
        .map(|rule| (rule.key.as_ref(), rule.check))
        .collect();
    use servo_agent_plugin_sdk::NarrowCheck::{ProjectOnly, UserOnly};
    assert_eq!(rules, [("repo", ProjectOnly), ("include_body", UserOnly)]);
}
