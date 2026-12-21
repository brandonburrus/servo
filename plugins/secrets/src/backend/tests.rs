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
