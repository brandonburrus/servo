//! The dispatcher protocol: how a `servo` shim on `PATH` reaches the process
//! that owns its session.
//!
//! Schema: `spec/tech/protocols.md#dispatcher-protocol`. One connection carries
//! one invocation. The shim sends `command.invoke`, the server answers with any
//! number of `command.output` notifications and exactly one response.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{Error, ErrorCode, ErrorEnvelope};

/// The only JSON-RPC version servo writes, and the only one it accepts.
pub const VERSION: &str = "2.0";

/// The shim's request: run a hosted command.
pub const METHOD_INVOKE: &str = "command.invoke";

/// A request to name the session the socket belongs to, answered with the name
/// as it is stored.
pub const METHOD_SESSION_RENAME: &str = "session.rename";

/// A request to read a secret into the session before it is printed, so the
/// session redacts it (ADR-0074). The answer is empty.
pub const METHOD_SECRET_RESOLVED: &str = "secret.resolved";

/// The server's streamed output chunk.
pub const METHOD_OUTPUT: &str = "command.output";

/// How much stdin one request may carry.
///
/// The shim refuses to send more, so a command piping a file into a plugin fails
/// in the shim instead of growing the whole file in the session's memory.
pub const STDIN_LIMIT: usize = 8 * 1024 * 1024;

/// How much of one output stream travels in one `command.output` frame.
///
/// A command may write a buffer of any size in one call. Splitting it keeps the
/// shim's memory bounded by a frame rather than by the write, and lets output
/// reach the terminal while the rest of it is still being sent.
pub const OUTPUT_CHUNK: usize = 64 * 1024;

/// The most a request line may be before it is refused unread.
///
/// Base64 inflates stdin by a third and JSON escaping can inflate it again, so
/// this is `STDIN_LIMIT` with room for the envelope.
pub const REQUEST_LIMIT: usize = 16 * 1024 * 1024;

fn version() -> String {
    VERSION.to_owned()
}

/// Why a request did not produce output.
///
/// The codes are reserved numbers from the JSON-RPC server range, so a shim never
/// mistakes one of them for a transport failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal {
    /// The request was not the shape this protocol defines.
    Malformed,
    /// The token did not match the session's.
    Unauthorized,
    /// No command of that name is registered.
    UnknownCommand,
    /// The command ran and returned an error.
    Failed,
    /// The session is busy, or its socket is closed.
    Busy,
}

impl Refusal {
    /// The `error.code` this refusal is sent with.
    #[must_use]
    pub const fn code(self) -> i32 {
        match self {
            Self::Malformed => -32600,
            Self::Unauthorized => -32001,
            Self::UnknownCommand => -32002,
            Self::Failed => -32003,
            Self::Busy => -32004,
        }
    }

    /// The exit status the shim exits with, so a script sees the difference.
    #[must_use]
    pub const fn exit_code(self) -> i32 {
        match self {
            Self::Malformed | Self::Failed => 1,
            Self::Unauthorized => 126,
            Self::UnknownCommand => 127,
            Self::Busy => 75,
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "malformed",
            Self::Unauthorized => "unauthorized",
            Self::UnknownCommand => "unknown",
            Self::Failed => "failed",
            Self::Busy => "busy",
        })
    }
}

/// One JSON-RPC request: the shim's `command.invoke`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Request<P> {
    /// Always [`VERSION`].
    #[serde(default = "version")]
    pub jsonrpc: String,
    /// The shim's request id. The response repeats it.
    pub id: u64,
    /// [`METHOD_INVOKE`].
    pub method: String,
    /// The method's parameters.
    pub params: P,
}

/// One JSON-RPC notification: the server's `command.output`, which carries no id
/// and gets no reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Notification<P> {
    /// Always [`VERSION`].
    #[serde(default = "version")]
    pub jsonrpc: String,
    /// [`METHOD_OUTPUT`].
    pub method: String,
    /// The method's parameters.
    pub params: P,
}

/// The server's answer, carrying either `result` or `error`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Response<P> {
    /// Always [`VERSION`].
    #[serde(default = "version")]
    pub jsonrpc: String,
    /// The [`Request::id`] being answered.
    pub id: u64,
    /// Present when the invocation ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<P>,
    /// Present when it did not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

