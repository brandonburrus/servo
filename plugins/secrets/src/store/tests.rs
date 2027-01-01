use std::sync::Arc;
use std::time::Duration;

use servo_agent_plugin_sdk::SecretValue;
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

/// A backend that says when it has entered an operation and waits until the
/// test lets it return.
struct BlockingBackend {
    inner: MemoryBackend,
    entered: std::sync::mpsc::Sender<()>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl std::fmt::Debug for BlockingBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BlockingBackend")
    }
}

impl SecretBackend for BlockingBackend {
    fn get(&self, account: &str) -> keyring_core::Result<Option<String>> {
        self.entered.send(()).unwrap();
        self.release.lock().unwrap().recv().unwrap();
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
fn a_blocked_backend_read_is_visible_until_it_returns() {
    let dir = tempdir().unwrap();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let backend = Arc::new(BlockingBackend {
        inner: MemoryBackend::new(),
        entered: entered_tx,
        release: std::sync::Mutex::new(release_rx),
    });
    let store = KeychainStore::new(backend, dir.path().join("secrets-index.json"));
    assert!(!store.waiting_for_user());
    let reading = {
        let reader = KeychainStore {
            inner: Arc::clone(&store.inner),
        };
        std::thread::spawn(move || reader.get("provider/openai"))
    };
    entered_rx.recv().unwrap();
    assert!(store.waiting_for_user(), "the blocked read is announced");
    assert!(
        store.known_values().is_empty(),
        "resolved values are read from memory, not the backend"
    );
    release_tx.send(()).unwrap();
    assert_eq!(reading.join().unwrap().unwrap(), None);
    assert!(
        !store.waiting_for_user(),
        "the wait clears when the read returns"
    );
    assert_eq!(names(&store), Vec::<String>::new());
}

/// Far more than any wait in these tests is given.
const FOREVER: Duration = Duration::from_secs(10);

/// The lock on the index in `dir`, held as another process holds it: locks on two openings
/// of one file exclude each other, whoever opened it.
fn hold_the_lock(dir: &Path) -> fs::File {
    let file = fs::File::create(dir.join("secrets-index.lock")).unwrap();
    file.try_lock().unwrap();
    file
}

/// What `work` does with `store` on a thread of its own, while this one goes on.
fn beside<T: Send + 'static>(
    store: &KeychainStore,
    work: impl FnOnce(&KeychainStore) -> T + Send + 'static,
) -> std::sync::mpsc::Receiver<T> {
    let (done, answer) = std::sync::mpsc::channel();
    let store = KeychainStore {
        inner: Arc::clone(&store.inner),
    };
    std::thread::spawn(move || done.send(work(&store)));
    answer
}

/// Wait until `store` says that it waits.
fn announced(store: &KeychainStore) -> bool {
    let asked = std::time::Instant::now();
    while !store.waiting_for_user() {
        if asked.elapsed() > FOREVER {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

/// The process that has the lock can be at the keychain's prompt, so whoever waits for it
/// waits for a person too, and has to say so.
#[test]
fn a_read_behind_another_process_says_it_waits_and_goes_on_once_that_is_done() {
    let (dir, store) = store();
    store
        .set("provider/openai", &SecretValue::new("sk-behind"))
        .unwrap();
    let held = hold_the_lock(dir.path());

    let reading = beside(&store, |store| store.get("provider/openai"));
    assert!(announced(&store), "it waits without a word");
    assert_eq!(
        store.known_values(),
        ["sk-behind"],
        "what is known is known while it waits"
    );
    std::thread::sleep(Duration::from_millis(50));
    assert!(reading.try_recv().is_err(), "it did not wait for its turn");
    drop(held);

    let value = reading.recv_timeout(FOREVER).unwrap().unwrap().unwrap();
    assert_eq!(value.expose_secret(), "sk-behind");
    assert!(!store.waiting_for_user(), "the wait is over");
}

#[test]
fn a_lock_that_is_never_let_go_of_is_named_after_a_while() {
    let (dir, store) = store();
    let store = store.with_patience(Duration::from_millis(50));
    let held = hold_the_lock(dir.path());
    let lock = dir.path().join("secrets-index.lock");

    let asked = std::time::Instant::now();
    let refused = beside(&store, |store| store.get("provider/openai").map(drop))
        .recv_timeout(FOREVER)
        .expect("it waits without a limit")
        .unwrap_err();

    assert!(asked.elapsed() >= Duration::from_millis(50));
    let refused = SecretError::try_from(refused).unwrap();
    assert_eq!(
        refused.problem,
        format!(
            "the secret names index at {} could not be locked: {} is still in use",
            dir.path().join("secrets-index.json").display(),
            lock.display()
        )
    );
    assert_eq!(
        refused.hint,
        "answer the keychain prompt that is open, or end the process that lsof shows for the \
         lock, and try again; the keychain values are unaffected"
    );
    assert!(!store.waiting_for_user(), "it no longer waits");
    assert!(
        lock.exists(),
        "a lock is never removed from under its holder"
    );
    drop(held);
    assert_eq!(store.get("provider/openai").unwrap(), None);
}

/// Those that queue in this process have one limit each, and not one after another.
#[test]
fn reads_that_queue_in_one_process_are_all_given_up_on_together() {
    let (dir, store) = store();
    let patience = Duration::from_millis(200);
    let store = store.with_patience(patience);
    let _held = hold_the_lock(dir.path());

    let asked = std::time::Instant::now();
    let reads: Vec<_> = (0..8)
        .map(|_| beside(&store, |store| store.get("provider/openai").map(drop)))
        .collect();
    for read in reads {
        let refused = read
            .recv_timeout(FOREVER)
            .expect("it waits without a limit");
        assert!(refused.is_err());
    }

    let waited = asked.elapsed();
    assert!(waited < patience * 4, "one after another: {waited:?}");
}

/// It is for somebody who has left, and whoever has the keychain can keep it for hours.
#[test]
fn a_read_that_waits_for_its_turn_is_given_up_when_nobody_needs_it() {
    let (dir, store) = store();
    let held = hold_the_lock(dir.path());
    let reading = beside(&store, |store| store.get("provider/openai").map(drop));
    assert!(announced(&store), "it waits without a word");

    let given_up = store
        .waiting
        .give_up_during(|| reading.recv_timeout(FOREVER));

    let refused = given_up.expect("it still waits").unwrap_err();
    assert!(refused.to_string().contains("given up"), "{refused}");
    assert!(!store.waiting_for_user(), "it no longer waits");
    drop(held);
    assert_eq!(store.get("provider/openai").unwrap(), None, "reads go on");
}

/// Nothing can call off a prompt, so it is left behind and the read of it is not waited for.
#[test]
fn a_read_at_the_prompt_is_given_up_when_nobody_needs_it() {
    let dir = tempdir().unwrap();
    let (prompt, answered) = std::sync::mpsc::channel::<()>();
    let backend = Arc::new(Prompting(Mutex::new(answered)));
    let store = KeychainStore::new(backend, dir.path().join("secrets-index.json"));
    let reading = beside(&store, |store| store.get("provider/openai").map(drop));
    assert!(announced(&store), "it waits without a word");

    let given_up = store
        .waiting
        .give_up_during(|| reading.recv_timeout(FOREVER));

    let refused = given_up.expect("it still waits").unwrap_err();
    assert!(refused.to_string().contains("given up"), "{refused}");
    assert!(!store.waiting_for_user(), "it no longer waits");
    drop(prompt);
}

/// A keychain that asks the person before it answers, until the other end is dropped.
#[derive(Debug)]
struct Prompting(Mutex<std::sync::mpsc::Receiver<()>>);

impl SecretBackend for Prompting {
    fn get(&self, _: &str) -> keyring_core::Result<Option<String>> {
        let _ = self.0.lock().unwrap().recv();
        Ok(None)
    }

    fn set(&self, _: &str, _: &str) -> keyring_core::Result<()> {
        panic!("the test only reads")
    }

    fn remove(&self, _: &str) -> keyring_core::Result<bool> {
        panic!("the test only reads")
    }
}

/// A login that was made, or a key that was typed in, is lost if it is not kept.
#[test]
fn a_change_that_waits_for_its_turn_is_never_given_up() {
    let (dir, store) = store();
    store.set("mcp/old", &SecretValue::new("sk-old")).unwrap();
    let held = hold_the_lock(dir.path());
    let new = |store: &KeychainStore| store.set("mcp/new", &SecretValue::new("sk-new"));
    let changes = [
        beside(&store, new),
        beside(&store, |store| store.remove("mcp/old").map(drop)),
    ];
    assert!(announced(&store), "they wait without a word");

    store.waiting.give_up_during(|| {
        for change in &changes {
            let waits = change.recv_timeout(Duration::from_millis(100)).is_err();
            assert!(waits, "it was given up");
        }
        drop(held);
        for change in &changes {
            change.recv_timeout(FOREVER).unwrap().unwrap();
        }
    });
    assert_eq!(names(&store), ["mcp/new"]);
}

#[test]
fn a_read_that_does_not_have_to_wait_is_never_given_up() {
    let (_dir, store) = store();
    store
        .set("provider/openai", &SecretValue::new("sk-free"))
        .unwrap();
    let read = store
        .waiting
        .give_up_during(|| store.get("provider/openai"));
    assert_eq!(read.unwrap().unwrap().expose_secret(), "sk-free");
}

/// The index is replaced as a whole, so it can be read while somebody changes it.
#[test]
fn listing_waits_for_nobody() {
    let (dir, store) = store();
    store
        .set("provider/openai", &SecretValue::new("sk-listed"))
        .unwrap();
    let _held = hold_the_lock(dir.path());
    let listed = beside(&store, names).recv_timeout(Duration::from_secs(2));
    assert_eq!(listed.expect("it waits"), ["provider/openai"]);
}

#[test]
fn a_failed_or_panicking_backend_operation_clears_the_wait() {
    struct Failing;
    impl std::fmt::Debug for Failing {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Failing")
        }
    }
    impl SecretBackend for Failing {
        fn get(&self, _: &str) -> keyring_core::Result<Option<String>> {
            Err(keyring_core::Error::NoStorageAccess(Box::new(
                std::io::Error::other("the keychain is locked"),
            )))
        }

        fn set(&self, _: &str, _: &str) -> keyring_core::Result<()> {
            panic!("the test only reads")
        }

        fn remove(&self, _: &str) -> keyring_core::Result<bool> {
            panic!("the test only reads")
        }
    }
    let dir = tempdir().unwrap();
    let store = KeychainStore::new(Arc::new(Failing), dir.path().join("secrets-index.json"));
    assert!(store.get("provider/openai").is_err());
    assert!(!store.waiting_for_user(), "an error releases the wait");

    let lazy = KeychainStore::lazy(
        || -> Result<Arc<dyn SecretBackend>> { panic!("the factory fell over") },
        Some(dir.path().join("secrets-index.json")),
    );
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = lazy.get("provider/openai");
    }));
    assert!(failed.is_err(), "the panic propagated");
    assert!(
        !lazy.waiting_for_user(),
        "a panic releases the wait through the guard"
    );
}

