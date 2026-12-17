//! The keychain-backed [`SecretStore`].
//!
//! Values live only in the OS keychain, which is shared across the whole OS
//! user. The one file this module writes is an index of logical names and when
//! each was last written, so `list` works on platforms without keychain
//! enumeration. The index shares the keychain's user scope rather than
//! following `SERVO_HOME`: an index that moved with the home would hide
//! entries that still authenticate providers in another home. It is mode 0600,
//! atomically replaced, and every read-modify-write holds a cross-process lock.
//! An entry deleted outside Servo stays in the index until a `get` confirms it
//! is absent and prunes it, or `rm` removes it; `list` reports the index
//! without contacting the keychain.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use async_trait::async_trait;
use keyring_core::Error as KeyringError;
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

/// The user-scoped path the names index lives at.
///
/// `SERVO_HOME` deliberately does not move it: the keychain service and
/// accounts do not change with `SERVO_HOME`, so keeping the index in the same
/// user scope is what keeps listing and exact-value redaction in step with
/// authentication.
pub(crate) fn default_index_path() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").filter(|value| !value.is_empty());
    index_path_for_home(home.as_deref())
}

fn index_path_for_home(home: Option<&OsStr>) -> Result<PathBuf> {
    match home {
        Some(home) => Ok(PathBuf::from(home).join(".servo").join(INDEX_FILE)),
        None => Err(Error::Secret {
            problem: "the user home directory is not set".to_owned(),
            hint: "set HOME so the secret names index has a place to live".to_owned(),
        }),
    }
}

/// Serializes index transactions among threads in this process, while the lock
/// file serializes them across processes.
static INDEX_MUTEX: Mutex<()> = Mutex::new(());

/// Makes every temporary index filename unique within the process as well as
/// across processes.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct IndexLock {
    _file: fs::File,
    _guard: MutexGuard<'static, ()>,
}

/// Logical name to the RFC 3339 timestamp of its last write. A legacy index is
/// a plain name array, which reads as names with no recorded write time.
type Index = BTreeMap<String, Option<String>>;

fn now_rfc3339() -> String {
    format!(
        "{}",
        jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%S%.3fZ")
    )
}

pub(crate) struct StoreInner {
    backend: OnceLock<Arc<dyn SecretBackend>>,
    backend_factory: Arc<dyn Fn() -> Result<Arc<dyn SecretBackend>> + Send + Sync>,
    /// `None` resolves [`default_index_path`] on first use, so registering the
    /// plugin never touches the filesystem or the keychain.
    index_path: Option<PathBuf>,
    /// Values this process has actually resolved. Reads never enumerate the
    /// keychain; successful `get` and `set` populate the entry and a successful
    /// `remove` evicts it.
    resolved: Mutex<BTreeMap<String, String>>,
}

pub(crate) struct KeychainStore {
    inner: Arc<StoreInner>,
}

impl fmt::Debug for KeychainStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeychainStore")
            .field("service", &SERVICE)
            .field("index", &self.inner.index_path)
            .field("opened", &self.inner.backend.get().is_some())
            .finish()
    }
}

impl KeychainStore {
    #[cfg(test)]
    pub(crate) fn new(backend: Arc<dyn SecretBackend>, index_path: PathBuf) -> Self {
        Self {
            inner: Arc::new(StoreInner {
                backend: OnceLock::from(backend),
                backend_factory: Arc::new(|| {
                    Err(Error::Invalid(
                        "the secret backend is already set".to_owned(),
                    ))
                }),
                index_path: Some(index_path),
                resolved: Mutex::new(BTreeMap::new()),
            }),
        }
    }

    pub(crate) fn lazy(
        factory: impl Fn() -> Result<Arc<dyn SecretBackend>> + Send + Sync + 'static,
        index_path: Option<PathBuf>,
    ) -> Self {
        Self {
            inner: Arc::new(StoreInner {
                backend: OnceLock::new(),
                backend_factory: Arc::new(factory),
                index_path,
                resolved: Mutex::new(BTreeMap::new()),
            }),
        }
    }
}

