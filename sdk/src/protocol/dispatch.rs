//! The dispatcher protocol: how a `servo` shim on `PATH` reaches the process
//! that owns its session.
//!
//! Schema: `spec/tech/protocols.md#dispatcher-protocol`. One connection carries
//! one invocation. The shim sends `command.invoke`, the server answers with any
//! number of `command.output` notifications and exactly one response.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

/// The only JSON-RPC version servo writes, and the only one it accepts.
pub const VERSION: &str = "2.0";

/// The shim's request: run a hosted command.
pub const METHOD_INVOKE: &str = "command.invoke";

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

/// What a finished invocation reports back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvokeResult {
    /// The command's exit status.
    pub exit_code: i32,
}

/// One `command.output` chunk: a base64 slice of one stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputParams {
    /// Which stream the chunk belongs to.
    pub stream: Stream,
    /// Base64 of the bytes, so arbitrary output survives JSON.
    pub data_b64: String,
}

/// The two streams a command writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    /// The command's stdout, forwarded to the shim's.
    Stdout,
    /// The command's stderr, forwarded to the shim's.
    Stderr,
}

/// The `error` half of a [`Response`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    /// One of [`Refusal::code`].
    pub code: i32,
    /// One line for the shim's stderr.
    pub message: String,
}

impl RpcError {
    /// The error this refusal is sent as.
    #[must_use]
    pub fn new(refusal: Refusal, message: impl Into<String>) -> Self {
        Self {
            code: refusal.code(),
            message: message.into(),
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
mod tests {
    use super::*;

    /// The shim and the server are two processes, so every message here is read
    /// back from the JSON it would travel as.
    #[test]
    fn a_request_survives_the_wire() {
        let request = Request {
            jsonrpc: version(),
            id: 1,
            method: METHOD_INVOKE.to_owned(),
            params: InvokeParams {
                token: "t".to_owned(),
                name: "hello".to_owned(),
                argv: vec!["world".to_owned()],
                cwd: "/work".to_owned(),
                env: BTreeMap::from([("SERVO_SESSION_ID".to_owned(), "s".to_owned())]),
                stdin_b64: Some("aGk=".to_owned()),
            },
        };
        let text = serde_json::to_string(&request).unwrap();
        assert_eq!(
            serde_json::from_str::<Request<InvokeParams>>(&text).unwrap(),
            request
        );
        assert!(text.starts_with(r#"{"jsonrpc":"2.0","id":1,"method":"command.invoke""#));
    }

    /// An empty invocation omits what it does not carry, so the request a shim
    /// sends for `hello` is three fields rather than eight.
    #[test]
    fn an_invocation_omits_what_it_does_not_carry() {
        let text = serde_json::to_string(&InvokeParams::new("t", "hello")).unwrap();
        assert_eq!(
            text,
            r#"{"token":"t","name":"hello","argv":[],"cwd":"","env":{}}"#
        );
    }

    #[test]
    fn a_refusal_carries_a_code_and_an_exit_status() {
        assert_eq!(Refusal::Unauthorized.code(), -32001);
        assert_eq!(Refusal::Unauthorized.exit_code(), 126);
        assert_eq!(Refusal::UnknownCommand.exit_code(), 127);
        assert_eq!(Refusal::Failed.exit_code(), 1);
        assert_eq!(Refusal::Busy.exit_code(), 75);
    }

    /// A response reads back as the refusal it carries, including one this build
    /// does not know: an unknown error is still an error.
    #[test]
    fn a_response_reports_its_refusal() {
        let response: Response<InvokeResult> = Response {
            jsonrpc: version(),
            id: 1,
            result: None,
            error: Some(RpcError::new(Refusal::Busy, "a turn is running")),
        };
        let text = serde_json::to_string(&response).unwrap();
        assert!(!text.contains("result"));
        let read = serde_json::from_str::<Response<InvokeResult>>(&text).unwrap();
        assert_eq!(read.refusal(), Some(Refusal::Busy));
        assert_eq!(read.error.unwrap().to_string(), "a turn is running");

        let unknown: Response<InvokeResult> = serde_json::from_str(
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32099,"message":"?"}}"#,
        )
        .unwrap();
        assert_eq!(unknown.refusal(), Some(Refusal::Malformed));
    }
}
