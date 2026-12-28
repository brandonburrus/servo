//! What a plugin asks of its host, and what the host asks of a plugin's hook,
//! as data.
//!
//! These are the parameters and results only. No transport carries them yet, so
//! a plugin linked into the build keeps calling the traits they mirror:
//! [`METHOD_SESSION_CONTEXT`] and the other `session.*` methods are the session
//! handle's, and the `ui.*` methods are the frontend's.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::protocol::{
    ContextEdit, ContextInfo, HookPoint, MsgId, PickItem, SessionId, SessionView,
};

/// Ask for what the session's context holds.
pub const METHOD_SESSION_CONTEXT: &str = "session.context";
/// Ask for the text of named context messages.
pub const METHOD_SESSION_CONTEXT_TEXT: &str = "session.context_text";
/// Record an edit of the session's context.
pub const METHOD_SESSION_EDIT_CONTEXT: &str = "session.edit_context";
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
/// Run a plugin's hook at one point.
pub const METHOD_HOOK_CALL: &str = "hook.call";

/// The parameters of [`METHOD_SESSION_CONTEXT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionContextParams {
    pub session_id: SessionId,
}

impl SessionContextParams {
    #[must_use]
    pub fn new(session_id: SessionId) -> Self {
        Self { session_id }
    }
}

/// The result of [`METHOD_SESSION_CONTEXT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ContextResult {
    pub context: ContextInfo,
}

impl ContextResult {
    #[must_use]
    pub fn new(context: ContextInfo) -> Self {
        Self { context }
    }
}

/// The parameters of [`METHOD_SESSION_CONTEXT_TEXT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ContextTextParams {
    pub session_id: SessionId,
    /// The messages to read, by the ids a context report names.
    pub msg_ids: Vec<MsgId>,
}

impl ContextTextParams {
    #[must_use]
    pub fn new(session_id: SessionId, msg_ids: Vec<MsgId>) -> Self {
        Self {
            session_id,
            msg_ids,
        }
    }
}

/// The result of [`METHOD_SESSION_CONTEXT_TEXT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ContextTextResult {
    pub text: String,
}

impl ContextTextResult {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

/// The parameters of [`METHOD_SESSION_EDIT_CONTEXT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct EditContextParams {
    pub session_id: SessionId,
    pub edit: ContextEdit,
}

impl EditContextParams {
    #[must_use]
    pub fn new(session_id: SessionId, edit: ContextEdit) -> Self {
        Self { session_id, edit }
    }
}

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

/// The parameters of [`METHOD_HOOK_CALL`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct HookCallParams {
    pub session_id: SessionId,
    pub point: HookPoint,
    /// What happened, in the shape the point gives it.
    pub event: Value,
    /// What the hook can read about the session.
    pub view: SessionView,
}

impl HookCallParams {
    #[must_use]
    pub fn new(session_id: SessionId, point: HookPoint, event: Value, view: SessionView) -> Self {
        Self {
            session_id,
            point,
            event,
            view,
        }
    }
}

#[cfg(test)]
mod tests;