impl std::ops::Deref for KeychainStore {
    type Target = StoreInner;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl StoreInner {
    fn remember_value(&self, logical: &str, value: &str) {
        self.resolved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(logical.to_owned(), value.to_owned());
    }

    fn forget_value(&self, logical: &str) {
        self.resolved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(logical);
    }

    fn resolved_values(&self) -> Vec<String> {
        self.resolved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .cloned()
            .collect()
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

    fn lock_index(&self) -> Result<IndexLock> {
        let guard = INDEX_MUTEX
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let index_path = self.index_path()?;
        if let Some(parent) = index_path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                self.index_error_at(&index_path, "directory could not be created", &error)
            })?;
        }
        let lock_path = index_path.with_extension("lock");
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(&lock_path)
            .map_err(|error| self.index_error_at(&index_path, "could not be locked", &error))?;
        file.lock()
            .map_err(|error| self.index_error_at(&index_path, "could not be locked", &error))?;
        Ok(IndexLock {
            _file: file,
            _guard: guard,
        })
    }

    fn with_index_lock<T>(&self, action: impl FnOnce() -> Result<T>) -> Result<T> {
        let _lock = self.lock_index()?;
        action()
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
}

impl KeychainStore {
    fn get_inner(&self, logical: &str) -> Result<Option<SecretValue>> {
        let account = account_for(logical);
        self.with_index_lock(|| {
            let value = self.backend()?.get(&account).map_err(map_keyring_error)?;
            match value {
                Some(value) => {
                    self.remember_value(logical, &value);
                    Ok(Some(SecretValue::new(value)))
                }
                None => {
                    self.forget_value(logical);
                    let mut index = self.read_index()?;
                    if index.remove(logical).is_some() {
                        self.write_index(&index)?;
                    }
                    Ok(None)
                }
            }
        })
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
        let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = index_path.with_extension(format!("tmp-{}-{unique}", std::process::id()));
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
        let written = file
            .write_all(body.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = written {
            let _ = fs::remove_file(&temp);
            return Err(self.index_error_at(&index_path, "could not be written", &error));
        }
        if let Err(error) = fs::rename(&temp, &index_path) {
            let _ = fs::remove_file(&temp);
            return Err(self.index_error_at(&index_path, "could not be replaced", &error));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&index_path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

fn restore_value(
    backend: &dyn SecretBackend,
    account: &str,
    previous: Option<String>,
) -> Result<()> {
    let outcome = match previous {
        Some(value) => backend.set(account, &value),
        None => backend.remove(account).map(|_| ()),
    };
    outcome.map_err(map_keyring_error)
}

fn rollback_error(index_error: Error, rollback: Error) -> Error {
    match index_error {
        Error::Secret { problem, .. } => Error::Secret {
            problem: format!("{problem}; the keychain change could not be rolled back"),
            hint: format!(
                "remove the stored secret and try again, or check the keychain access ({rollback})"
            ),
        },
        other => other,
    }
}

#[async_trait]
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
        self.with_index_lock(|| {
            let mut index = self.read_index()?;
            let backend = self.backend()?;
            let account = account_for(&logical);
            let previous = backend.get(&account).map_err(map_keyring_error)?;
            backend
                .set(&account, value.expose_secret())
                .map_err(map_keyring_error)?;
            index.insert(logical.clone(), Some(now_rfc3339()));
            if let Err(error) = self.write_index(&index) {
                if let Err(rollback) = restore_value(backend.as_ref(), &account, previous) {
                    return Err(rollback_error(error, rollback));
                }
                return Err(error);
            }
            self.remember_value(&logical, value.expose_secret());
            Ok(())
        })
    }

    fn remove(&self, name: &str) -> Result<bool> {
        let logical = normalize_name(name)?;
        self.with_index_lock(|| {
            let mut index = self.read_index()?;
            let backend = self.backend()?;
            let account = account_for(&logical);
            let indexed = index.contains_key(&logical);
            let mut undecodable = false;
            let previous = if indexed {
                match backend.get(&account) {
                    Ok(value) => value,
                    Err(KeyringError::BadEncoding(_) | KeyringError::BadDataFormat(..)) => {
                        undecodable = true;
                        None
                    }
                    Err(error) => return Err(map_keyring_error(error)),
                }
            } else {
                None
            };
            if undecodable {
                let mut next = index.clone();
                next.remove(&logical);
                self.write_index(&next)?;
                let existed = match backend.remove(&account) {
                    Ok(existed) => existed,
                    Err(error) => {
                        let error = map_keyring_error(error);
                        if let Err(rollback) = self.write_index(&index) {
                            return Err(rollback_error(error, rollback));
                        }
                        return Err(error);
                    }
                };
                self.forget_value(&logical);
                return Ok(existed);
            }
            let existed = backend.remove(&account).map_err(map_keyring_error)?;
            if index.remove(&logical).is_some()
                && let Err(error) = self.write_index(&index)
            {
                if let Err(rollback) = restore_value(backend.as_ref(), &account, previous) {
                    return Err(rollback_error(error, rollback));
                }
                return Err(error);
            }
            self.forget_value(&logical);
            Ok(existed)
        })
    }

    fn list(&self) -> Result<Vec<SecretEntry>> {
        self.with_index_lock(|| {
            let index = self.read_index()?;
            Ok(index
                .into_iter()
                .map(|(name, updated_at)| SecretEntry { name, updated_at })
                .collect())
        })
    }

    /// Values this process has actually resolved, for exact-match redaction.
    fn known_values(&self) -> Vec<String> {
        self.inner.resolved_values()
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
    fn list_trusts_the_index_and_a_get_prunes_an_absent_entry() {
        let dir = tempdir().unwrap();
        let backend = Arc::new(CountingBackend {
            inner: MemoryBackend::new(),
            gets: std::sync::atomic::AtomicUsize::new(0),
        });
        let store = KeychainStore::new(
            Arc::clone(&backend) as Arc<dyn SecretBackend>,
            dir.path().join("secrets-index.json"),
        );
        let mut index = Index::new();
        index.insert("a".to_owned(), None);
        index.insert("b".to_owned(), None);
        store.write_index(&index).unwrap();

        assert_eq!(names(&store), vec!["a".to_owned(), "b".to_owned()]);
        assert_eq!(backend.gets.load(Ordering::SeqCst), 0);
        assert_eq!(store.read_index().unwrap().len(), 2);

        assert_eq!(store.get("b").unwrap(), None);
        assert_eq!(backend.gets.load(Ordering::SeqCst), 1);
        assert_eq!(names(&store), vec!["a".to_owned()]);
        assert_eq!(
            store.read_index().unwrap().len(),
            1,
            "a get that confirms absence prunes the entry it read"
        );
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

    #[test]
    fn index_path_is_user_scoped_not_servo_home_scoped() {
        let home = Path::new("/home/u");
        assert_eq!(
            index_path_for_home(Some(home.as_os_str())).unwrap(),
            home.join(".servo").join(INDEX_FILE)
        );
        let error = index_path_for_home(None).unwrap_err().to_string();
        assert!(error.contains("user home directory is not set"), "{error}");
        assert!(!error.contains("SERVO_HOME"), "{error}");
    }

    #[test]
    fn invalid_index_is_rejected_before_the_keychain_changes() {
        let (dir, store) = store();
        store
            .set("provider/openai", &SecretValue::new("old"))
            .unwrap();
        fs::write(dir.path().join("secrets-index.json"), "not json").unwrap();

        let error = store
            .set("provider/anthropic", &SecretValue::new("new"))
            .unwrap_err();
        assert!(error.to_string().contains("not valid JSON"), "{error}");
        assert!(
            store
                .backend()
                .unwrap()
                .get("servo-agent/provider/anthropic")
                .unwrap()
                .is_none()
        );

        let error = store.remove("provider/openai").unwrap_err();
        assert!(error.to_string().contains("not valid JSON"), "{error}");
        assert!(
            store
                .backend()
                .unwrap()
                .get("servo-agent/provider/openai")
                .unwrap()
                .is_some()
        );
    }

    #[cfg(unix)]
    #[test]
    fn set_rolls_back_the_keychain_when_the_index_cannot_be_written() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().unwrap();
        let backend: Arc<dyn SecretBackend> = Arc::new(MemoryBackend::new());
        let store = KeychainStore::new(Arc::clone(&backend), dir.path().join("secrets-index.json"));
        store
            .set("provider/openai", &SecretValue::new("old"))
            .unwrap();
        let original = fs::metadata(dir.path()).unwrap().permissions();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();

        assert!(
            store
                .set("provider/openai", &SecretValue::new("new"))
                .is_err()
        );
        assert!(
            store
                .set("provider/anthropic", &SecretValue::new("new"))
                .is_err()
        );

        fs::set_permissions(dir.path(), original).unwrap();
        assert_eq!(
            store.get("provider/openai").unwrap(),
            Some(SecretValue::new("old"))
        );
        assert_eq!(store.get("provider/anthropic").unwrap(), None);
        assert_eq!(
            store.known_values(),
            vec!["old".to_owned()],
            "failed writes do not change the lazy cache"
        );
    }

    #[test]
    fn concurrent_sets_keep_every_name_in_the_index() {
        use std::sync::Barrier;

        let dir = tempdir().unwrap();
        let index_path = dir.path().join("secrets-index.json");
        let backend: Arc<dyn SecretBackend> = Arc::new(MemoryBackend::new());
        let barrier = Arc::new(Barrier::new(8));
        let mut workers = Vec::new();
        for worker in 0..8 {
            let store = KeychainStore::new(Arc::clone(&backend), index_path.clone());
            let barrier = Arc::clone(&barrier);
            workers.push(std::thread::spawn(move || {
                barrier.wait();
                for item in 0..5 {
                    store
                        .set(
                            &format!("provider/k{worker}-{item}"),
                            &SecretValue::new("value"),
                        )
                        .unwrap();
                }
            }));
        }
        for worker in workers {
            worker.join().unwrap();
        }

        let store = KeychainStore::new(Arc::clone(&backend), index_path);
        assert_eq!(store.read_index().unwrap().len(), 40);
        assert_eq!(store.list().unwrap().len(), 40);
        let leftovers: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[derive(Debug)]
    struct CountingBackend {
        inner: MemoryBackend,
        gets: std::sync::atomic::AtomicUsize,
    }

    impl SecretBackend for CountingBackend {
        fn get(&self, account: &str) -> keyring_core::Result<Option<String>> {
            self.gets.fetch_add(1, Ordering::SeqCst);
            self.inner.get(account)
        }

        fn set(&self, account: &str, value: &str) -> keyring_core::Result<()> {
            self.inner.set(account, value)
        }

        fn remove(&self, account: &str) -> keyring_core::Result<bool> {
            self.inner.remove(account)
        }
    }

    #[derive(Debug)]
    struct FlakyBackend {
        inner: MemoryBackend,
        fail: std::sync::atomic::AtomicBool,
        gets: std::sync::atomic::AtomicUsize,
    }

    impl SecretBackend for FlakyBackend {
        fn get(&self, account: &str) -> keyring_core::Result<Option<String>> {
            self.gets.fetch_add(1, Ordering::SeqCst);
            if self.fail.load(Ordering::SeqCst) {
                return Err(KeyringError::NoStorageAccess(Box::new(
                    std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
                )));
            }
            self.inner.get(account)
        }

        fn set(&self, account: &str, value: &str) -> keyring_core::Result<()> {
            self.inner.set(account, value)
        }

        fn remove(&self, account: &str) -> keyring_core::Result<bool> {
            self.inner.remove(account)
        }
    }

    #[test]
    fn a_failed_get_neither_caches_a_new_value_nor_erases_a_cached_one() {
        let dir = tempdir().unwrap();
        let backend = Arc::new(FlakyBackend {
            inner: MemoryBackend::new(),
            fail: std::sync::atomic::AtomicBool::new(false),
            gets: std::sync::atomic::AtomicUsize::new(0),
        });
        backend.inner.set("servo-agent/a", "value-a").unwrap();
        backend.inner.set("servo-agent/b", "value-b").unwrap();
        let store = KeychainStore::new(
            Arc::clone(&backend) as Arc<dyn SecretBackend>,
            dir.path().join("secrets-index.json"),
        );
        let mut index = Index::new();
        index.insert("a".to_owned(), None);
        index.insert("b".to_owned(), None);
        store.write_index(&index).unwrap();

        assert_eq!(store.get("a").unwrap(), Some(SecretValue::new("value-a")));
        assert_eq!(store.known_values(), vec!["value-a".to_owned()]);

        backend.fail.store(true, Ordering::SeqCst);
        assert!(store.get("a").is_err());
        assert_eq!(
            store.known_values(),
            vec!["value-a".to_owned()],
            "a failed read keeps an earlier resolved value"
        );
        assert!(store.get("b").is_err());
        assert_eq!(
            store.known_values(),
            vec!["value-a".to_owned()],
            "a failed read does not cache the unread value"
        );
        assert_eq!(
            store.read_index().unwrap().len(),
            2,
            "a failed read does not prune the index"
        );
    }

    #[derive(Debug)]
    struct UndecodableBackend {
        inner: MemoryBackend,
    }

    impl SecretBackend for UndecodableBackend {
        fn get(&self, account: &str) -> keyring_core::Result<Option<String>> {
            if account == "servo-agent/provider/bad" {
                return Err(KeyringError::BadEncoding(vec![0xff]));
            }
            self.inner.get(account)
        }

        fn set(&self, account: &str, value: &str) -> keyring_core::Result<()> {
            self.inner.set(account, value)
        }

        fn remove(&self, account: &str) -> keyring_core::Result<bool> {
            self.inner.remove(account)
        }
    }

    #[test]
    fn list_retains_and_remove_clears_an_undecodable_entry() {
        let dir = tempdir().unwrap();
        let backend = Arc::new(UndecodableBackend {
            inner: MemoryBackend::new(),
        });
        let store = KeychainStore::new(
            Arc::clone(&backend) as Arc<dyn SecretBackend>,
            dir.path().join("secrets-index.json"),
        );
        backend
            .inner
            .set("servo-agent/provider/bad", "not-utf8")
            .unwrap();
        let mut index = Index::new();
        index.insert("provider/bad".to_owned(), None);
        store.write_index(&index).unwrap();

        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "provider/bad");
        assert!(store.read_index().unwrap().contains_key("provider/bad"));

        assert!(store.remove("provider/bad").unwrap());
        assert!(
            backend
                .inner
                .get("servo-agent/provider/bad")
                .unwrap()
                .is_none()
        );
        assert!(store.read_index().unwrap().is_empty());
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn known_values_contains_only_values_resolved_by_this_process() {
        let dir = tempdir().unwrap();
        let backend = Arc::new(CountingBackend {
            inner: MemoryBackend::new(),
            gets: std::sync::atomic::AtomicUsize::new(0),
        });
        backend.inner.set("servo-agent/a", "value-a").unwrap();
        backend.inner.set("servo-agent/b", "value-b").unwrap();
        let store = KeychainStore::new(
            Arc::clone(&backend) as Arc<dyn SecretBackend>,
            dir.path().join("secrets-index.json"),
        );
        let mut index = Index::new();
        index.insert("a".to_owned(), None);
        index.insert("b".to_owned(), None);
        store.write_index(&index).unwrap();

        assert!(store.known_values().is_empty());
        assert_eq!(backend.gets.load(Ordering::SeqCst), 0);

        assert_eq!(store.get("a").unwrap(), Some(SecretValue::new("value-a")));
        assert_eq!(store.known_values(), vec!["value-a".to_owned()]);
        assert_eq!(backend.gets.load(Ordering::SeqCst), 1);
        assert_eq!(names(&store), vec!["a".to_owned(), "b".to_owned()]);
        assert_eq!(
            backend.gets.load(Ordering::SeqCst),
            1,
            "listing and redaction do not read the unread entry"
        );

        assert_eq!(store.get("b").unwrap(), Some(SecretValue::new("value-b")));
        assert_eq!(
            store.known_values(),
            vec!["value-a".to_owned(), "value-b".to_owned()]
        );
        assert_eq!(backend.gets.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn successful_writes_and_removes_update_the_lazy_cache() {
        let (_dir, store) = store();
        store.set("a", &SecretValue::new("one")).unwrap();
        assert_eq!(store.known_values(), vec!["one".to_owned()]);
        store.set("a", &SecretValue::new("two")).unwrap();
        assert_eq!(store.known_values(), vec!["two".to_owned()]);
        assert!(store.remove("a").unwrap());
        assert!(store.known_values().is_empty());
    }

    #[test]
    fn known_values_degrades_when_the_backend_denies_access() {
        let dir = tempdir().unwrap();
        let store = KeychainStore::new(
            Arc::new(crate::backend::DeniedBackend),
            dir.path().join("secrets-index.json"),
        );
        // Index a name without requiring the backend to be reachable, then
        // confirm exact-value redaction degrades instead of failing the turn.
        let mut index = Index::new();
        index.insert("provider/openai".to_owned(), None);
        store.write_index(&index).unwrap();

        assert!(store.known_values().is_empty());
        let error = store
            .get("provider/openai")
            .expect_err("a direct read reports the denied keychain");
        assert!(
            error
                .to_string()
                .contains("locked or access was not allowed"),
            "{error}"
        );
    }

    #[test]
    fn known_values_and_list_do_not_open_the_backend_for_an_indexed_secret() {
        let dir = tempdir().unwrap();
        std::fs::write(
            dir.path().join("secrets-index.json"),
            r#"{"provider/openai":null}"#,
        )
        .unwrap();
        let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&opens);
        let store = KeychainStore::lazy(
            move || {
                counter.fetch_add(1, Ordering::SeqCst);
                Err(Error::Secret {
                    problem: "the keychain must not be opened by known values or listing"
                        .to_owned(),
                    hint: "remove this test backend".to_owned(),
                })
            },
            Some(dir.path().join("secrets-index.json")),
        );

        assert!(store.known_values().is_empty());
        assert_eq!(names(&store), vec!["provider/openai".to_owned()]);
        assert_eq!(opens.load(Ordering::SeqCst), 0);
    }
}
