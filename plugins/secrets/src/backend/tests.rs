use super::*;

fn platform(detail: &str) -> Box<dyn std::error::Error + Send + Sync> {
    Box::new(std::io::Error::other(detail.to_owned()))
}

/// The production backend over keyring-core's in-memory mock store, so its
/// entry handling runs without the OS keychain.
fn mock_os_backend() -> OsBackend {
    OsBackend {
        store: keyring_core::mock::Store::new().expect("mock store"),
    }
}

/// Make the next operation on `account` fail the way a locked keychain does.
fn lock_next_operation(backend: &OsBackend, account: &str) {
    backend
        .entry(account)
        .expect("entry")
        .as_any()
        .downcast_ref::<keyring_core::mock::Cred>()
        .expect("mock credential")
        .set_error(KeyringError::NoStorageAccess(platform("locked")));
}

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
    let problem = error.problem;
    let hint = error.hint;
    assert!(problem.contains("not in the OS keychain"), "{problem}");
    assert!(hint.contains("servo secret set"), "{hint}");
}

#[test]
fn every_keychain_failure_says_what_happened_without_echoing_what_it_carried() {
    let leak = "sk-must-not-appear";
    let cases = [
        (
            KeyringError::PlatformFailure(platform(leak)),
            "could not complete",
        ),
        (
            KeyringError::BadStoreFormat(leak.to_owned()),
            "could not complete",
        ),
        (
            KeyringError::BadEncoding(leak.as_bytes().to_vec()),
            "is not UTF-8",
        ),
        (
            KeyringError::BadDataFormat(leak.as_bytes().to_vec(), platform(leak)),
            "unexpected data format",
        ),
        (
            KeyringError::TooLong("secret".to_owned(), 2560),
            "too long for the OS keychain (secret limit 2560)",
        ),
        (
            KeyringError::Invalid("user".to_owned(), leak.to_owned()),
            "rejected the secret (user is invalid)",
        ),
        (
            KeyringError::Ambiguous(Vec::new()),
            "more than one keychain entry",
        ),
        (KeyringError::NoDefaultStore, "no keychain store"),
        (
            KeyringError::NotSupportedByStore(leak.to_owned()),
            "does not support",
        ),
    ];
    for (keyring, expected) in cases {
        let error = map_keyring_error(keyring);
        assert!(error.problem.contains(expected), "{}", error.problem);
        assert!(!error.hint.is_empty(), "{}", error.problem);
        assert!(!error.problem.contains(leak), "{}", error.problem);
        assert!(!error.hint.contains(leak), "{}", error.hint);
    }
}

#[test]
fn the_os_backend_keeps_each_account_under_the_servo_service() {
    let backend = mock_os_backend();
    backend
        .set("servo-agent/provider/openai", "sk-value")
        .expect("set");

    let entry = Entry::new_in_store(&backend.store, "servo-agent", "servo-agent/provider/openai")
        .expect("entry");
    assert_eq!(entry.get_password().expect("stored"), "sk-value");
    assert_eq!(
        backend.get("servo-agent/provider/openai").expect("get"),
        Some("sk-value".to_owned())
    );
    assert!(
        backend
            .remove("servo-agent/provider/openai")
            .expect("remove")
    );
    assert_eq!(
        backend.get("servo-agent/provider/openai").expect("get"),
        None
    );
}

#[test]
fn an_absent_keychain_entry_is_not_an_error() {
    let backend = mock_os_backend();
    assert_eq!(backend.get("servo-agent/absent").expect("get"), None);
    assert!(!backend.remove("servo-agent/absent").expect("remove"));
}

#[test]
fn a_locked_keychain_is_never_reported_as_an_absent_entry() {
    let backend = mock_os_backend();
    let account = "servo-agent/provider/openai";
    backend.set(account, "sk-value").expect("set");

    lock_next_operation(&backend, account);
    assert!(matches!(
        backend.get(account),
        Err(KeyringError::NoStorageAccess(_))
    ));
    lock_next_operation(&backend, account);
    assert!(matches!(
        backend.set(account, "sk-new"),
        Err(KeyringError::NoStorageAccess(_))
    ));
    lock_next_operation(&backend, account);
    assert!(matches!(
        backend.remove(account),
        Err(KeyringError::NoStorageAccess(_))
    ));
    assert_eq!(
        backend.get(account).expect("get"),
        Some("sk-value".to_owned()),
        "a refused write or removal changes nothing"
    );
}

#[test]
fn debug_output_names_the_keychain_vendor_only() {
    let backend = mock_os_backend();
    backend.set("servo-agent/name", "sk-value").expect("set");
    let text = format!("{backend:?}");
    assert!(text.contains("Mock store"), "{text}");
    assert!(!text.contains("sk-value"), "{text}");
}

#[cfg(feature = "fixtures")]
#[test]
fn the_fixture_backend_persists_across_instances() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("nested").join("keychain.json");
    FixtureBackend::new(path.clone())
        .set("servo-agent/a", "first")
        .expect("set");

    let reopened = FixtureBackend::new(path);
    assert_eq!(
        reopened.get("servo-agent/a").expect("get"),
        Some("first".to_owned())
    );
    assert!(reopened.remove("servo-agent/a").expect("remove"));
    assert_eq!(reopened.get("servo-agent/a").expect("get"), None);
}

#[cfg(feature = "fixtures")]
#[test]
fn an_unused_fixture_backend_is_empty_and_writes_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("keychain.json");
    let backend = FixtureBackend::new(path.clone());
    assert_eq!(backend.get("servo-agent/a").expect("get"), None);
    assert!(!backend.remove("servo-agent/a").expect("remove"));
    assert!(!path.exists());
}

#[cfg(feature = "fixtures")]
#[test]
fn a_corrupt_fixture_file_is_an_error_and_is_not_overwritten() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("keychain.json");
    std::fs::write(&path, "not json").expect("write");
    let backend = FixtureBackend::new(path.clone());
    assert!(matches!(
        backend.set("servo-agent/a", "value"),
        Err(KeyringError::PlatformFailure(_))
    ));
    assert_eq!(std::fs::read_to_string(&path).expect("read"), "not json");
}

#[cfg(feature = "fixtures")]
#[test]
fn an_unwritable_fixture_location_is_an_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let parent = dir.path().join("file");
    std::fs::write(&parent, "").expect("write");
    let backend = FixtureBackend::new(parent.join("keychain.json"));
    assert!(matches!(
        backend.set("servo-agent/a", "value"),
        Err(KeyringError::PlatformFailure(_))
    ));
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
        Err(servo_agent_plugin_sdk::Error::Secret { problem, hint }) => {
            assert!(!problem.is_empty(), "a failure names what happened");
            assert!(!hint.is_empty(), "a failure says how to fix it");
        }
        Err(other) => panic!("a keychain failure must be a two-line secret error: {other}"),
    }
}
