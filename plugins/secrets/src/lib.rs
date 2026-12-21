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
        let store = Arc::new(KeychainStore::lazy(
            move || backend.open(),
            self.index_path.clone(),
        ));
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
mod tests;