/// The `command.invoke` parameters: everything the server needs to run the
/// command without consulting the caller's environment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InvokeParams {
    /// The session's dispatcher token.
    pub token: String,
    /// The command name, as the shim on `PATH` was named.
    pub name: String,
    /// The arguments after the command name.
    #[serde(default)]
    pub argv: Vec<String>,
    /// The shim's working directory.
    #[serde(default)]
    pub cwd: String,
    /// The caller's environment; the session keeps `SERVO_*` and the invoked
    /// command's allowlisted names.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Base64 stdin, absent when the shim had none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdin_b64: Option<String>,
}

impl InvokeParams {
    /// Parameters for one invocation of `name`.
    #[must_use]
    pub fn new(token: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            name: name.into(),
            argv: Vec::new(),
            cwd: String::new(),
            env: BTreeMap::new(),
            stdin_b64: None,
        }
    }
}

/// The `session.rename` parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RenameParams {
    /// The session's dispatcher token.
    pub token: String,
    /// The name to give the session.
    pub title: String,
}

impl RenameParams {
    #[must_use]
    pub fn new(token: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            title: title.into(),
        }
    }
}

/// What `session.rename` answers with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RenameResult {
    /// The name as the session holds it: trimmed, cut, and redacted.
    pub title: String,
}

impl RenameResult {
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
        }
    }
}

/// The `secret.resolved` parameters. They carry the secret's name and never its
/// value: the session reads that from its own store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SecretResolvedParams {
    /// The session's dispatcher token.
    pub token: String,
    /// The secret's logical name, such as `provider/openai`.
    pub name: String,
}

impl SecretResolvedParams {
    #[must_use]
    pub fn new(token: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            name: name.into(),
        }
    }
}

/// What a finished invocation reports back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InvokeResult {
    /// The command's exit status.
    pub exit_code: i32,
}

impl InvokeResult {
    #[must_use]
    pub fn new(exit_code: i32) -> Self {
        Self { exit_code }
    }
}

/// One `command.output` chunk: a base64 slice of one stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OutputParams {
    /// Which stream the chunk belongs to.
    pub stream: Stream,
    /// Base64 of the bytes, so arbitrary output survives JSON.
    pub data_b64: String,
}

impl OutputParams {
    #[must_use]
    pub fn new(stream: Stream, data_b64: String) -> Self {
        Self { stream, data_b64 }
    }
}

/// The two streams a command writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Stream {
    /// The command's stdout, forwarded to the shim's.
    Stdout,
    /// The command's stderr, forwarded to the shim's.
    Stderr,
}

/// The `error` half of a [`Response`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RpcError {
    /// One of [`Refusal::code`].
    pub code: i32,
    /// One line for the shim's stderr.
    pub message: String,
    /// What a session said went wrong, when the failure is a session's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<ErrorEnvelope>,
}

impl RpcError {
    /// The error this refusal is sent as.
    #[must_use]
    pub fn new(refusal: Refusal, message: impl Into<String>) -> Self {
        Self {
            code: refusal.code(),
            message: message.into(),
            data: None,
        }
    }

    /// An error with a `code` of the protocol's own rather than a [`Refusal`]'s.
    #[must_use]
    pub fn with_code(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    /// The error a session's failure is sent as, which [`Error::from`] reads back.
    #[must_use]
    pub fn failed(error: &Error) -> Self {
        let data = error.envelope();
        Self {
            code: data.code.json_rpc_code(),
            message: data.message.clone(),
            data: Some(data),
        }
    }

    /// An error of the kind `code` that is no [`Error`] of a session, with what can be done
    /// about it.
    #[must_use]
    pub fn of(code: ErrorCode, message: impl Into<String>, hint: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            code: code.json_rpc_code(),
            message: message.clone(),
            data: Some(ErrorEnvelope {
                code,
                message,
                hint: Some(hint.into()),
                retryable: false,
                status: None,
            }),
        }
    }
}

impl From<RpcError> for Error {
    fn from(error: RpcError) -> Self {
        match error.data {
            Some(envelope) => envelope.into(),
            None => Self::Other(error.message),
        }
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl<P> Response<P> {
    /// The refusal this response carries, when it carries one.
    #[must_use]
    pub fn refusal(&self) -> Option<Refusal> {
        let code = self.error.as_ref()?.code;
        Some(match code {
            -32600 => Refusal::Malformed,
            -32001 => Refusal::Unauthorized,
            -32002 => Refusal::UnknownCommand,
            -32003 => Refusal::Failed,
            -32004 => Refusal::Busy,
            // An unknown code is still an error: the shim reports it and exits
            // nonzero rather than inventing success.
            _ => Refusal::Malformed,
        })
    }
}

#[cfg(test)]
mod tests;
