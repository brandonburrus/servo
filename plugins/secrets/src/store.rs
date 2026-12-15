//! The keychain-backed [`SecretStore`].
//!
//! Values live only in the OS keychain. The one file this module writes is an
//! index of logical names and when each was last written, so `list` works on
//! platforms without keychain enumeration; it is mode 0600 and atomically
//! replaced. An entry deleted outside Servo stays in the index until the next
//! `list` reconciles it against the keychain.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use servo_agent_sdk::{Error, Result, SecretEntry, SecretStore, SecretValue};

use crate::backend::{SERVICE, SecretBackend, map_keyring_error};

/// The prefix every keychain account carries.
pub(crate) const PREFIX: &str = "servo-agent/";

/// The file name of the name-and-update-time index in the Servo home directory.
pub(crate) const INDEX_FILE: &str = "secrets-index.json";

/// `raw` with exactly one `servo-agent/` prefix removed, or an error when it is
/// not a usable logical name.
///
/// Logical names are the canonical form everywhere outside the keychain:
/// `provider/openai`, `mcp/github`, and so on.
pub(crate) fn normalize_name(raw: &str) -> Result<String> {
    let stripped = raw.strip_prefix(PREFIX).unwrap_or(raw);
    if stripped.is_empty()
        || stripped.len() > 200
        || stripped.starts_with(PREFIX)
        || stripped.starts_with('/')
        || stripped.ends_with('/')
        || stripped.contains("//")
        || !stripped
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | '/'))
    {
        return Err(Error::Secret {
            problem: "the secret name is not valid".to_owned(),
            hint: "use 1-200 characters from letters, digits, `.`, `_`, `/`, and `-`; the \
                   leading `servo-agent/` is optional"
                .to_owned(),
        });
    }
    Ok(stripped.to_owned())
}

/// The keychain account for an already-normalized logical name.
pub(crate) fn account_for(logical: &str) -> String {
    format!("{PREFIX}{logical}")
}

fn validate_value(value: &SecretValue) -> Result<()> {
    let text = value.expose_secret();
    if text.is_empty() {
        return Err(Error::Secret {
            problem: "the secret value is empty".to_owned(),
            hint: "provide the value on standard input".to_owned(),
        });
    }
    if text.chars().any(char::is_control) {
        return Err(Error::Secret {
            problem: "the secret value contains a control character".to_owned(),
            hint: "store plain text without newlines or control characters".to_owned(),
        });
    }
    Ok(())
}

/// The Servo home directory the names index lives in.
pub(crate) fn default_index_path() -> Result<PathBuf> {
    if let Some(home) = std::env::var_os("SERVO_HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(home).join(INDEX_FILE));
    }
    if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(home).join(".servo").join(INDEX_FILE));
    }
    Err(Error::Secret {
        problem: "the Servo home directory is not set".to_owned(),
        hint: "set SERVO_HOME or HOME so the secret names index has a place to live".to_owned(),
    })
}

type BackendFactory = Box<dyn Fn() -> Result<Arc<dyn SecretBackend>> + Send + Sync>;

/// Logical name to the RFC 3339 timestamp of its last write. A legacy index is
/// a plain name array, which reads as names with no recorded write time.
type Index = BTreeMap<String, Option<String>>;

fn now_rfc3339() -> String {
    format!(
        "{}",
        jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%S%.3fZ")
    )
}

pub(crate) struct KeychainStore {
    backend: OnceLock<Arc<dyn SecretBackend>>,
    backend_factory: BackendFactory,
    /// `None` resolves [`default_index_path`] on first use, so registering the
    /// plugin never touches the filesystem or the keychain.
    index_path: Option<PathBuf>,
}

impl fmt::Debug for KeychainStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeychainStore")
            .field("service", &SERVICE)
            .field("index", &self.index_path)
            .field("opened", &self.backend.get().is_some())
            .finish()
    }
}

