//! How the answer of a headless run fits the schema the run was given.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// The checked answer of a run: its value, or why it does not fit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AnswerResult {
    /// Whether the answer fits the schema.
    pub valid: bool,
    /// The answer, when it fits. An answer of `null` is one too.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub value: Option<Value>,
    /// Why it does not fit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<AnswerError>,
    /// What the model said instead, when it does not fit: empty when it said nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

impl AnswerResult {
    #[must_use]
    pub fn fits(value: Value) -> Self {
        Self {
            valid: true,
            value: Some(value),
            errors: Vec::new(),
            answer: None,
        }
    }

    #[must_use]
    pub fn misfit(errors: Vec<AnswerError>, answer: impl Into<String>) -> Self {
        Self {
            valid: false,
            value: None,
            errors,
            answer: Some(answer.into()),
        }
    }
}

/// One reason an answer does not fit its schema.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AnswerError {
    /// Where in the answer, as a JSON Pointer. Empty for the whole of it.
    pub path: String,
    pub message: String,
}

impl AnswerError {
    #[must_use]
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for AnswerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !self.path.is_empty() {
            write!(f, "at {}: ", self.path)?;
        }
        f.write_str(&self.message)
    }
}

/// Reads a `null` that is there as a value, where an `Option` reads it as none.
fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

#[cfg(test)]
mod tests;
