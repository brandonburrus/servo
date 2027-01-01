//! A secret value, which never prints itself.

use std::fmt;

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

#[cfg(test)]
mod tests;
