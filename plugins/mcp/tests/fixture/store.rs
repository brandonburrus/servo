//! A secret store that keeps its values in memory, for tests that resolve references.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::Mutex;

use servo_agent_sdk::{Error, Result, SecretEntry, SecretStore, SecretValue};

/// An in-memory [`SecretStore`] that can also be made to fail.
pub(crate) struct MemoryStore {
    values: Mutex<BTreeMap<String, String>>,
    /// The problem every read fails with, when the store is broken.
    broken: Option<&'static str>,
}

impl MemoryStore {
    pub(crate) fn new() -> Self {
        Self {
            values: Mutex::new(BTreeMap::new()),
            broken: None,
        }
    }

    /// A store holding `name`, so a reference to it resolves.
    pub(crate) fn with(self, name: &str, value: &str) -> Self {
        self.values
            .lock()
            .expect("the store is not poisoned")
            .insert(name.to_owned(), value.to_owned());
        self
    }

    /// A store whose every read fails with `problem`, as a locked keychain does.
    pub(crate) fn broken(problem: &'static str) -> Self {
        Self {
            broken: Some(problem),
            ..Self::new()
        }
    }
}

impl SecretStore for MemoryStore {
    fn id(&self) -> &str {
        "memory"
    }

    fn get(&self, name: &str) -> Result<Option<SecretValue>> {
        if let Some(problem) = self.broken {
            return Err(Error::Secret {
                problem: problem.to_owned(),
                hint: "unlock it".to_owned(),
            });
        }
        let values = self.values.lock().expect("the store is not poisoned");
        Ok(values
            .get(name)
            .map(|value| SecretValue::new(value.clone())))
    }

    fn set(&self, name: &str, value: &SecretValue) -> Result<()> {
        self.values
            .lock()
            .expect("the store is not poisoned")
            .insert(name.to_owned(), value.expose_secret().to_owned());
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<bool> {
        Ok(self
            .values
            .lock()
            .expect("the store is not poisoned")
            .remove(name)
            .is_some())
    }

    fn list(&self) -> Result<Vec<SecretEntry>> {
        Ok(self
            .values
            .lock()
            .expect("the store is not poisoned")
            .keys()
            .map(|name| SecretEntry {
                name: name.clone(),
                updated_at: None,
            })
            .collect())
    }
}
