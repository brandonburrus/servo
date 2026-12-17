//! The secrets seam: storing values a plugin should not put in config, and
//! redacting secrets before the model sees them.
//!
//! Storage is a contribution, not a core dependency: a build without the
//! secrets plugin still runs, and only a provider or command that needs a
//! stored value notices it is missing. Redaction is a contribution too, so a
//! host that never links one sees content unchanged.

use std::fmt;

use async_trait::async_trait;
use serde::Serialize;

use crate::Result;

/// A secret value.
///
/// The wrapper exists so a value cannot be printed by accident: `Debug` is
/// redacted, there is no `Display` or `Serialize`, and reading the value takes
/// the explicit [`expose_secret`](SecretValue::expose_secret) call.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(String);

impl SecretValue {
    /// Wrap a value.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The value itself.
    #[must_use]
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Text with occurrences of secrets replaced, and how many were replaced.
///
/// Holds only the rewritten text and a count. It never carries the matched
/// value, its prefix, or the line around it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Redaction {
    /// The text after redaction.
    pub text: String,
    /// How many matches were replaced.
    pub count: usize,
}

impl Redaction {
    /// The unchanged text, with nothing matched.
    #[must_use]
    pub fn unchanged(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            count: 0,
        }
    }
}

/// A redacted prefix of streamed text that is safe to show while more chunks
/// may still arrive.
///
/// `consumed` is the number of bytes of the input the prefix covers. The caller
/// drops those bytes and hands the rest back with the next chunk, so a match
/// split across chunks is never emitted before it can be recognized.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamRedaction {
    /// The redacted prefix, empty when nothing is safe to emit yet.
    pub text: String,
    /// How many input bytes the prefix consumed.
    pub consumed: usize,
}

/// A stored secret's logical name and when it was last written.
///
/// The store returns these from [`SecretStore::list`]; values are never part of
/// an entry. A store that cannot report a time leaves `updated_at` absent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SecretEntry {
    pub name: String,
    /// RFC 3339 UTC timestamp of the last write, when the store records one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

/// A place named secrets are kept.
///
/// A plugin contributes one through [`Registry::secret_store`](crate::Registry::secret_store).
/// Names are logical names without a storage-specific prefix; the store owns
/// how they map to its backend. The host treats values as opaque.
#[async_trait]
pub trait SecretStore: Send + Sync + 'static {
    /// Stable identifier for this store, for diagnostics and listings.
    fn id(&self) -> &str;

    /// The value stored under `name`, or `None` when there is no such entry.
    fn get(&self, name: &str) -> Result<Option<SecretValue>>;

    /// Store `value` under `name`, replacing any existing entry.
    fn set(&self, name: &str, value: &SecretValue) -> Result<()>;

    /// Remove `name`, returning whether an entry existed.
    fn remove(&self, name: &str) -> Result<bool>;

    /// Indexed logical entries, sorted by name.
    ///
    /// Listing must not read backend values; an entry removed outside the
    /// store may remain listed until it is removed through the store or a
    /// lookup reports it absent.
    fn list(&self) -> Result<Vec<SecretEntry>>;

    /// Values already resolved by this store, for exact-match redaction.
    ///
    /// This must not read a backend or enumerate entries. The default returns
    /// none.
    ///
    /// # Breaking change from the eager contract
    ///
    /// The default used to enumerate [`list`](Self::list) and call
    /// [`get`](Self::get) for every entry, reading the whole store on startup.
    /// A store that relied on that must cache values resolved by `get` and
    /// `set`, evict them on `remove`, and return the cached values here.
    /// Returning none loses exact-match redaction for secrets the redactor does
    /// not recognize on its own.
    fn known_values(&self) -> Vec<String> {
        Vec::new()
    }

    /// Compatibility no-op retained for stores written against the old
    /// eager-refresh contract.
    async fn refresh_known_values(&self) {}

    /// Compatibility helper returning [`known_values`](Self::known_values)
    /// without loading anything.
    async fn prepared_known_values(&self) -> Vec<String> {
        self.known_values()
    }
}

/// A plugin that scrubs secrets from text before the model sees it.
///
/// `known` is the values the store or host has already resolved in this
/// process, for exact matching in addition to whatever formats the redactor
/// recognizes on its own.
pub trait Redactor: Send + Sync + 'static {
    /// Stable identifier for this redactor, for diagnostics.
    fn id(&self) -> &str;

    /// Replace secret occurrences in `text`, reporting only the count.
    fn redact(&self, text: &str, known: &[String]) -> Redaction;

    /// Redact and consume the longest prefix of `text` that is safe to stream
    /// now, holding back a tail that may still complete a match.
    ///
    /// The default holds everything: a redactor that cannot identify a safe
    /// boundary keeps text buffered until [`Redactor::redact`] sees the finished
    /// field.
    fn redact_stream(&self, text: &str, known: &[String]) -> StreamRedaction {
        let _ = (text, known);
        StreamRedaction::default()
    }
}

#[cfg(test)]
mod tests {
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

    #[tokio::test]
    async fn known_values_defaults_to_empty_without_touching_the_store() {
        assert!(NoProbeStore.known_values().is_empty());
        NoProbeStore.refresh_known_values().await;
        assert!(NoProbeStore.prepared_known_values().await.is_empty());
    }

    #[tokio::test]
    async fn compatibility_helpers_expose_only_already_resolved_values() {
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
        store.refresh_known_values().await;
        assert_eq!(
            store.prepared_known_values().await,
            vec!["resolved-value".to_owned()]
        );
        assert_eq!(store.0.load(Ordering::SeqCst), 1);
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
}
