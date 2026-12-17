//! The platform boundary the secret store sits on.
//!
//! Production talks to the OS keychain through `keyring-core`; tests use an
//! in-memory backend, and real-binary e2e builds can opt into a file-backed
//! backend compiled only under the `fixtures` feature. There is no production
//! plaintext fallback.

#[cfg(any(test, feature = "fixtures"))]
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
#[cfg(any(test, feature = "fixtures"))]
use std::sync::Mutex;

use keyring_core::{CredentialStore, Entry, Error as KeyringError, Result as KeyringResult};
use servo_agent_sdk::{Error, Result};

/// The keychain service every Servo entry uses.
pub(crate) const SERVICE: &str = "servo-agent";

/// How a backend failed, in Servo's two-line error shape. No value is part of it.
pub(crate) fn map_keyring_error(error: KeyringError) -> Error {
    match error {
        KeyringError::NoEntry => Error::Secret {
            problem: "the requested secret is not in the OS keychain".to_owned(),
            hint: "store it with `servo secret set <name>`".to_owned(),
        },
        KeyringError::NoStorageAccess(_) => Error::Secret {
            problem: "the OS keychain is locked or access was not allowed".to_owned(),
            hint: "unlock your login keychain (or allow access when prompted) and try again"
                .to_owned(),
        },
        KeyringError::PlatformFailure(_) | KeyringError::BadStoreFormat(_) => Error::Secret {
            problem: "the OS keychain could not complete the operation".to_owned(),
            hint: "check that the OS keychain is available and unlocked, then try again".to_owned(),
        },
        KeyringError::BadEncoding(_) => Error::Secret {
            problem: "the keychain entry is not UTF-8 text".to_owned(),
            hint: "remove it with `servo secret rm <name>` and store it again".to_owned(),
        },
        KeyringError::BadDataFormat(..) => Error::Secret {
            problem: "the keychain entry has an unexpected data format".to_owned(),
            hint: "remove it with `servo secret rm <name>` and store it again".to_owned(),
        },
        KeyringError::TooLong(attribute, limit) => Error::Secret {
            problem: format!(
                "the secret is too long for the OS keychain ({attribute} limit {limit})"
            ),
            hint: "use a shorter secret name or value".to_owned(),
        },
        KeyringError::Invalid(attribute, _) => Error::Secret {
            problem: format!("the OS keychain rejected the secret ({attribute} is invalid)"),
            hint: "check the secret name and value".to_owned(),
        },
        KeyringError::Ambiguous(_) => Error::Secret {
            problem: "more than one keychain entry matches this secret".to_owned(),
            hint: "remove duplicate entries for service `servo-agent` in your OS keychain"
                .to_owned(),
        },
        KeyringError::NoDefaultStore => Error::Secret {
            problem: "no keychain store is configured in this build".to_owned(),
            hint: "use a build with a platform keychain backend".to_owned(),
        },
        KeyringError::NotSupportedByStore(_) => Error::Secret {
            problem: "the OS keychain store does not support this operation".to_owned(),
            hint: "check that a persistent Secret Service provider is running".to_owned(),
        },
        _ => Error::Secret {
            problem: "the OS keychain operation failed".to_owned(),
            hint: "check that the OS keychain is available and unlocked, then try again".to_owned(),
        },
    }
}

/// The narrow storage contract the [`crate::KeychainStore`] needs.
pub(crate) trait SecretBackend: Send + Sync + fmt::Debug {
    /// The backend's value for `account`, or `None` when no entry exists.
    fn get(&self, account: &str) -> KeyringResult<Option<String>>;
    /// Store or replace `value` under `account`.
    fn set(&self, account: &str, value: &str) -> KeyringResult<()>;
    /// Remove `account`, reporting whether an entry existed.
    fn remove(&self, account: &str) -> KeyringResult<bool>;
}

/// The production backend: one entry per `(service, account)` in the OS keychain.
pub(crate) struct OsBackend {
    store: Arc<CredentialStore>,
}

impl fmt::Debug for OsBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsBackend")
            .field("vendor", &self.store.vendor())
            .finish()
    }
}

impl OsBackend {
    /// Open the platform's persistent keychain store.
    pub(crate) fn open() -> Result<Self> {
        #[cfg(target_os = "macos")]
        let store = apple_native_keyring_store::keychain::Store::new()
            .map(|store| store as Arc<CredentialStore>);
        #[cfg(target_os = "windows")]
        let store =
            windows_native_keyring_store::Store::new().map(|store| store as Arc<CredentialStore>);
        #[cfg(target_os = "linux")]
        let store = zbus_secret_service_keyring_store::Store::new()
            .map(|store| store as Arc<CredentialStore>);
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let store: KeyringResult<Arc<CredentialStore>> = Err(KeyringError::NoDefaultStore);

        store.map(|store| Self { store }).map_err(map_keyring_error)
    }

    fn entry(&self, account: &str) -> KeyringResult<Entry> {
        Entry::new_in_store(&self.store, SERVICE, account)
    }
}