#[test]
fn a_wait_in_one_store_is_visible_from_another_with_the_same_tracker() {
    let dir = tempdir().unwrap();
    let waiting = Waits::default();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let backend: Arc<dyn SecretBackend> = Arc::new(BlockingBackend {
        inner: MemoryBackend::new(),
        entered: entered_tx,
        release: std::sync::Mutex::new(release_rx),
    });
    let supplied = Arc::clone(&backend);
    let blocked = KeychainStore::lazy_with_waiting(
        move || Ok(Arc::clone(&supplied)),
        Some(dir.path().join("secrets-index.json")),
        waiting.clone(),
    );
    let ui = KeychainStore::lazy_with_waiting(
        || {
            Err(Error::Invalid(
                "the UI store never opens a backend".to_owned(),
            ))
        },
        Some(dir.path().join("ui-index.json")),
        waiting,
    );
    assert!(!ui.waiting_for_user());
    let reading = std::thread::spawn(move || blocked.get("provider/openai"));
    entered_rx.recv().unwrap();
    assert!(
        ui.waiting_for_user(),
        "a session store's read is announced on the frontend's store"
    );
    release_tx.send(()).unwrap();
    assert_eq!(reading.join().unwrap().unwrap(), None);
    assert!(!ui.waiting_for_user());
}

