use super::*;

#[test]
fn a_secret_value_never_prints_itself() {
    let value = SecretValue::new("sk-secret-value");
    assert_eq!(format!("{value:?}"), "<redacted>");
    assert_eq!(value.expose_secret(), "sk-secret-value");
}

#[test]
fn an_empty_redaction_is_unchanged() {
    let redaction = Redaction::unchanged("hello");
    assert_eq!(redaction.text, "hello");
    assert_eq!(redaction.count, 0);
}

struct NoProbeStore;

impl SecretStore for NoProbeStore {
    fn id(&self) -> &str {
        "no-probe"
    }

    fn get(&self, _: &str) -> Result<Option<SecretValue>> {
        panic!("the default contract must not read values");
    }

    fn set(&self, _: &str, _: &SecretValue) -> Result<()> {
        panic!("the default contract must not write values");
    }

    fn remove(&self, _: &str) -> Result<bool> {
        panic!("the default contract must not remove values");
    }

    fn list(&self) -> Result<Vec<SecretEntry>> {
        panic!("the default contract must not enumerate entries");
    }
}

#[test]
fn known_values_defaults_to_empty_without_touching_the_store() {
    assert!(NoProbeStore.known_values().is_empty());
}

#[test]
fn known_values_reads_only_already_resolved_values() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ResolvedStore(AtomicUsize);

    impl SecretStore for ResolvedStore {
        fn id(&self) -> &str {
            "resolved"
        }

        fn get(&self, _: &str) -> Result<Option<SecretValue>> {
            panic!("known values must not read the backend");
        }

        fn set(&self, _: &str, _: &SecretValue) -> Result<()> {
            panic!("known values must not write the backend");
        }

        fn remove(&self, _: &str) -> Result<bool> {
            panic!("known values must not remove values");
        }

        fn list(&self) -> Result<Vec<SecretEntry>> {
            panic!("known values must not enumerate entries");
        }

        fn known_values(&self) -> Vec<String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            vec!["resolved-value".to_owned()]
        }
    }

    let store = ResolvedStore(AtomicUsize::new(0));
    assert_eq!(store.known_values(), vec!["resolved-value".to_owned()]);
    assert_eq!(store.0.load(Ordering::SeqCst), 1);
}