impl SecretBackend for OsBackend {
    fn get(&self, account: &str) -> KeyringResult<Option<String>> {
        match self.entry(account)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn set(&self, account: &str, value: &str) -> KeyringResult<()> {
        self.entry(account)?.set_password(value)
    }

    fn remove(&self, account: &str) -> KeyringResult<bool> {
        match self.entry(account)?.delete_credential() {
            Ok(()) => Ok(true),
            Err(KeyringError::NoEntry) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// An in-memory backend for unit and fixture-memory tests.
#[cfg(any(test, feature = "fixtures"))]
#[derive(Debug, Default)]
pub(crate) struct MemoryBackend {
    entries: Mutex<BTreeMap<String, String>>,
}

#[cfg(any(test, feature = "fixtures"))]
impl MemoryBackend {
    pub(crate) fn new() -> Self {
        Self::default()
    }
}

#[cfg(any(test, feature = "fixtures"))]
impl SecretBackend for MemoryBackend {
    fn get(&self, account: &str) -> KeyringResult<Option<String>> {
        Ok(self
            .entries
            .lock()
            .expect("memory backend lock")
            .get(account)
            .cloned())
    }

    fn set(&self, account: &str, value: &str) -> KeyringResult<()> {
        self.entries
            .lock()
            .expect("memory backend lock")
            .insert(account.to_owned(), value.to_owned());
        Ok(())
    }

    fn remove(&self, account: &str) -> KeyringResult<bool> {
        Ok(self
            .entries
            .lock()
            .expect("memory backend lock")
            .remove(account)
            .is_some())
    }
}

/// A backend that always reports denied access, for fallback tests.
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct DeniedBackend;

#[cfg(test)]
impl SecretBackend for DeniedBackend {
    fn get(&self, _account: &str) -> KeyringResult<Option<String>> {
        Err(KeyringError::NoStorageAccess(Box::new(
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
        )))
    }

    fn set(&self, _account: &str, _value: &str) -> KeyringResult<()> {
        Err(KeyringError::NoStorageAccess(Box::new(
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
        )))
    }

    fn remove(&self, _account: &str) -> KeyringResult<bool> {
        Err(KeyringError::NoStorageAccess(Box::new(
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
        )))
    }
}

#[cfg(feature = "fixtures")]
pub(crate) use fixture_backend::FixtureBackend;

#[cfg(feature = "fixtures")]
mod fixture_backend {
    use std::path::PathBuf;

    use keyring_core::Error as KeyringError;

    use super::SecretBackend;

    /// A test-only file-backed backend for real-binary e2e scenarios. It is
    /// compiled only with the `fixtures` feature and constructed only through
    /// the explicit `fixture_plugin` entry point, never by production.
    #[derive(Debug)]
    pub(crate) struct FixtureBackend {
        path: PathBuf,
    }

    impl FixtureBackend {
        pub(crate) fn new(path: PathBuf) -> Self {
            Self { path }
        }

        fn load(&self) -> keyring_core::Result<BTreeMap<String, String>> {
            match std::fs::read_to_string(&self.path) {
                Ok(text) => serde_json::from_str(&text)
                    .map_err(|error| KeyringError::PlatformFailure(Box::new(error))),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
                Err(error) => Err(KeyringError::PlatformFailure(Box::new(error))),
            }
        }

        fn save(&self, entries: &BTreeMap<String, String>) -> keyring_core::Result<()> {
            let body = serde_json::to_string(entries)
                .map_err(|error| KeyringError::PlatformFailure(Box::new(error)))?;
            if let Some(parent) = self.path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| KeyringError::PlatformFailure(Box::new(error)))?;
            }
            std::fs::write(&self.path, body)
                .map_err(|error| KeyringError::PlatformFailure(Box::new(error)))
        }
    }

    use std::collections::BTreeMap;

    impl SecretBackend for FixtureBackend {
        fn get(&self, account: &str) -> keyring_core::Result<Option<String>> {
            Ok(self.load()?.get(account).cloned())
        }

        fn set(&self, account: &str, value: &str) -> keyring_core::Result<()> {
            let mut entries = self.load()?;
            entries.insert(account.to_owned(), value.to_owned());
            self.save(&entries)
        }

        fn remove(&self, account: &str) -> keyring_core::Result<bool> {
            let mut entries = self.load()?;
            let existed = entries.remove(account).is_some();
            if existed {
                self.save(&entries)?;
            }
            Ok(existed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyring_errors_map_without_leaking_inner_text() {
        let error = map_keyring_error(KeyringError::NoStorageAccess(Box::new(
            std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "sensitive inner detail",
            ),
        )));
        let message = error.to_string();
        assert!(message.contains("locked"), "{message}");
        assert!(!message.contains("sensitive inner detail"), "{message}");
    }

    #[test]
    fn no_entry_maps_to_a_missing_secret_hint() {
        let error = map_keyring_error(KeyringError::NoEntry);
        match error {
            Error::Secret { problem, hint } => {
                assert!(problem.contains("not in the OS keychain"), "{problem}");
                assert!(hint.contains("servo secret set"), "{hint}");
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn opening_secret_service_inside_a_tokio_runtime_does_not_panic() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let outcome = runtime.block_on(async { OsBackend::open().map(drop) });
        match outcome {
            Ok(()) => {}
            Err(Error::Secret { problem, hint }) => {
                assert!(!problem.is_empty(), "a failure names what happened");
                assert!(!hint.is_empty(), "a failure says how to fix it");
            }
            Err(other) => panic!("a keychain failure must be a two-line secret error: {other}"),
        }
    }
}