#[test]
fn overlapping_backend_waits_clear_only_when_the_last_finishes() {
    let dir = tempdir().unwrap();
    let store = KeychainStore::new(
        Arc::new(MemoryBackend::new()),
        dir.path().join("secrets-index.json"),
    );
    assert!(!store.waiting_for_user());
    {
        let first = store.inner.waiting.begin();
        let second = store.inner.waiting.begin();
        assert!(store.waiting_for_user());
        drop(first);
        assert!(store.waiting_for_user(), "one operation is still waiting");
        drop(second);
    }
    assert!(!store.waiting_for_user(), "the last one released it");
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
                problem: "the keychain must not be opened by known values or listing".to_owned(),
                hint: "remove this test backend".to_owned(),
            })
        },
        Some(dir.path().join("secrets-index.json")),
    );

    assert!(store.known_values().is_empty());
    assert_eq!(names(&store), vec!["provider/openai".to_owned()]);
    assert_eq!(opens.load(Ordering::SeqCst), 0);
}

/// Turns the names index into a directory right after a keychain write, so the
/// index write that follows fails, and optionally refuses the rollback.
#[derive(Debug)]
struct SabotagingBackend {
    inner: MemoryBackend,
    index: PathBuf,
    armed: std::sync::atomic::AtomicBool,
    deny_rollback: bool,
    sabotaged: std::sync::atomic::AtomicBool,
}

