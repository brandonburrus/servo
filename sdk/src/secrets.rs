//! The secrets seam: storing values a plugin should not put in config, and
//! redacting secrets before the model sees them.
//!
//! Storage is a contribution, not a core dependency: a build without the
//! secrets plugin still runs, and only a provider or command that needs a
//! stored value notices it is missing. Redaction is a contribution too, so a
//! host that never links one sees content unchanged.

use std::fmt;
use std::sync::{Arc, OnceLock};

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

/// The prefix that every account of the keychain carries, and that a name may have.
pub const SECRET_PREFIX: &str = "servo-agent/";

/// The most bytes in the name of a secret.
const LONGEST_NAME: usize = 200;

/// The name of a stored secret, as every part of Servo compares it: without the
/// [`SECRET_PREFIX`] that a person may write before it.
///
/// Whoever takes a name from a config, a command or a file makes one of these first, so that a
/// check of the name and the lookup in the store speak of the same secret.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SecretName(String);

/// Whose a secret is, by its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SecretOwner {
    /// `mcp/`: what a login to an MCP server left. Only the MCP plugin reads and writes it.
    McpLogin,
    /// `github/`: the GitHub sign-in. Only the GitHub plugin reads and writes it.
    GitHub,
    /// `provider/`: the key of a model provider, which the owner stores.
    Provider,
    /// Anything else, which the owner stores for a use of their own.
    Other,
}

impl SecretName {
    /// The name that `written` stands for: 1 to 200 letters, digits, `.`, `_`, `-` and `/`,
    /// after one optional [`SECRET_PREFIX`]. `None` for anything else, a second prefix
    /// included.
    #[must_use]
    pub fn parse(written: &str) -> Option<Self> {
        let name = written.strip_prefix(SECRET_PREFIX).unwrap_or(written);
        let fits = (1..=LONGEST_NAME).contains(&name.len())
            && !name.starts_with(SECRET_PREFIX)
            && !name.starts_with('/')
            && !name.ends_with('/')
            && !name.contains("//")
            && name
                .bytes()
                .all(|at| at.is_ascii_alphanumeric() || b"._-/".contains(&at));
        fits.then(|| Self(name.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn owner(&self) -> SecretOwner {
        match self.0.split_once('/') {
            Some(("mcp", _)) => SecretOwner::McpLogin,
            Some(("github", _)) => SecretOwner::GitHub,
            Some(("provider", _)) => SecretOwner::Provider,
            _ => SecretOwner::Other,
        }
    }

    /// Whether only the plugin that made it may use it, so that no config can name it and
    /// `servo secret set` does not store it.
    #[must_use]
    pub fn is_reserved(&self) -> bool {
        matches!(self.owner(), SecretOwner::McpLogin | SecretOwner::GitHub)
    }

    /// The account of the keychain.
    #[must_use]
    pub fn account(&self) -> String {
        format!("{SECRET_PREFIX}{}", self.0)
    }
}

impl fmt::Display for SecretName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A plugin's way to the build's secret store after it has registered.
///
/// A plugin registers before the secrets plugin may have, and reads a value only
/// later, when a command runs or a connection opens. The handle is filled once the
/// whole set is registered, so [`store`](Self::store) is empty only when no enabled
/// plugin contributed a store. A reload builds a fresh set and a fresh handle.
#[derive(Clone, Default)]
pub struct SecretsHandle {
    cell: Arc<OnceLock<Option<Arc<dyn SecretStore>>>>,
}

impl SecretsHandle {
    /// A handle with nothing behind it yet.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The store behind the handle, or `None` when the build has none or the set is
    /// still registering.
    #[must_use]
    pub fn store(&self) -> Option<Arc<dyn SecretStore>> {
        self.cell.get().and_then(Clone::clone)
    }

    /// Whether the store behind the handle is currently blocked waiting for the
    /// user, as described by [`SecretStore::waiting_for_user`].
    #[must_use]
    pub fn waiting_for_user(&self) -> bool {
        self.store().is_some_and(|store| store.waiting_for_user())
    }
}

/// The host's writable end of a [`SecretsHandle`].
///
/// Only the host holds this; a plugin is given the read-only handle from
/// [`handle`](Self::handle), so one plugin cannot replace the build's secret
/// store behind another's back. A reload builds a fresh slot and handle.
#[derive(Clone, Default)]
#[cfg(any(feature = "host", test))]
pub struct SecretsSlot {
    cell: Arc<OnceLock<Option<Arc<dyn SecretStore>>>>,
}

#[cfg(any(feature = "host", test))]
impl fmt::Debug for SecretsSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretsSlot")
            .field("provided", &self.cell.get().is_some())
            .finish()
    }
}

#[cfg(any(feature = "host", test))]
impl SecretsSlot {
    /// A slot with nothing behind it yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The read-only handle to give the registry and, through it, plugins.
    #[must_use]
    pub fn handle(&self) -> SecretsHandle {
        SecretsHandle {
            cell: Arc::clone(&self.cell),
        }
    }

