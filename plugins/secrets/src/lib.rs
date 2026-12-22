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

use servo_agent_sdk::{
    HookPoint, Manifest, Plugin, PluginConfig, Registry, Result, SecretStore, StatusContribution,
};

use backend::OsBackend;
use redact::{PatternRedactor, RedactionHook};
use store::KeychainStore;

/// The plugin handle for the composition root.
///
/// Always opens the OS keychain, even when the `fixtures` feature is compiled in
/// through Cargo feature unification.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Secrets {
        backend: Backend::Os,
        index_path: None,
    })
}

/// The plugin handle backed by a plaintext JSON file for real-binary E2E tests.
///
/// Production code calls [`plugin`] and never reads an environment variable to
/// choose a backend.
#[cfg(feature = "fixtures")]
#[must_use]
pub fn fixture_plugin(path: impl Into<std::path::PathBuf>) -> Arc<dyn Plugin> {
    Arc::new(Secrets {
        backend: Backend::Fixture(path.into()),
        index_path: None,
    })
}

/// The plugin handle backed by an in-memory store and an explicit index path.
///
/// CLI unit tests use this so no test opens the real OS keychain or reads the
/// developer's real secrets index.
#[cfg(feature = "fixtures")]
#[must_use]
pub fn fixture_memory_plugin(index_path: impl Into<std::path::PathBuf>) -> Arc<dyn Plugin> {
    Arc::new(Secrets {
        backend: Backend::Memory(Arc::new(backend::MemoryBackend::new())),
        index_path: Some(index_path.into()),
    })
}

#[derive(Clone, Debug)]
enum Backend {
    Os,
    #[cfg(feature = "fixtures")]
    Fixture(std::path::PathBuf),
    #[cfg(feature = "fixtures")]
    Memory(Arc<backend::MemoryBackend>),
}

impl Backend {
    fn open(&self) -> Result<Arc<dyn backend::SecretBackend>> {
        match self {
            Self::Os => Ok(Arc::new(OsBackend::open()?)),
            #[cfg(feature = "fixtures")]
            Self::Fixture(path) => Ok(Arc::new(backend::FixtureBackend::new(path.clone()))),
            #[cfg(feature = "fixtures")]
            Self::Memory(backend) => Ok(Arc::clone(backend) as Arc<dyn backend::SecretBackend>),
        }
    }
}

#[derive(Clone, Debug)]
struct Secrets {
    backend: Backend,
    index_path: Option<std::path::PathBuf>,
}

/// Announces that a keychain read is blocked on the person unlocking it.
struct KeychainStatus;

impl StatusContribution for KeychainStatus {
    fn id(&self) -> &'static str {
        "keychain"
    }

    fn status(&self) -> Option<String> {
        (store::process_waiting().load(std::sync::atomic::Ordering::Acquire) > 0)
            .then(|| "Waiting for OS Keychain...".to_owned())
    }
}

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

        let backend = self.backend.clone();
        let store = Arc::new(KeychainStore::lazy_with_waiting(
            move || backend.open(),
            self.index_path.clone(),
            store::process_waiting(),
        ));
        let secret_store: Arc<dyn SecretStore> = Arc::clone(&store) as Arc<dyn SecretStore>;
        registry.secret_store(secret_store);
        registry.redactor(Arc::new(PatternRedactor::new()));
        registry.status(Arc::new(KeychainStatus));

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
        assert_eq!(contributions.statuses().len(), 1);
        assert_eq!(contributions.statuses()[0].status().id(), "keychain");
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

    #[test]
    fn the_keychain_status_reports_only_while_a_read_waits_for_the_user() {
        let status = KeychainStatus;
        let waiting = store::process_waiting();
        assert_eq!(status.id(), "keychain");
        assert_eq!(status.status(), None, "an idle keychain says nothing");

        waiting.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        assert_eq!(
            status.status().as_deref(),
            Some("Waiting for OS Keychain...")
        );
        waiting.fetch_sub(1, std::sync::atomic::Ordering::Release);
        assert_eq!(
            status.status(),
            None,
            "the wait clears when the keychain answers"
        );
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
        registry.status(Arc::new(KeychainStatus));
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