impl SabotagingBackend {
    fn before_write(&self) -> keyring_core::Result<()> {
        if self.sabotaged.load(Ordering::SeqCst) && self.deny_rollback {
            return Err(denied());
        }
        Ok(())
    }

    fn after_write(&self) {
        if self.armed.swap(false, Ordering::SeqCst) {
            fs::remove_file(&self.index).unwrap();
            fs::create_dir(&self.index).unwrap();
            self.sabotaged.store(true, Ordering::SeqCst);
        }
    }
}

impl SecretBackend for SabotagingBackend {
    fn get(&self, account: &str) -> keyring_core::Result<Option<String>> {
        self.inner.get(account)
    }

    fn set(&self, account: &str, value: &str) -> keyring_core::Result<()> {
        self.before_write()?;
        self.inner.set(account, value)?;
        self.after_write();
        Ok(())
    }

    fn remove(&self, account: &str) -> keyring_core::Result<bool> {
        self.before_write()?;
        let existed = self.inner.remove(account)?;
        self.after_write();
        Ok(existed)
    }
}

fn denied() -> KeyringError {
    KeyringError::NoStorageAccess(Box::new(std::io::Error::from(
        std::io::ErrorKind::PermissionDenied,
    )))
}

/// A store holding `provider/openai = sk-previous`, whose next keychain write breaks
/// the index.
fn sabotaged_store(
    deny_rollback: bool,
) -> (tempfile::TempDir, Arc<SabotagingBackend>, KeychainStore) {
    let dir = tempdir().unwrap();
    let index = dir.path().join("secrets-index.json");
    let backend = Arc::new(SabotagingBackend {
        inner: MemoryBackend::new(),
        index: index.clone(),
        armed: std::sync::atomic::AtomicBool::new(false),
        deny_rollback,
        sabotaged: std::sync::atomic::AtomicBool::new(false),
    });
    let store = KeychainStore::new(backend.clone(), index);
    store
        .set("provider/openai", &SecretValue::new("sk-previous"))
        .unwrap();
    backend.armed.store(true, Ordering::SeqCst);
    (dir, backend, store)
}

