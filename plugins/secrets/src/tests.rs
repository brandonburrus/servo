use std::sync::Arc;
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::{OwnerNeed, Plugin, PluginConfig, Registry, SecretValue};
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
    // Registering the production plugin opens nothing: the keychain waits for
    // the first read or write.
    let mut registry = Registry::new("secrets");
    futures::FutureExt::now_or_never(plugin().register(&mut registry, &PluginConfig::default()))
        .expect("registration waits on nothing")
        .expect("register");
    let contributions = registry.into_contributions();
    assert_eq!(
        contributions
            .service::<dyn SecretStore>()
            .unwrap()
            .item()
            .id(),
        "keychain"
    );
    assert!(contributions.service::<dyn Redactor>().is_some());
    assert_eq!(contributions.hooks().len(), 4);
    assert_eq!(contributions.statuses().len(), 1);
    assert_eq!(contributions.statuses()[0].item().id(), "keychain");
    let points: Vec<servo_agent_plugin_sdk::HookPoint> = contributions
        .hooks()
        .iter()
        .map(servo_agent_plugin_sdk::RegisteredHook::point)
        .collect();
    assert!(points.contains(&servo_agent_plugin_sdk::HookPoint::SessionStart));
    assert!(points.contains(&servo_agent_plugin_sdk::HookPoint::UserMessage));
    assert!(points.contains(&servo_agent_plugin_sdk::HookPoint::ModelRequest));
    assert!(points.contains(&servo_agent_plugin_sdk::HookPoint::ToolAfter));
}

#[test]
fn settings_are_rejected() {
    let mut settings = serde_json::Map::new();
    settings.insert("unknown".to_owned(), serde_json::Value::Bool(true));
    let mut registry = Registry::new("secrets");
    let result = futures::FutureExt::now_or_never(
        plugin().register(&mut registry, &PluginConfig::new(settings)),
    )
    .expect("registration waits on nothing");
    assert!(result.is_err());
    assert!(
        registry
            .into_contributions()
            .service::<dyn SecretStore>()
            .is_none()
    );
}

#[cfg(feature = "fixtures")]
#[test]
fn the_memory_fixture_store_round_trips_and_indexes_at_the_given_path() {
    let dir = tempdir().expect("tempdir");
    let index = dir.path().join("index.json");
    let mut registry = Registry::new("secrets");
    futures::FutureExt::now_or_never(
        fixture_memory_plugin(&index).register(&mut registry, &PluginConfig::default()),
    )
    .expect("registration waits on nothing")
    .expect("register");
    let contributions = registry.into_contributions();
    let store = contributions.service::<dyn SecretStore>().unwrap().item();

    store
        .set("mcp/github", &SecretValue::new("ghp-memory-value"))
        .expect("set");
    assert_eq!(
        store.get("mcp/github").expect("get"),
        Some(SecretValue::new("ghp-memory-value"))
    );
    let text = std::fs::read_to_string(&index).expect("index");
    assert!(text.contains("mcp/github"), "{text}");
    assert!(!text.contains("ghp-memory-value"), "{text}");
}

#[cfg(feature = "fixtures")]
#[test]
fn the_file_fixture_choice_writes_to_the_given_file() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("keychain.json");
    let backend = Backend::Fixture(path.clone()).open().expect("open");
    backend.set("servo-agent/a", "file-value").expect("set");
    let text = std::fs::read_to_string(&path).expect("fixture file");
    assert!(text.contains("file-value"), "{text}");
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

#[test]
fn the_keychain_status_reports_only_while_a_read_waits_for_the_user() {
    let waits = Waits::default();
    let status = KeychainStatus(waits.clone());
    assert_eq!(status.id(), "keychain");
    assert_eq!(status.status(), None, "an idle keychain says nothing");

    let waiting = waits.begin();
    assert_eq!(
        status.status().as_deref(),
        Some("Waiting for you to unlock the keychain")
    );
    drop(waiting);
    assert_eq!(
        status.status(),
        None,
        "the wait clears when the keychain answers"
    );
}

/// Most reads answer at once, and nobody has to come and unlock anything for those.
#[test]
fn the_keychain_needs_its_owner_only_once_a_read_has_waited_a_while() {
    let waits = Waits::default();
    let status = KeychainStatus(waits.clone());
    assert_eq!(status.needs_owner(), None, "nothing is being read");

    let quick = waits.begin();
    assert_eq!(status.needs_owner(), None, "it has only just begun");
    let a_while_ago = Instant::now()
        .checked_sub(Duration::from_secs(2))
        .expect("the machine has been up for longer");
    let locked = waits.begin_at(a_while_ago);
    assert_eq!(status.needs_owner(), Some(OwnerNeed::Keychain));

    drop(locked);
    assert_eq!(status.needs_owner(), None, "the quick read alone");
    drop(quick);
    assert_eq!(status.status(), None);
}

/// A session loads plugins of its own, and any surface has to hear of its reads.
#[test]
fn the_registered_status_follows_every_store_of_the_process() {
    let mut registry = Registry::new("secrets");
    futures::FutureExt::now_or_never(plugin().register(&mut registry, &PluginConfig::default()))
        .expect("registration waits on nothing")
        .expect("register");
    let contributions = registry.into_contributions();
    let status = &contributions.statuses()[0].item();
    let waits = store::process_waits();
    let locked = waits.begin_at(
        Instant::now()
            .checked_sub(Duration::from_secs(3))
            .expect("up"),
    );
    assert_eq!(status.needs_owner(), Some(OwnerNeed::Keychain));
    drop(locked);
    assert_eq!(status.needs_owner(), None);
}
