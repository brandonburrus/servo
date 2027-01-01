//! What a session and the program that has some of its commands say to each other.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// This client runs the commands that the session's description has as its tools, for as long as
/// it is connected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OfferCommands {}

/// Run one command in the program of this client. Its arguments fit the schema.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunCommand {
    /// What a [`CancelCommand`] names it by.
    pub call: u64,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subcommand: Option<String>,
    pub arguments: Map<String, Value>,
}

impl RunCommand {
    #[must_use]
    pub fn new(
        call: u64,
        command: impl Into<String>,
        subcommand: Option<String>,
        arguments: Map<String, Value>,
    ) -> Self {
        Self {
            call,
            command: command.into(),
            subcommand,
            arguments,
        }
    }
}

/// What a command of a program came to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CommandDone {
    /// What the model reads.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Whether it failed, so that the command exits with `1`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_error: bool,
}

impl CommandDone {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
        }
    }

    #[must_use]
    pub fn failed(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
        }
    }
}

/// Nobody waits for this call any more: stop it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CancelCommand {
    pub call: u64,
}

impl CancelCommand {
    #[must_use]
    pub fn new(call: u64) -> Self {
        Self { call }
    }
}
