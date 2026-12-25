//! The keychain-backed [`SecretStore`].
//!
//! Values live only in the OS keychain, which is shared across the whole OS
//! user. The one file this module writes is an index of logical names and when
//! each was last written, so `list` works on platforms without keychain
//! enumeration. The index shares the keychain's user scope rather than
//! following `SERVO_HOME`: an index that moved with the home would hide
//! entries that still authenticate providers in another home. It is mode 0600,
//! atomically replaced, so it can be read at any time, and every read-modify-write
//! holds a cross-process lock.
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
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use keyring_core::Error as KeyringError;
use servo_agent_sdk::{Error, Result, SecretEntry, SecretError, SecretStore, SecretValue};

use crate::backend::{SERVICE, SecretBackend, map_keyring_error};
use crate::waits::Waits;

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
        return Err(SecretError::new(
            "the secret name is not valid",
            "use 1-200 characters from letters, digits, ., _, /, and -; the \
                   leading servo-agent/ is optional"
                .to_owned(),
        )
        .into());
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
        return Err(SecretError::new(
            "the secret value is empty",
            "provide the value on standard input",
        )
        .into());
    }
    if text.chars().any(char::is_control) {
        return Err(SecretError::new(
            "the secret value contains a control character",
            "store plain text without newlines or control characters",
        )
        .into());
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
        None => Err(SecretError::new(
            "the user home directory is not set",
            "set HOME so the secret names index has a place to live",
        )
        .into()),
    }
}

/// How long an operation waits for its turn at the keychain.
///
/// Whoever has it can be at the system's prompt, which waits for a person and has no limit
/// of its own. A person who is there has answered by then, and a process that never lets go
/// costs no more than this.
const LOCK_PATIENCE: Duration = Duration::from_secs(10 * 60);
/// How long a wait for that turn sleeps before it looks again.
const NEXT_LOOK: Duration = Duration::from_millis(10);

/// Serializes index transactions among threads in this process, while the lock
/// file serializes them across processes.
static INDEX_MUTEX: Mutex<()> = Mutex::new(());

/// Makes every temporary index filename unique within the process as well as
/// across processes.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// What an operation is at the keychain for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Purpose {
    /// Somebody waits for the value. Once nobody does, there is nothing to wait for.
    Read,
    /// It is lost unless it is done, whoever has left.
    Change,
}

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
    /// In-flight backend operations, shared across stores in the process. One that
    /// blocks is waiting for the user, such as for an OS keychain unlock prompt.
    waiting: Waits,
    /// How long an operation waits for its turn: [`LOCK_PATIENCE`] but in tests.
    patience: Duration,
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
                waiting: Waits::default(),
                patience: LOCK_PATIENCE,
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_patience(mut self, patience: Duration) -> Self {
        let inner = Arc::get_mut(&mut self.inner).expect("a store nobody shares yet");
        inner.patience = patience;
        self
    }

    #[cfg(test)]
    pub(crate) fn lazy(
        factory: impl Fn() -> Result<Arc<dyn SecretBackend>> + Send + Sync + 'static,
        index_path: Option<PathBuf>,
    ) -> Self {
        Self::lazy_with_waiting(factory, index_path, Waits::default())
    }

    pub(crate) fn lazy_with_waiting(
        factory: impl Fn() -> Result<Arc<dyn SecretBackend>> + Send + Sync + 'static,
        index_path: Option<PathBuf>,
        waiting: Waits,
    ) -> Self {
        Self {
            inner: Arc::new(StoreInner {
                backend: OnceLock::new(),
                backend_factory: Arc::new(factory),
                index_path,
                resolved: Mutex::new(BTreeMap::new()),
                waiting,
                patience: LOCK_PATIENCE,
            }),
        }
    }
}

/// The wait tracker shared by every keychain store the plugins load. Sessions
/// can load their own plugin set, while a frontend polls the store from the
/// set it started with, so per-store state would hide the block from the UI.
static PROCESS_WAITS: OnceLock<Waits> = OnceLock::new();

