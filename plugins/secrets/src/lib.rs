//! Keychain-backed secret storage and redaction for Servo.
//!
//! The plugin contributes one [`SecretStore`] (the OS keychain) and one
//! [`Redactor`] plus the hooks that scrub secrets from user input, model
//! requests, and bash output. Disabling the plugin removes all of it: no
//! keychain access, no provider secret resolution, no `servo secret`, and no
//! redaction hooks.

mod backend;
mod redact;
mod store;

use std::sync::Arc;

use servo_agent_sdk::{HookPoint, Manifest, Plugin, PluginConfig, Registry, Result, SecretStore};

use backend::OsBackend;
use redact::{PatternRedactor, RedactionHook};
use store::KeychainStore;

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Secrets)
}

fn open_backend() -> Result<Arc<dyn backend::SecretBackend>> {
    #[cfg(feature = "fixtures")]
    if let Some(path) =
        std::env::var_os("SERVO_SECRETS_TEST_BACKEND").filter(|path| !path.is_empty())
    {
        return Ok(Arc::new(backend::FixtureBackend::new(
            std::path::PathBuf::from(path),
        )));
    }
    Ok(Arc::new(OsBackend::open()?))
}

#[derive(Clone, Copy, Debug, Default)]
struct Secrets;

impl Plugin for Secrets {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "secrets",
            env!("CARGO_PKG_VERSION"),
            "OS keychain secret storage and redaction for provider credentials and command output",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;

        let store = Arc::new(KeychainStore::lazy(open_backend, None));
        let secret_store: Arc<dyn SecretStore> = Arc::clone(&store) as Arc<dyn SecretStore>;
        registry.secret_store(secret_store);
        registry.redactor(Arc::new(PatternRedactor::new()));

        for point in [
            HookPoint::SessionStart,
            HookPoint::UserMessage,
            HookPoint::ModelRequest,
            HookPoint::ToolAfter,
        ] {
            registry.hook(Arc::new(RedactionHook::new(Arc::clone(&store), point)));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
        let manifest = Secrets.manifest();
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
        let points: Vec<HookPoint> = contributions
            .hooks()
            .iter()
            .map(|hook| hook.hook().point())
            .collect();
        assert!(points.contains(&HookPoint::SessionStart));
        assert!(points.contains(&HookPoint::UserMessage));
        assert!(points.contains(&HookPoint::ModelRequest));
        assert!(points.contains(&HookPoint::ToolAfter));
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
        for point in [
            HookPoint::SessionStart,
            HookPoint::UserMessage,
            HookPoint::ModelRequest,
            HookPoint::ToolAfter,
        ] {
            registry.hook(Arc::new(RedactionHook::new(Arc::clone(&store), point)));
        }
        Ok(())
    }
}
