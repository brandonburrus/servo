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

/// Ask the program of this client, where its agent has a hook.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunHook {
    /// What a [`CancelCommand`] names it by. Commands and hooks are counted together.
    pub call: u64,
    /// Whether it is about an agent that the session started, and not about the session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub subagent: bool,
    pub at: HookAt,
}

impl RunHook {
    #[must_use]
    pub fn new(call: u64, subagent: bool, at: HookAt) -> Self {
        Self { call, subagent, at }
    }
}

/// Where a hook of a program is asked, and about what.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "point", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookAt {
    /// Before a line of `bash` runs, and before anybody is asked about it.
    ToolBefore {
        line: String,
        /// What it does, in the model's words.
        about: String,
    },
    /// After it ran, and before the model reads what it printed.
    ToolAfter {
        /// Empty when it is not known.
        line: String,
        text: String,
        /// Absent for one that was stopped.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
    },
    /// Before a request goes to the model.
    ModelBefore {
        /// As `provider/model`.
        model: String,
        /// How many messages the request has.
        messages: u64,
    },
}

/// What a hook of a program says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "answer", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookAnswer {
    /// Go on as it is.
    Continue,
    /// Go on with this line, or have the model read this text.
    Change { text: String },
    /// Do not run the line, or end the run before the request.
    Refuse { reason: String },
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
