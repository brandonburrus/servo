use std::sync::Arc;

use servo_agent_sdk::{Plugin, PluginConfig, Registry, SecretValue};
use tempfile::tempdir;

use super::*;
use crate::backend::MemoryBackend;

fn test_store() -> (tempfile::TempDir, Arc<KeychainStore>) {
    let dir = tempdir().expect("tempdir");
    let store = Arc::new(KeychainStore::new(
        Arc::new(MemoryBackend::new()),
        dir.path().join("secrets-index.json"),
    ));
    (dir, store)
}

#[test]
fn manifest_identifies_the_secrets_plugin() {
    let manifest = Secrets {
        backend: Backend::Os,
        index_path: None,
    }
    .manifest();
    assert_eq!(manifest.id, "secrets");
    assert!(!manifest.description.is_empty());
}

#[test]
fn register_contributes_one_store_one_redactor_and_four_hooks() {
    let (_dir, store) = test_store();
    let mut registry = Registry::new("secrets");
    register_with_store(&mut registry, store).expect("register");
    let contributions = registry.into_contributions();
    assert_eq!(contributions.secret_stores().len(), 1);
    assert_eq!(contributions.redactors().len(), 1);
    assert_eq!(contributions.hooks().len(), 4);
    let points: Vec<servo_agent_sdk::HookPoint> = contributions
        .hooks()
        .iter()
        .map(servo_agent_sdk::RegisteredHook::point)
        .collect();
    assert!(points.contains(&servo_agent_sdk::HookPoint::SessionStart));
    assert!(points.contains(&servo_agent_sdk::HookPoint::UserMessage));
    assert!(points.contains(&servo_agent_sdk::HookPoint::ModelRequest));
    assert!(points.contains(&servo_agent_sdk::HookPoint::ToolAfter));
}

#[test]
fn settings_are_rejected() {
    let mut settings = serde_json::Map::new();
    settings.insert("unknown".to_owned(), serde_json::Value::Bool(true));
    let result = register_with_store_config(
        &mut Registry::new("secrets"),
        test_store().1,
        PluginConfig::new(settings),
    );
    assert!(result.is_err());
}

#[test]
fn contributed_store_round_trips() {
    let (_dir, store) = test_store();
    let secret_store: Arc<dyn SecretStore> = store;
    secret_store
        .set("provider/openai", &SecretValue::new("sk-test-value"))
        .expect("set");
    assert_eq!(
        secret_store
            .get("provider/openai")
            .expect("get")
            .expect("value")
            .expose_secret(),
        "sk-test-value"
    );
    let listed = secret_store.list().expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "provider/openai");
    assert!(listed[0].updated_at.is_some());
}

fn register_with_store(registry: &mut Registry, store: Arc<KeychainStore>) -> Result<()> {
    register_with_store_config(registry, store, PluginConfig::default())
}

fn register_with_store_config(
    registry: &mut Registry,
    store: Arc<KeychainStore>,
    config: PluginConfig,
) -> Result<()> {
    config.expect_no_settings()?;
    registry.secret_store(Arc::clone(&store) as Arc<dyn SecretStore>);
    registry.redactor(Arc::new(PatternRedactor::new()));
    let hook = Arc::new(RedactionHook::new(Arc::clone(&store)));
    registry.hook_session_start(hook.clone());
    registry.hook_user_message(hook.clone());
    registry.hook_model_request(hook.clone());
    registry.hook_tool_after(hook);
    Ok(())
}
