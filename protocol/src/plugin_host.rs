//! What a slash command that runs in the session asks of the surface it was typed in, as data.

use serde::{Deserialize, Serialize};

use crate::{PickItem, SessionId};

/// Record a warning in the session.
pub const METHOD_SESSION_WARN: &str = "session.warn";
/// Show the person a warning.
pub const METHOD_UI_WARN: &str = "ui.warn";
/// Send a turn as though the person typed it.
pub const METHOD_UI_SUBMIT: &str = "ui.submit";
/// Ask the person a free-form question.
pub const METHOD_UI_ASK: &str = "ui.ask";
/// Offer the person a list to choose from.
pub const METHOD_UI_PICK: &str = "ui.pick";

/// The parameters of [`METHOD_SESSION_WARN`] and [`METHOD_UI_WARN`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WarnParams {
    pub session_id: SessionId,
    pub message: String,
    /// A specific way to resolve the warning.
    pub hint: String,
}

impl WarnParams {
    #[must_use]
    pub fn new(session_id: SessionId, message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            session_id,
            message: message.into(),
            hint: hint.into(),
        }
    }
}

/// The parameters of [`METHOD_UI_SUBMIT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SubmitParams {
    pub session_id: SessionId,
    pub text: String,
    /// The line that the conversation shows for it, in place of the command's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
}

impl SubmitParams {
    #[must_use]
    pub fn new(session_id: SessionId, text: impl Into<String>) -> Self {
        Self {
            session_id,
            text: text.into(),
            line: None,
        }
    }

    with_fields!(with_line => line: Option<String>);
}

/// The parameters of [`METHOD_UI_ASK`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AskParams {
    pub session_id: SessionId,
    pub question: String,
}

impl AskParams {
    #[must_use]
    pub fn new(session_id: SessionId, question: impl Into<String>) -> Self {
        Self {
            session_id,
            question: question.into(),
        }
    }
}

/// The result of [`METHOD_UI_ASK`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AskResult {
    pub answer: String,
}

impl AskResult {
    #[must_use]
    pub fn new(answer: impl Into<String>) -> Self {
        Self {
            answer: answer.into(),
        }
    }
}

/// The parameters of [`METHOD_UI_PICK`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PickParams {
    pub session_id: SessionId,
    pub title: String,
    pub items: Vec<PickItem>,
}

impl PickParams {
    #[must_use]
    pub fn new(session_id: SessionId, title: impl Into<String>, items: Vec<PickItem>) -> Self {
        Self {
            session_id,
            title: title.into(),
            items,
        }
    }
}

/// The result of [`METHOD_UI_PICK`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PickResult {
    /// The row chosen, counted from zero; absent when the person backed out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
}

impl PickResult {
    #[must_use]
    pub fn new(index: Option<usize>) -> Self {
        Self { index }
    }
}

/// The result of a method that answers only that it was done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct EmptyResult {}

impl EmptyResult {
    #[must_use]
    pub fn new() -> Self {
        Self {}
    }
}

#[cfg(test)]
mod tests;