fn stored(backend: &SabotagingBackend, name: &str) -> Option<String> {
    backend.inner.get(&account_for(name)).unwrap()
}

#[test]
fn a_set_whose_index_cannot_be_replaced_restores_the_keychain_and_leaves_no_temp_file() {
    let (dir, backend, store) = sabotaged_store(false);
    let error = store
        .set("provider/openai", &SecretValue::new("sk-replacement"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("could not be replaced"), "{error}");
    assert_eq!(
        stored(&backend, "provider/openai").as_deref(),
        Some("sk-previous")
    );
    let mut files: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["secrets-index.json", "secrets-index.lock"]);
}

#[test]
fn a_set_that_cannot_be_rolled_back_says_the_keychain_still_holds_the_change() {
    let (_dir, backend, store) = sabotaged_store(true);
    let error = store
        .set("provider/openai", &SecretValue::new("sk-replacement"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("could not be rolled back"), "{error}");
    assert!(!error.contains("sk-"), "{error}");
    assert_eq!(
        stored(&backend, "provider/openai").as_deref(),
        Some("sk-replacement")
    );
}

#[test]
fn a_remove_whose_index_cannot_be_written_puts_the_value_back() {
    let (_dir, backend, store) = sabotaged_store(false);
    let error = store.remove("provider/openai").unwrap_err().to_string();
    assert!(error.contains("could not be replaced"), "{error}");
    assert_eq!(
        stored(&backend, "provider/openai").as_deref(),
        Some("sk-previous")
    );
}

#[test]
fn a_remove_that_cannot_be_rolled_back_says_so() {
    let (_dir, backend, store) = sabotaged_store(true);
    let error = store.remove("provider/openai").unwrap_err().to_string();
    assert!(error.contains("could not be rolled back"), "{error}");
    assert_eq!(stored(&backend, "provider/openai"), None);
}

/// An entry that cannot be decoded and then cannot be removed either.
#[derive(Debug)]
struct StuckBackend {
    /// Set to break the index during `remove`, so restoring it fails too.
    index_to_break: Option<PathBuf>,
}

impl SecretBackend for StuckBackend {
    fn get(&self, _account: &str) -> keyring_core::Result<Option<String>> {
        Err(KeyringError::BadEncoding(vec![0xff]))
    }

    fn set(&self, _account: &str, _value: &str) -> keyring_core::Result<()> {
        Err(denied())
    }

    fn remove(&self, _account: &str) -> keyring_core::Result<bool> {
        if let Some(index) = &self.index_to_break {
            fs::remove_file(index).unwrap();
            fs::create_dir(index).unwrap();
        }
        Err(denied())
    }
}

fn stuck_store(break_index: bool) -> (tempfile::TempDir, KeychainStore) {
    let dir = tempdir().unwrap();
    let index = dir.path().join("secrets-index.json");
    fs::write(&index, r#"{"provider/openai":null}"#).unwrap();
    let backend = StuckBackend {
        index_to_break: break_index.then(|| index.clone()),
    };
    let store = KeychainStore::new(Arc::new(backend), index);
    (dir, store)
}

#[test]
fn an_undecodable_entry_that_cannot_be_removed_stays_listed() {
    let (_dir, store) = stuck_store(false);
    let error = store.remove("provider/openai").unwrap_err().to_string();
    assert!(error.contains("locked"), "{error}");
    assert_eq!(names(&store), ["provider/openai"]);
}

#[test]
fn an_undecodable_entry_reports_when_its_index_cannot_be_restored() {
    let (_dir, store) = stuck_store(true);
    let error = store.remove("provider/openai").unwrap_err().to_string();
    assert!(error.contains("could not be rolled back"), "{error}");
}

#[test]
fn a_denied_keychain_leaves_the_index_as_it_was() {
    let dir = tempdir().unwrap();
    let index = dir.path().join("secrets-index.json");
    let original = r#"{"provider/openai":null}"#;
    fs::write(&index, original).unwrap();
    let store = KeychainStore::new(Arc::new(crate::backend::DeniedBackend), index.clone());

    for outcome in [
        store.get("provider/openai").map(|_| ()),
        store.set("provider/anthropic", &SecretValue::new("sk-replacement")),
        store.remove("provider/openai").map(|_| ()),
        store.remove("never/indexed").map(|_| ()),
    ] {
        let error = outcome.unwrap_err().to_string();
        assert!(error.contains("locked"), "{error}");
    }
    assert_eq!(fs::read_to_string(&index).unwrap(), original);
}

#[test]
fn an_index_holding_anything_but_names_is_rejected() {
    let (dir, store) = store();
    let index = dir.path().join("secrets-index.json");
    for body in ["5", r#""provider/openai""#, "[1]"] {
        fs::write(&index, body).unwrap();
        let error = store.list().unwrap_err().to_string();
        assert!(error.contains("is not a valid secret index"), "{error}");
    }
}

#[test]
fn an_unusable_index_location_is_reported_with_its_path() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("file");
    fs::write(&file, "").unwrap();
    let occupied = dir.path().join("occupied.json");
    fs::create_dir(&occupied).unwrap();

    let listed = |store: &KeychainStore| store.list().map(drop);
    let read = |store: &KeychainStore| store.get("provider/openai").map(drop);
    type Operation<'a> = &'a dyn Fn(&KeychainStore) -> Result<()>;
    let nowhere = file.join("secrets-index.json");
    let cases: [(&Path, Operation<'_>, &str); 3] = [
        (&nowhere, &listed, "could not be read"),
        (&nowhere, &read, "could not be created"),
        (&occupied, &listed, "could not be read"),
    ];
    for (path, operation, problem) in cases {
        let store = KeychainStore::new(Arc::new(MemoryBackend::new()), path.to_owned());
        let error = operation(&store).unwrap_err().to_string();
        assert!(error.contains(problem), "{error}");
        assert!(error.contains(&path.display().to_string()), "{error}");
    }
}

#[test]
fn a_backend_that_failed_to_open_is_opened_again_on_the_next_read() {
    let dir = tempdir().unwrap();
    let attempts = std::sync::atomic::AtomicUsize::new(0);
    let store = KeychainStore::lazy(
        move || {
            if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(Error::Invalid("keychain not ready".to_owned()));
            }
            Ok(Arc::new(MemoryBackend::new()) as Arc<dyn SecretBackend>)
        },
        Some(dir.path().join("secrets-index.json")),
    );

    let error = store.get("provider/openai").unwrap_err().to_string();
    assert!(error.contains("keychain not ready"), "{error}");
    assert!(!store.waiting_for_user(), "a failed open is not a wait");
    assert_eq!(store.get("provider/openai").unwrap(), None);
}

#[test]
fn debug_output_shows_whether_the_keychain_is_open_but_never_a_value() {
    let dir = tempdir().unwrap();
    let store = KeychainStore::lazy(
        || Ok(Arc::new(MemoryBackend::new()) as Arc<dyn SecretBackend>),
        Some(dir.path().join("secrets-index.json")),
    );
    assert!(format!("{store:?}").contains("opened: false"));

    store
        .set("provider/openai", &SecretValue::new("sk-debug-value"))
        .unwrap();
    let text = format!("{store:?}");
    assert!(text.contains("opened: true"), "{text}");
    assert!(!text.contains("sk-debug-value"), "{text}");
}