/// A store that names itself and holds one value, so a test can tell which
/// store a handle returned and whether anything printed the value.
struct Named(&'static str);

impl SecretStore for Named {
    fn id(&self) -> &str {
        self.0
    }

    fn get(&self, _: &str) -> Result<Option<SecretValue>> {
        Ok(Some(SecretValue::new("value-that-must-not-print")))
    }

    fn set(&self, _: &str, _: &SecretValue) -> Result<()> {
        Ok(())
    }

    fn remove(&self, _: &str) -> Result<bool> {
        Ok(false)
    }

    fn list(&self) -> Result<Vec<SecretEntry>> {
        Ok(Vec::new())
    }

    fn known_values(&self) -> Vec<String> {
        vec!["value-that-must-not-print".to_owned()]
    }
}

fn store(id: &'static str) -> Option<Arc<dyn SecretStore>> {
    Some(Arc::new(Named(id)))
}

#[test]
fn a_handle_gives_the_store_it_was_filled_with() {
    let slot = SecretsSlot::new();
    let handle = slot.handle();
    slot.provide(store("keychain"));

    let found = handle.store().expect("the handle was filled");
    assert_eq!(found.id(), "keychain");
    assert_eq!(
        found.get("any").unwrap().unwrap().expose_secret(),
        "value-that-must-not-print",
        "the handle hands back the real store, not a copy of its id"
    );
}

#[test]
fn a_handle_nothing_has_filled_yet_has_no_store() {
    assert!(SecretsHandle::default().store().is_none());
    assert!(
        SecretsHandle::default().store().is_none(),
        "the default is the same empty handle"
    );
}

/// A plugin keeps a clone from `register` and reads it long after, so the host
/// filling the original must reach every copy.
#[test]
fn a_clone_taken_before_the_handle_is_filled_sees_the_store_afterwards() {
    let slot = SecretsSlot::new();
    let handle = slot.handle();
    let kept = handle.clone();
    assert!(kept.store().is_none(), "empty while the set registers");

    slot.provide(store("keychain"));

    assert_eq!(kept.store().expect("filled").id(), "keychain");
}

#[test]
fn a_second_fill_is_ignored_and_the_first_store_stays() {
    let slot = SecretsSlot::new();
    let handle = slot.handle();
    slot.provide(store("first"));
    slot.provide(store("second"));
    slot.provide(None);

    assert_eq!(handle.store().expect("still filled").id(), "first");
}

/// A build with no secret store fills the handle with nothing, and that still
/// counts as filling it: a later store is not allowed to appear mid-session.
#[test]
fn filling_the_handle_with_no_store_settles_it_empty() {
    let slot = SecretsSlot::new();
    let handle = slot.handle();
    slot.provide(None);
    slot.provide(store("late"));

    assert!(handle.store().is_none());
}

#[test]
fn a_handle_prints_the_store_id_and_never_a_value() {
    let slot = SecretsSlot::new();
    let handle = slot.handle();
    assert_eq!(
        format!("{handle:?}"),
        "SecretsHandle { store: None }",
        "an unfilled handle names no store"
    );

    slot.provide(store("keychain"));
    let printed = format!("{handle:?}");
    assert_eq!(printed, "SecretsHandle { store: Some(\"keychain\") }");
    assert!(!printed.contains("value-that-must-not-print"), "{printed}");
}

#[test]
fn an_empty_or_default_store_is_not_waiting_for_the_user() {
    assert!(!SecretsHandle::default().waiting_for_user());
    let slot = SecretsSlot::new();
    let handle = slot.handle();
    slot.provide(store("memory"));
    assert!(!handle.waiting_for_user(), "the trait default is false");
}

/// The wait is in-process state a surface may poll on every frame; observing
/// it must not read a backend or prompt for a value.
#[test]
fn a_handle_delegates_the_wait_to_the_store_it_was_filled_with() {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Waiting(Arc<AtomicBool>);

    impl SecretStore for Waiting {
        fn id(&self) -> &str {
            "waiting"
        }

        fn get(&self, _: &str) -> Result<Option<SecretValue>> {
            panic!("observing a wait must not read a value");
        }

        fn set(&self, _: &str, _: &SecretValue) -> Result<()> {
            panic!("observing a wait must not write a value");
        }

        fn remove(&self, _: &str) -> Result<bool> {
            panic!("observing a wait must not remove a value");
        }

        fn list(&self) -> Result<Vec<SecretEntry>> {
            panic!("observing a wait must not list entries");
        }

        fn waiting_for_user(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
    }

    let blocked = Arc::new(AtomicBool::new(false));
    let slot = SecretsSlot::new();
    let kept = slot.handle();
    slot.provide(Some(Arc::new(Waiting(Arc::clone(&blocked)))));

    assert!(!kept.waiting_for_user());
    blocked.store(true, Ordering::SeqCst);
    assert!(
        kept.waiting_for_user(),
        "every clone sees the shared wait state"
    );
    blocked.store(false, Ordering::SeqCst);
    assert!(!kept.waiting_for_user());
}

#[test]
fn a_redactor_without_streaming_holds_every_fragment() {
    struct Buffered;

    impl Redactor for Buffered {
        fn id(&self) -> &str {
            "buffered"
        }

        fn redact(&self, text: &str, known: &[String]) -> Redaction {
            let _ = known;
            Redaction::unchanged(text)
        }
    }

    let redaction = Buffered.redact_stream("hello", &[]);
    assert_eq!(redaction, StreamRedaction::default());
    assert!(redaction.text.is_empty());
    assert_eq!(redaction.consumed, 0);
}

#[test]
fn a_secret_has_one_name_however_it_is_written() {
    let name = |written| SecretName::parse(written).map(|name| name.to_string());
    assert_eq!(name("mcp/linear").as_deref(), Some("mcp/linear"));
    assert_eq!(
        name("servo-agent/mcp/linear").as_deref(),
        Some("mcp/linear")
    );
    for wrong in [
        "",
        "servo-agent/",
        "servo-agent/servo-agent/a",
        "/a",
        "a/",
        "a//b",
        "a b",
        "é",
    ] {
        assert_eq!(name(wrong), None, "{wrong}");
    }
    assert_eq!(name(&"a".repeat(201)), None);

    let of = |written| SecretName::parse(written).expect("a name");
    assert_eq!(of("servo-agent/mcp/a").owner(), SecretOwner::McpLogin);
    assert!(of("servo-agent/mcp/a").is_reserved());
    assert!(of("github/github.com").is_reserved());
    assert!(!of("provider/openai").is_reserved());
    assert_eq!(of("mcp").owner(), SecretOwner::Other);
    assert_eq!(of("a").account(), "servo-agent/a");
}
