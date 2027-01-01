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
mod waits;

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    Manifest, OwnerNeed, Plugin, PluginConfig, Redactor, Registry, Result, SecretStore,
    StatusContribution,
};

use backend::OsBackend;
use redact::{PatternRedactor, RedactionHook};
use store::KeychainStore;
use waits::Waits;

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

/// Run `ending`, the end of whatever read secrets in this process, and give up every read
/// that waits for the keychain meanwhile: nobody is left who needs it, and whoever has the
/// keychain can keep it for hours. A secret that is stored or removed is seen through.
pub fn give_up_reads_during<T>(ending: impl FnOnce() -> T) -> T {
    store::process_waits().give_up_during(ending)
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
struct KeychainStatus(Waits);

impl StatusContribution for KeychainStatus {
    fn id(&self) -> &'static str {
        "keychain"
    }

    fn status(&self) -> Option<String> {
        self.0
            .any()
            .then(|| "Waiting for you to unlock the keychain".to_owned())
    }

    fn needs_owner(&self) -> Option<OwnerNeed> {
        self.0.locked().then_some(OwnerNeed::Keychain)
    }
}

#[async_trait::async_trait]
impl Plugin for Secrets {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "secrets",
            env!("CARGO_PKG_VERSION"),
            "Keeps keys in your keychain and out of the transcript.",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;

        let backend = self.backend.clone();
        let store = Arc::new(KeychainStore::lazy_with_waiting(
            move || backend.open(),
            self.index_path.clone(),
            store::process_waits(),
        ));
        let secret_store: Arc<dyn SecretStore> = Arc::clone(&store) as Arc<dyn SecretStore>;
        registry.service::<dyn SecretStore>(secret_store);
        registry.service::<dyn Redactor>(Arc::new(PatternRedactor::new()));
        registry.status(Arc::new(KeychainStatus(store::process_waits())));

        let hook = Arc::new(RedactionHook::new(Arc::clone(&store)));
        registry.hook_session_start(hook.clone());
        registry.hook_user_message(hook.clone());
        registry.hook_model_request(hook.clone());
        registry.hook_tool_after(hook);
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({ "type": "object", "additionalProperties": false }))
    }
}

#[cfg(test)]
mod tests;