pub(crate) fn process_waits() -> Waits {
    PROCESS_WAITS.get_or_init(Waits::default).clone()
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

    /// Take the turn at the keychain and its index, blocking the thread for no longer than
    /// the store's patience. Whoever has it can be at the system's prompt, so a wait is one
    /// for a person, and is announced as such.
    fn lock_index(&self, purpose: Purpose) -> Result<IndexLock> {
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
        let began = Instant::now();
        let mut waiting = None;
        loop {
            let guard = match INDEX_MUTEX.try_lock() {
                Ok(guard) => Some(guard),
                Err(TryLockError::Poisoned(poison)) => Some(poison.into_inner()),
                Err(TryLockError::WouldBlock) => None,
            };
            if let Some(guard) = guard {
                match file.try_lock() {
                    Ok(()) => {
                        return Ok(IndexLock {
                            _file: file,
                            _guard: guard,
                        });
                    }
                    Err(fs::TryLockError::WouldBlock) => {}
                    Err(fs::TryLockError::Error(error)) => {
                        return Err(self.index_error_at(
                            &index_path,
                            "could not be locked",
                            &error,
                        ));
                    }
                }
            }
            if began.elapsed() >= self.patience {
                return Err(SecretError::new(
                    format!(
                        "the secret names index at {} could not be locked: {} is still in use",
                        index_path.display(),
                        lock_path.display()
                    ),
                    "answer the keychain prompt that is open, or end the process that lsof \
                     shows for the lock, and try again; the keychain values are unaffected",
                )
                .into());
            }
            if purpose == Purpose::Read && self.waiting.given_up() {
                return Err(given_up());
            }
            waiting.get_or_insert_with(|| self.waiting.begin_at(began));
            std::thread::sleep(NEXT_LOOK);
        }
    }

    fn with_index_lock<T>(
        &self,
        purpose: Purpose,
        action: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let _lock = self.lock_index(purpose)?;
        action()
    }

    /// What the keychain has for `account`. It can be at its prompt for as long as the person
    /// is away, and nothing calls that off, so a thread of its own asks: one whose answer
    /// nobody needs any more is left behind.
    fn ask(&self, account: String) -> Result<Option<String>> {
        let _waiting = self.waiting.begin();
        let backend = self.backend()?;
        let (answer, answered) = mpsc::channel();
        let asking = std::thread::spawn(move || {
            let _ = answer.send(backend.get(&account));
        });
        loop {
            match answered.recv_timeout(NEXT_LOOK) {
                Ok(value) => return Ok(value.map_err(map_keyring_error)?),
                Err(RecvTimeoutError::Timeout) if self.waiting.given_up() => {
                    return Err(given_up());
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    let panic = asking.join().expect_err("it answers unless it panics");
                    std::panic::resume_unwind(panic);
                }
            }
        }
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
        SecretError::new(
            format!(
                "the secret names index at {} {action}",
                index_path.display()
            ),
            format!(
                "check that the directory is writable ({error}); the keychain values are unaffected"
            ),
        )
        .into()
    }
}

impl KeychainStore {
    fn get_inner(&self, logical: &str) -> Result<Option<SecretValue>> {
        let account = account_for(logical);
        self.with_index_lock(Purpose::Read, || match self.ask(account)? {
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

/// Why a read that nobody needs has no value to give.
fn given_up() -> Error {
    SecretError::new(
        "the read of the secret was given up",
        "servo was ending; start it again to read the secret",
    )
    .into()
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
    outcome.map_err(|error| Error::from(map_keyring_error(error)))
}

fn rollback_error(index_error: Error, rollback: Error) -> Error {
    match SecretError::try_from(index_error) {
        Ok(secret) => SecretError::new(
            format!(
                "{}; the keychain change could not be rolled back",
                secret.problem
            ),
            format!(
                "remove the stored secret and try again, or check the keychain access ({rollback})"
            ),
        )
        .into(),
        Err(other) => other,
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
        self.with_index_lock(Purpose::Change, || {
            let mut index = self.read_index()?;
            let account = account_for(&logical);
            let (backend, previous) = {
                let _waiting = self.waiting.begin();
                let backend = self.backend()?;
                let previous = backend.get(&account).map_err(map_keyring_error)?;
                backend
                    .set(&account, value.expose_secret())
                    .map_err(map_keyring_error)?;
                (backend, previous)
            };
            index.insert(logical.clone(), Some(now_rfc3339()));
            if let Err(error) = self.write_index(&index) {
                let rollback = {
                    let _waiting = self.waiting.begin();
                    restore_value(backend.as_ref(), &account, previous)
                };
                if let Err(rollback) = rollback {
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
        self.with_index_lock(Purpose::Change, || {
            let mut index = self.read_index()?;
            let account = account_for(&logical);
            let indexed = index.contains_key(&logical);
            let mut undecodable = false;
            let (backend, previous) = {
                let _waiting = self.waiting.begin();
                let backend = self.backend()?;
                let previous = if indexed {
                    match backend.get(&account) {
                        Ok(value) => value,
                        Err(KeyringError::BadEncoding(_) | KeyringError::BadDataFormat(..)) => {
                            undecodable = true;
                            None
                        }
                        Err(error) => return Err(map_keyring_error(error).into()),
                    }
                } else {
                    None
                };
                (backend, previous)
            };
            if undecodable {
                let mut next = index.clone();
                next.remove(&logical);
                self.write_index(&next)?;
                let existed = {
                    let _waiting = self.waiting.begin();
                    backend.remove(&account)
                };
                let existed = match existed {
                    Ok(existed) => existed,
                    Err(error) => {
                        let error = Error::from(map_keyring_error(error));
                        if let Err(rollback) = self.write_index(&index) {
                            return Err(rollback_error(error, rollback));
                        }
                        return Err(error);
                    }
                };
                self.forget_value(&logical);
                return Ok(existed);
            }
            let existed = {
                let _waiting = self.waiting.begin();
                backend.remove(&account).map_err(map_keyring_error)
            }?;
            if index.remove(&logical).is_some()
                && let Err(error) = self.write_index(&index)
            {
                let rollback = {
                    let _waiting = self.waiting.begin();
                    restore_value(backend.as_ref(), &account, previous)
                };
                if let Err(rollback) = rollback {
                    return Err(rollback_error(error, rollback));
                }
                return Err(error);
            }
            self.forget_value(&logical);
            Ok(existed)
        })
    }

    fn list(&self) -> Result<Vec<SecretEntry>> {
        let index = self.read_index()?;
        Ok(index
            .into_iter()
            .map(|(name, updated_at)| SecretEntry::new(name).with_updated_at(updated_at))
            .collect())
    }

    /// Values this process has actually resolved, for exact-match redaction.
    fn known_values(&self) -> Vec<String> {
        self.inner.resolved_values()
    }

    fn waiting_for_user(&self) -> bool {
        self.inner.waiting.any()
    }
}

#[cfg(test)]
mod tests;