impl KeychainStore {
    #[cfg(test)]
    pub(crate) fn new(backend: Arc<dyn SecretBackend>, index_path: PathBuf) -> Self {
        Self {
            backend: OnceLock::from(backend),
            backend_factory: Box::new(|| {
                Err(Error::Invalid(
                    "the eager secret backend is already set".to_owned(),
                ))
            }),
            index_path: Some(index_path),
        }
    }

    pub(crate) fn lazy(
        factory: impl Fn() -> Result<Arc<dyn SecretBackend>> + Send + Sync + 'static,
        index_path: Option<PathBuf>,
    ) -> Self {
        Self {
            backend: OnceLock::new(),
            backend_factory: Box::new(factory),
            index_path,
        }
    }

    fn backend(&self) -> Result<Arc<dyn SecretBackend>> {
        if let Some(backend) = self.backend.get() {
            return Ok(Arc::clone(backend));
        }
        let backend = (self.backend_factory)()?;
        let chosen = self.backend.get_or_init(|| Arc::clone(&backend));
        Ok(Arc::clone(chosen))
    }

    fn index_path(&self) -> Result<PathBuf> {
        match &self.index_path {
            Some(path) => Ok(path.clone()),
            None => default_index_path(),
        }
    }

    fn get_inner(&self, logical: &str) -> Result<Option<SecretValue>> {
        let account = account_for(logical);
        self.backend()?
            .get(&account)
            .map(|value| value.map(SecretValue::new))
            .map_err(map_keyring_error)
    }

    fn read_index(&self) -> Result<Index> {
        let index_path = self.index_path()?;
        let text = match fs::read_to_string(&index_path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Index::new());
            }
            Err(error) => {
                return Err(self.index_error_at(&index_path, "could not be read", &error));
            }
        };
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|error| self.index_error_at(&index_path, "is not valid JSON", &error))?;
        let mut index = Index::new();
        match value {
            serde_json::Value::Array(items) => {
                for item in items {
                    let Some(name) = item.as_str() else {
                        return Err(self.index_error_at(
                            &index_path,
                            "is not a valid secret index",
                            &"expected a JSON array of names or an object of names and timestamps",
                        ));
                    };
                    if let Ok(logical) = normalize_name(name) {
                        index.insert(logical, None);
                    }
                }
            }
            serde_json::Value::Object(map) => {
                for (name, updated) in map {
                    let updated = match updated {
                        serde_json::Value::Null => None,
                        serde_json::Value::String(text)
                            if text.parse::<jiff::Timestamp>().is_ok() =>
                        {
                            Some(text)
                        }
                        _ => {
                            return Err(self.index_error_at(
                                &index_path,
                                "is not a valid secret index",
                                &"expected each update time to be an RFC 3339 timestamp or null",
                            ));
                        }
                    };
                    if let Ok(logical) = normalize_name(&name) {
                        index.insert(logical, updated);
                    }
                }
            }
            _ => {
                return Err(self.index_error_at(
                    &index_path,
                    "is not a valid secret index",
                    &"expected a JSON array of names or an object of names and timestamps",
                ));
            }
        }
        Ok(index)
    }

    fn write_index(&self, index: &Index) -> Result<()> {
        let index_path = self.index_path()?;
        if let Some(parent) = index_path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                self.index_error_at(&index_path, "directory could not be created", &error)
            })?;
        }
        let body = serde_json::to_string(index)
            .map_err(|error| self.index_error_at(&index_path, "could not be serialized", &error))?;
        let temp = index_path.with_extension(format!("tmp-{}", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp)
            .map_err(|error| self.index_error_at(&index_path, "could not be written", &error))?;
        file.write_all(body.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|error| self.index_error_at(&index_path, "could not be written", &error))?;
        fs::rename(&temp, &index_path)
            .map_err(|error| self.index_error_at(&index_path, "could not be replaced", &error))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&index_path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    fn index_error_at(&self, index_path: &Path, action: &str, error: &impl fmt::Display) -> Error {
        Error::Secret {
            problem: format!(
                "the secret names index at {} {action}",
                index_path.display()
            ),
            hint: format!(
                "check that the directory is writable ({error}); the keychain values are unaffected"
            ),
        }
    }

    /// The stored values, for exact-match redaction. A read failure degrades to
    /// an empty list so redaction still runs with format detection.
    pub(crate) fn known_values(&self) -> Vec<String> {
        let Ok(entries) = self.list() else {
            return Vec::new();
        };
        let mut values = Vec::new();
        for entry in entries {
            if let Ok(Some(value)) = self.get_inner(&entry.name) {
                values.push(value.expose_secret().to_owned());
            }
        }
        values
    }
}

