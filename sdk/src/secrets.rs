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

    /// Every logical entry this store holds, sorted by name.
    fn list(&self) -> Result<Vec<SecretEntry>>;

    /// Current values for exact-match redaction, fetched once each.
    ///
    /// Stores that keep an index can override this to avoid the `list` and
    /// per-entry `get` round trips the default makes.
    fn known_values(&self) -> Vec<String> {
        let Ok(entries) = self.list() else {
            return Vec::new();
        };
        entries
            .into_iter()
            .filter_map(|entry| self.get(&entry.name).ok().flatten())
            .map(|value| value.expose_secret().to_owned())
            .collect()
    }

    /// Refresh the cached values used by [`known_values`](Self::known_values)
    /// for the next operation.
    ///
    /// Stores whose backend calls can block should override this to do the
    /// reads off the async runtime. The default refreshes nothing because the
    /// default `known_values` reads fresh on every call.
    async fn refresh_known_values(&self) {}

    /// Values a hook should redact against right now.
    ///
    /// The host refreshes stores at operation boundaries; a hook invoked
    /// directly can use this to load an uninitialized snapshot once.
    async fn prepared_known_values(&self) -> Vec<String> {
        self.known_values()
    }
}

/// A plugin that scrubs secrets from text before the model sees it.
///
/// `known` is the values the host's store currently holds, for exact matching
/// in addition to whatever formats the redactor recognizes on its own.
pub trait Redactor: Send + Sync + 'static {
    /// Stable identifier for this redactor, for diagnostics.
    fn id(&self) -> &str;

    /// Replace secret occurrences in `text`, reporting only the count.
    fn redact(&self, text: &str, known: &[String]) -> Redaction;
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
}
