//! What everything that goes on with a backup model says when it cannot.
//!
//! The contract is `spec/tech/provider-setup.md#backup-models`. A session's own backups
//! are in `core/src/session/backup.rs`.

use servo_agent_plugin_sdk::Error;

/// Why a backup model is passed over when a limit on cost could not count it.
pub(crate) const NO_PRICE: &str = "a cost limit is set, and its price is not known";

/// `error`, with why no backup model could be used instead: `unusable` names each one.
pub(crate) fn no_backup_worked(error: Error, unusable: &[String]) -> Error {
    let note = format!("No backup model worked: {}", unusable.join("; "));
    with_note(error, &note)
}

/// `error`, with `note` after what it says.
pub(crate) fn with_note(error: Error, note: &str) -> Error {
    let noted = |message: String| {
        let message = message.trim_end().trim_end_matches('.');
        format!("{message}. {note}")
    };
    match error {
        Error::Connect(message) => Error::Connect(noted(message)),
        Error::Timeout(message) => Error::Timeout(noted(message)),
        Error::Stream(message) => Error::Stream(noted(message)),
        Error::Status {
            status,
            message,
            retry_after_ms,
            api_error,
        } => Error::Status {
            status,
            message: noted(message),
            retry_after_ms,
            api_error,
        },
        // Only one of the kinds above is worth another model.
        other => other,
    }
}

/// Why a model whose window is `window` tokens cannot be asked something, when that
/// `holds` more.
pub(crate) fn too_small(window: Option<u64>, holds: u64) -> Option<String> {
    let window = window.filter(|window| *window < holds)?;
    Some(format!(
        "its context window is {window} tokens, and this takes about {holds}"
    ))
}