impl SecretStore for KeychainStore {
    fn id(&self) -> &'static str {
        "keychain"
    }

    fn get(&self, name: &str) -> Result<Option<SecretValue>> {
        let logical = normalize_name(name)?;
        self.get_inner(&logical)
    }

    fn set(&self, name: &str, value: &SecretValue) -> Result<()> {
        let logical = normalize_name(name)?;
        validate_value(value)?;
        self.backend()?
            .set(&account_for(&logical), value.expose_secret())
            .map_err(map_keyring_error)?;
        let mut index = self.read_index()?;
        index.insert(logical, Some(now_rfc3339()));
        self.write_index(&index)?;
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<bool> {
        let logical = normalize_name(name)?;
        let existed = self
            .backend()?
            .remove(&account_for(&logical))
            .map_err(map_keyring_error)?;
        let mut index = self.read_index()?;
        if index.remove(&logical).is_some() {
            self.write_index(&index)?;
        }
        Ok(existed)
    }

    fn list(&self) -> Result<Vec<SecretEntry>> {
        let index = self.read_index()?;
        let mut kept = Index::new();
        for (name, updated_at) in &index {
            if self
                .backend()?
                .get(&account_for(name))
                .map_err(map_keyring_error)?
                .is_some()
            {
                kept.insert(name.clone(), updated_at.clone());
            }
        }
        if kept != index {
            self.write_index(&kept)?;
        }
        Ok(kept
            .into_iter()
            .map(|(name, updated_at)| SecretEntry { name, updated_at })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use servo_agent_sdk::SecretValue;
    use tempfile::tempdir;

    use super::*;
    use crate::backend::MemoryBackend;

    fn store() -> (tempfile::TempDir, KeychainStore) {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("secrets-index.json");
        let store = KeychainStore::new(Arc::new(MemoryBackend::new()), path);
        (dir, store)
    }

    fn names(store: &KeychainStore) -> Vec<String> {
        store
            .list()
            .unwrap()
            .into_iter()
            .map(|entry| entry.name)
            .collect()
    }

    #[test]
    fn names_are_normalized_with_one_prefix() {
        assert_eq!(
            normalize_name("provider/openai").unwrap(),
            "provider/openai"
        );
        assert_eq!(
            normalize_name("servo-agent/provider/openai").unwrap(),
            "provider/openai"
        );
        assert!(normalize_name("servo-agent/servo-agent/provider/openai").is_err());
        assert!(normalize_name("").is_err());
        assert!(normalize_name("has\nnewline").is_err());
        assert!(normalize_name("has space").is_err());
        assert!(normalize_name(&"a".repeat(201)).is_err());
        let error = normalize_name("sk-live-secret value").unwrap_err();
        assert!(!error.to_string().contains("sk-live-secret"), "{error}");
        assert_eq!(
            account_for("provider/openai"),
            "servo-agent/provider/openai"
        );
    }

    #[test]
    fn set_get_remove_and_list_round_trip() {
        let (_dir, store) = store();
        assert_eq!(store.get("provider/openai").unwrap(), None);
        store
            .set("provider/openai", &SecretValue::new("sk-secret-value"))
            .unwrap();
        assert_eq!(
            store.get("servo-agent/provider/openai").unwrap(),
            Some(SecretValue::new("sk-secret-value"))
        );
        assert_eq!(names(&store), vec!["provider/openai".to_owned()]);
        assert!(store.remove("provider/openai").unwrap());
        assert!(!store.remove("provider/openai").unwrap());
        assert_eq!(store.get("provider/openai").unwrap(), None);
        assert!(names(&store).is_empty());
    }

    #[test]
    fn list_reports_when_each_secret_was_last_written() {
        let (_dir, store) = store();
        store
            .set("provider/openai", &SecretValue::new("sk-secret-value"))
            .unwrap();
        let entries = store.list().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "provider/openai");
        let updated = entries[0].updated_at.as_deref().expect("timestamp");
        assert!(updated.parse::<jiff::Timestamp>().is_ok(), "{updated}");
    }

    #[test]
    fn overwriting_a_secret_updates_its_timestamp() {
        let (_dir, store) = store();
        store
            .set("provider/openai", &SecretValue::new("one"))
            .unwrap();
        let mut index = store.read_index().unwrap();
        index.insert(
            "provider/openai".to_owned(),
            Some("2020-01-01T00:00:00.000Z".to_owned()),
        );
        store.write_index(&index).unwrap();

        store
            .set("provider/openai", &SecretValue::new("two"))
            .unwrap();
        let entries = store.list().unwrap();
        let updated = entries[0].updated_at.as_deref().expect("timestamp");
        assert_ne!(updated, "2020-01-01T00:00:00.000Z");
        let old = "2020-01-01T00:00:00.000Z"
            .parse::<jiff::Timestamp>()
            .unwrap();
        assert!(updated.parse::<jiff::Timestamp>().unwrap() > old);
    }

    #[test]
    fn a_legacy_name_array_reads_as_unrecorded_update_times() {
        let (dir, store) = store();
        store
            .set("provider/openai", &SecretValue::new("sk-secret-value"))
            .unwrap();
        fs::write(
            dir.path().join("secrets-index.json"),
            r#"["provider/openai"]"#,
        )
        .unwrap();
        let entries = store.list().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "provider/openai");
        assert_eq!(entries[0].updated_at, None);

        store
            .set("provider/anthropic", &SecretValue::new("two"))
            .unwrap();
        let entries = store.list().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "provider/anthropic");
        assert!(entries[0].updated_at.is_some());
        assert_eq!(entries[1].name, "provider/openai");
        assert_eq!(entries[1].updated_at, None);
    }

    #[test]
    fn an_index_with_an_unreadable_update_time_is_rejected() {
        let (dir, store) = store();
        fs::write(
            dir.path().join("secrets-index.json"),
            r#"{"provider/openai":"yesterday"}"#,
        )
        .unwrap();
        let error = store.list().unwrap_err().to_string();
        assert!(error.contains("not a valid secret index"), "{error}");
    }

    #[test]
    fn list_prunes_an_entry_deleted_outside_the_store() {
        let (_dir, store) = store();
        store.set("a", &SecretValue::new("one")).unwrap();
        store.set("b", &SecretValue::new("two")).unwrap();
        store.backend().unwrap().remove("servo-agent/b").unwrap();
        assert_eq!(names(&store), vec!["a".to_owned()]);
        assert_eq!(store.read_index().unwrap().len(), 1);
    }

    #[test]
    fn values_are_validated_without_echoing_them() {
        let (_dir, store) = store();
        let error = store
            .set("provider/openai", &SecretValue::new("TOPSECRET\nVALUE"))
            .expect_err("control characters are rejected");
        let message = error.to_string();
        assert!(message.contains("control character"), "{message}");
        assert!(!message.contains("TOPSECRET"), "{message}");
        assert!(store.set("provider/openai", &SecretValue::new("")).is_err());
    }

    #[test]
    fn index_never_contains_values() {
        let (dir, store) = store();
        store
            .set(
                "provider/openai",
                &SecretValue::new("sk-index-must-not-hold-me"),
            )
            .unwrap();
        let text = fs::read_to_string(dir.path().join("secrets-index.json")).unwrap();
        assert!(text.contains("\"provider/openai\":\""));
        assert!(!text.contains("sk-index-must-not-hold-me"));
    }
}