    /// Fill the store. The host calls this once, after every plugin registered;
    /// a second call is ignored.
    pub fn provide(&self, store: Option<Arc<dyn SecretStore>>) {
        let _ = self.cell.set(store);
    }
}

impl PartialEq for SecretsHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cell, &other.cell)
    }
}

impl Eq for SecretsHandle {}

impl fmt::Debug for SecretsHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretsHandle")
            .field("store", &self.store().map(|store| store.id().to_owned()))
            .finish()
    }
}

/// Text with occurrences of secrets replaced, and how many were replaced.
///
/// Holds only the rewritten text and a count. It never carries the matched
/// value, its prefix, or the line around it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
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

    /// The redacted `text`, after `count` replacements.
    #[must_use]
    pub fn new(text: impl Into<String>, count: usize) -> Self {
        Self {
            text: text.into(),
            count,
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
#[non_exhaustive]
pub struct StreamRedaction {
    /// The redacted prefix, empty when nothing is safe to emit yet.
    pub text: String,
    /// How many input bytes the prefix consumed.
    pub consumed: usize,
}

impl StreamRedaction {
    /// The redacted `text` standing for the first `consumed` bytes of input.
    #[must_use]
    pub fn new(text: impl Into<String>, consumed: usize) -> Self {
        Self {
            text: text.into(),
            consumed,
        }
    }
}

/// A stored secret's logical name and when it was last written.
///
/// The store returns these from [`SecretStore::list`]; values are never part of
/// an entry. A store that cannot report a time leaves `updated_at` absent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct SecretEntry {
    pub name: String,
    /// RFC 3339 UTC timestamp of the last write, when the store records one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

impl SecretEntry {
    /// A secret with no recorded update time.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            updated_at: None,
        }
    }

    with_fields!(with_updated_at => updated_at: Option<String>);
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
    /// none; a store caches values resolved by `get` and `set`, evicts them on
    /// `remove`, and returns the cached values here. Returning none loses
    /// exact-match redaction for secrets the redactor does not recognize on
    /// its own.
    fn known_values(&self) -> Vec<String> {
        Vec::new()
    }

    /// Whether an operation against a backing store is currently blocked asking
    /// the user to unlock it or approve access, such as an OS keychain prompt.
    ///
    /// A surface polls this to show why progress is waiting. It reads in-process
    /// state only: it must never contact the backend or prompt. The default
    /// reports no wait.
    fn waiting_for_user(&self) -> bool {
        false
    }
}

/// A stateful, bounded redaction pass for text arriving over time.
///
/// Implementations must not retain an unbounded tail: after some limit they
/// either resolve the open construct or withhold the rest of the field rather
/// than leaking it or growing memory with the input.
pub trait RedactionStream: Send {
    /// Feed more text and return the prefix that is safe to show now.
    fn push(&mut self, text: &str) -> String;

    /// End the field, returning anything still buffered that is safe to show.
    fn finish(&mut self) -> String;

    /// Whether this stream is still withholding a construct, even if its
    /// pending buffer is currently empty (for example, skipping a secret).
    fn holding(&self) -> bool {
        false
    }

    /// Whether this stream has replaced or withheld any secret so far.
    fn changed(&self) -> bool {
        false
    }

    /// Whether an operation against a backing store is currently blocked asking
    /// the user to unlock it or approve access, such as an OS keychain prompt.
    ///
    /// A surface polls this to show why progress is waiting. It reads in-process
    /// state only: it must never contact the backend or prompt. The default
    /// reports no wait.
    fn waiting_for_user(&self) -> bool {
        false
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

    /// A bounded stateful stream for repeated chunks of one field, when this
    /// redactor can offer one. `None` asks the host to bound hold-back itself.
    fn bounded_stream(&self, known: &[String]) -> Option<Box<dyn RedactionStream>> {
        let _ = known;
        None
    }
}

#[cfg(test)]
mod tests;
