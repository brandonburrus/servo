//! The one error type that crosses the plugin boundary.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::protocol::ErrorKind;

/// A `Result` whose error is the harness-wide [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What an endpoint's error body says went wrong, as far as it says.
///
/// Every field is optional because endpoints disagree on which they send. The
/// endpoint's strings are kept as the endpoint wrote them, so a rule that keys on one
/// (`insufficient_quota`, `context_length_exceeded`) matches the endpoint's own
/// spelling rather than a servo-defined enum that would go stale.
///
/// Non-exhaustive so a later field does not break a plugin that builds one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
#[non_exhaustive]
pub struct ApiError {
    /// The error's `type`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The error's `code`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The request parameter the error blames, when it names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    /// The kind of failure this is, in the words the log uses for every API.
    ///
    /// The provider states it, because only the provider can read its API's own
    /// codes. Without it the log records `quota` or `context_length` where the
    /// strings above say so, and `http_status` otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<ErrorKind>,
}

/// What an endpoint calls a 429 that waiting does not end.
const QUOTA: &str = "insufficient_quota";

/// Everything a provider, executor, or session handle can fail with.
///
/// The variants are coarse on purpose: the retry wrapper only needs to know
/// whether trying again could help, and the transcript only records a kind.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The endpoint could not be reached at all (DNS, TCP, TLS, refused).
    Connect(String),
    /// The request or a read did not finish in time.
    Timeout(String),
    /// The endpoint answered with a status outside 2xx.
    Status {
        /// The HTTP status the endpoint returned.
        status: u16,
        /// The body, truncated by the provider to something worth showing.
        message: String,
        /// The `Retry-After` the endpoint sent, in milliseconds.
        ///
        /// A provider fills this in when the response carries one, whether the
        /// endpoint wrote it in milliseconds, in seconds, or as an HTTP date; the
        /// retry wrapper treats it as the earliest time worth trying again, which
        /// is how a rate-limited endpoint paces its own retries.
        retry_after_ms: Option<u64>,
        /// What the body's `error` object said, when it had one.
        ///
        /// It lets a rule tell a permanent failure from a transient one that
        /// shares a status: a 429 for an exhausted quota is not a rate limit.
        /// Boxed because three strings inline would grow every `Error`, and so
        /// every `Result` in the workspace, past what clippy's
        /// `result_large_err` accepts.
        api_error: Option<Box<ApiError>>,
    },
    /// The response stream broke, or ended before it was complete.
    Stream(String),
    /// A response body or tool-call argument string was not decodable.
    Decode(String),
    /// Spawning, signalling, or waiting on a child process failed.
    Process(String),
    /// The request was rejected before any work happened.
    Invalid(String),
    /// A session was asked to answer a turn it is itself in the middle of.
    ///
    /// The handle a command is invoked with drives the session that is running
    /// that command, so a turn asked of it would have to wait for the turn that is
    /// waiting for it. The command gets its own answer instead: a child session is
    /// the way to ask for another turn.
    Reentrant(String),
    /// A session is held by another process, which is the only one that may write it.
    ///
    /// The log of a session has one writer: two processes appending to it would
    /// interleave turns that never answered each other. The message names the
    /// session and how to get back to the process that holds it.
    Locked(String),
    /// A secret could not be read, written, or removed.
    ///
    /// Kept in the two-line shape a person acts on: what failed, and what to do
    /// about it. A diagnostic never carries a secret value.
    Secret {
        /// What failed.
        problem: String,
        /// What to do about it.
        hint: String,
    },
    /// A plugin failed, attributed to the plugin and optionally the point or
    /// command where it failed.
    Plugin {
        /// The plugin id.
        plugin: String,
        /// The point or command where it failed, when known.
        point: Option<String>,
        /// Safe explanation.
        message: String,
    },
    /// Something is under way that this would get in the way of.
    Busy(String),
    /// There is nothing here to do this to.
    NotAvailable(String),
    /// Anything that does not fit the variants above.
    Other(String),
    /// A failure of no other class, with what to do about it kept apart from what failed.
    /// Its wire code is [`ErrorCode::Other`].
    Hinted {
        /// What failed.
        problem: String,
        /// What to do about it.
        hint: String,
    },
}

impl Error {
    /// The human-readable explanation without the wire kind prefix.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::Connect(what)
            | Self::Timeout(what)
            | Self::Stream(what)
            | Self::Decode(what)
            | Self::Process(what)
            | Self::Invalid(what)
            | Self::Reentrant(what)
            | Self::Locked(what)
            | Self::Busy(what)
            | Self::NotAvailable(what)
            | Self::Other(what) => what,
            Self::Status { message, .. } => message,
            Self::Secret { problem, .. } | Self::Hinted { problem, .. } => problem,
            Self::Plugin { message, .. } => message,
        }
    }

    /// What to do about it, when the error carries that apart from [`Error::message`].
    #[must_use]
    pub fn hint(&self) -> Option<&str> {
        match self {
            Self::Secret { hint, .. } | Self::Hinted { hint, .. } => Some(hint),
            _ => None,
        }
    }

    /// The endpoint's `Retry-After`, when it sent one.
    pub fn retry_after(&self) -> Option<std::time::Duration> {
        match self {
            Self::Status {
                retry_after_ms: Some(ms),
                ..
            } => Some(std::time::Duration::from_millis(*ms)),
            _ => None,
        }
    }

    /// The status the endpoint answered with, when it answered at all.
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Status { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// The provider error envelope's `type`, when it sent one.
    pub fn error_type(&self) -> Option<&str> {
        self.api_error()?.kind.as_deref()
    }

    /// The provider error envelope's `code`, when it sent one.
    pub fn code(&self) -> Option<&str> {
        self.api_error()?.code.as_deref()
    }

    /// The parameter the provider error envelope blamed, when it named one.
    pub fn param(&self) -> Option<&str> {
        self.api_error()?.param.as_deref()
    }

    /// The kind of failure the provider said this is, when it said.
    pub fn error_kind(&self) -> Option<&ErrorKind> {
        self.api_error()?.error_kind.as_ref()
    }

    fn is_stated(&self, kind: &str) -> bool {
        self.error_kind()
            .is_some_and(|stated| stated.as_str() == kind)
    }

    /// The stable wire classification for this error.
    #[must_use]
    pub fn kind(&self) -> ErrorCode {
        match self {
            Self::Connect(_) => ErrorCode::Connect,
            Self::Timeout(_) => ErrorCode::Timeout,
            Self::Status { .. } => ErrorCode::ProviderStatus,
            Self::Stream(_) => ErrorCode::Stream,
            Self::Decode(_) => ErrorCode::Decode,
            Self::Process(_) => ErrorCode::Process,
            Self::Invalid(_) => ErrorCode::Invalid,
            Self::Reentrant(_) => ErrorCode::Reentrant,
            Self::Locked(_) => ErrorCode::Locked,
            Self::Secret { .. } => ErrorCode::Secret,
            Self::Plugin { .. } => ErrorCode::Plugin,
            Self::Busy(_) => ErrorCode::Busy,
            Self::NotAvailable(_) => ErrorCode::NotAvailable,
            Self::Other(_) | Self::Hinted { .. } => ErrorCode::Other,
        }
    }

    /// A serializable, secret-free view for logs and wire responses.
    #[must_use]
    pub fn envelope(&self) -> ErrorEnvelope {
        let (message, hint) = match self {
            Self::Secret { problem, hint } | Self::Hinted { problem, hint } => {
                (problem.clone(), Some(hint.clone()))
            }
            other => (other.to_string(), None),
        };
        ErrorEnvelope {
            hint,
            status: self.status(),
            retry_after_ms: match self {
                Self::Status { retry_after_ms, .. } => *retry_after_ms,
                _ => None,
            },
            api_error: self.api_error().cloned().map(Box::new),
            plugin: match self {
                Self::Plugin { plugin, point, .. } => {
                    Some(Box::new(FailedPlugin::new(plugin, point.clone())))
                }
                _ => None,
            },
            ..ErrorEnvelope::new(self.kind(), message, self.is_retryable())
        }
    }

    /// Whether the endpoint refused for want of quota or credit.
    ///
    /// Either the provider stated that kind, or a 429 or a 402 says so in its
    /// code or type. No other status can: the code lives in the same error body
    /// as a plain rate limit, and the status is what makes the difference between
    /// the two worth reading.
    pub fn is_quota(&self) -> bool {
        self.is_stated(ErrorKind::QUOTA)
            || matches!(self.status(), Some(402 | 429))
                && self.api_error().is_some_and(|api_error| {
                    api_error.code.as_deref() == Some(QUOTA)
                        || api_error.kind.as_deref() == Some(QUOTA)
                })
    }

    /// Whether the endpoint refused the request for being longer than the
    /// model's context window. The meter reads this as the over-limit signal
    /// rather than guessing from the status.
    pub fn is_context_length(&self) -> bool {
        const TOO_LONG: &str = "context_length_exceeded";
        self.is_stated(ErrorKind::CONTEXT_LENGTH)
            || self.code() == Some(TOO_LONG)
            || self.error_type() == Some(TOO_LONG)
    }

    /// Whether the endpoint rejected reasoning that was sent back to it, so the
    /// same request without that reasoning could succeed. A provider whose API
    /// says this only in words sets the code itself.
    pub fn is_thinking_rejected(&self) -> bool {
        self.code() == Some("invalid_thinking")
    }

    fn api_error(&self) -> Option<&ApiError> {
        match self {
            Self::Status { api_error, .. } => api_error.as_deref(),
            _ => None,
        }
    }
    /// Whether retrying the same request could succeed.
    ///
    /// This is the whole contract the retry wrapper uses, so it lives on the
    /// error rather than in the wrapper: a provider knows which of its failures
    /// are permanent. 429 and the 5xx family are transient server-side
    /// conditions; 408 and 409 are the client-side timeouts and conflicts that
    /// the OpenAI-compatible endpoints return for the same reason. A 429 that
    /// says the quota is exhausted is the exception: it only stops when someone
    /// adds credit.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Connect(_) | Self::Timeout(_) | Self::Stream(_) => true,
            Self::Status { status, .. } => {
                (matches!(status, 408 | 409 | 429) || (500..=599).contains(status))
                    && !self.is_quota()
            }
            Self::Decode(_)
            | Self::Process(_)
            | Self::Invalid(_)
            | Self::Reentrant(_)
            | Self::Locked(_)
            | Self::Secret { .. }
            | Self::Plugin { .. }
            | Self::Busy(_)
            | Self::NotAvailable(_)
            | Self::Other(_)
            | Self::Hinted { .. } => false,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(what) => write!(f, "Connect: {what}"),
            Self::Timeout(what) => write!(f, "Timeout: {what}"),
            Self::Status {
                status, message, ..
            } => write!(f, "HTTP {status}: {message}"),
            Self::Stream(what) => write!(f, "Stream: {what}"),
            Self::Decode(what) => write!(f, "Decode: {what}"),
            Self::Process(what) => write!(f, "Process: {what}"),
            Self::Invalid(what) => write!(f, "Invalid: {what}"),
            Self::Reentrant(what) => write!(f, "Reentrant: {what}"),
            Self::Locked(what) => write!(f, "Locked: {what}"),
            Self::Secret { problem, hint } | Self::Hinted { problem, hint } => {
                write!(f, "{problem} ({hint})")
            }
            Self::Plugin {
                plugin,
                point: Some(point),
                message,
            } => write!(f, "plugin {plugin} at {point}: {message}"),
            Self::Plugin {
                plugin,
                point: None,
                message,
            } => write!(f, "plugin {plugin}: {message}"),
            Self::Busy(what) | Self::NotAvailable(what) | Self::Other(what) => {
                write!(f, "{what}")
            }
        }
    }
}

impl std::error::Error for Error {}

/// A stable, wire-facing classification for an [`Error`].
///
/// Unlike the Rust enum it is open to new variants without breaking existing
/// matches: consumers serialize the code and keep the message for people.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ErrorCode {
    /// Endpoint unreachable.
    Connect,
    /// Deadline exceeded.
    Timeout,
    /// Provider returned a non-success status.
    ProviderStatus,
    /// Provider refused the request before sending it.
    ProviderRefused,
    /// Stream broke or ended early.
    Stream,
    /// Body or arguments did not decode.
    Decode,
    /// Child process failure.
    Process,
    /// Request rejected before work.
    Invalid,
    /// Turn asked within its own turn.
    Reentrant,
    /// Session writer lock held elsewhere.
    Locked,
    /// Secret-store failure.
    Secret,
    /// Plugin failure.
    Plugin,
    /// An app named a session that it does not have open.
    NotOpen,
    /// An app has as many of these under way as it may.
    TooMany,
    /// There is no session by that name.
    NotFound,
    /// Something is there already.
    Exists,
    /// Servo keeps it from being read.
    Denied,
    /// It is not any more as it was read.
    Changed,
    /// It takes a project that its owner trusts as it is.
    Untrusted,
    /// Something is under way that this would get in the way of.
    Busy,
    /// It is off, not installed, or not for whoever asked.
    NotAvailable,
    /// Unclassified failure, including codes from a newer peer.
    #[serde(other)]
    Other,
}

impl ErrorCode {
    /// The JSON-RPC server code this error is returned as.
    ///
    /// A refusal the dispatcher owns keeps its reserved code; every other
    /// failure is a generic command failure.
    #[must_use]
    pub const fn json_rpc_code(self) -> i32 {
        match self {
            Self::Invalid | Self::ProviderRefused => -32600,
            Self::Locked => -32004,
            _ => -32003,
        }
    }

    /// The stable wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connect => "connect",
            Self::Timeout => "timeout",
            Self::ProviderStatus => "provider_status",
            Self::ProviderRefused => "provider_refused",
            Self::Stream => "stream",
            Self::Decode => "decode",
            Self::Process => "process",
            Self::Invalid => "invalid",
            Self::Reentrant => "reentrant",
            Self::Locked => "locked",
            Self::Secret => "secret",
            Self::Plugin => "plugin",
            Self::NotOpen => "not_open",
            Self::TooMany => "too_many",
            Self::NotFound => "not_found",
            Self::Exists => "exists",
            Self::Denied => "denied",
            Self::Changed => "changed",
            Self::Untrusted => "untrusted",
            Self::Busy => "busy",
            Self::NotAvailable => "not_available",
            Self::Other => "other",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The serializable wire shape of an [`Error`].
///
/// Safe to log freely: it never carries a secret value. The code is serialized
/// as a string, so a future classification reads as an unknown string rather
/// than failing the log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ErrorEnvelope {
    /// Stable classification.
    pub code: ErrorCode,
    /// Human-readable explanation, already safe to record.
    pub message: String,
    /// What the person can do about it, when the error knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Whether retrying the same operation could help.
    pub retryable: bool,
    /// HTTP status, for a provider refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// The earliest time worth another try, when the provider named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
    /// What the provider said of its refusal, beside the message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_error: Option<Box<ApiError>>,
    /// The plugin that failed, for a failure of one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<Box<FailedPlugin>>,
}

/// Which plugin an [`ErrorEnvelope`] is of, and where it failed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FailedPlugin {
    pub id: String,
    /// The point or command, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<String>,
}

impl FailedPlugin {
    #[must_use]
    pub fn new(id: impl Into<String>, point: Option<String>) -> Self {
        Self {
            id: id.into(),
            point,
        }
    }

    /// What the printed error starts with.
    fn prefix(&self) -> String {
        match &self.point {
            Some(point) => format!("plugin {} at {point}: ", self.id),
            None => format!("plugin {}: ", self.id),
        }
    }
}

impl ErrorEnvelope {
    /// An envelope that says only this much.
    #[must_use]
    pub fn new(code: ErrorCode, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
            retryable,
            status: None,
            retry_after_ms: None,
            api_error: None,
            plugin: None,
        }
    }

    /// The same envelope with what can be done about it.
    #[must_use]
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

impl From<ErrorEnvelope> for Error {
    /// The error on this side of the wire, which answers what it did on the other.
    fn from(envelope: ErrorEnvelope) -> Self {
        let ErrorEnvelope {
            code,
            message,
            hint,
            retryable,
            status,
            retry_after_ms,
            api_error: said,
            plugin,
        } = envelope;
        // The message is the printed error, which names its class first.
        let bare = |class: &str| message.strip_prefix(class).unwrap_or(&message).to_owned();
        let error = match code {
            ErrorCode::Connect => Self::Connect(bare("Connect: ")),
            ErrorCode::Timeout => Self::Timeout(bare("Timeout: ")),
            ErrorCode::Stream => Self::Stream(bare("Stream: ")),
            ErrorCode::Decode => Self::Decode(bare("Decode: ")),
            ErrorCode::Process => Self::Process(bare("Process: ")),
            ErrorCode::Invalid => Self::Invalid(bare("Invalid: ")),
            ErrorCode::Reentrant => Self::Reentrant(bare("Reentrant: ")),
            ErrorCode::Locked => Self::Locked(bare("Locked: ")),
            ErrorCode::Secret => Self::Secret {
                problem: message.clone(),
                hint: hint.unwrap_or_default(),
            },
            ErrorCode::ProviderStatus if status.is_some() => {
                let status = status.unwrap_or_default();
                Self::Status {
                    status,
                    message: bare(&format!("HTTP {status}: ")),
                    retry_after_ms,
                    // The one reason a 429 is not worth another try, where nothing is said.
                    api_error: match status {
                        429 if !retryable && said.is_none() => {
                            api_error(None, Some(QUOTA.to_owned()), None)
                        }
                        _ => said,
                    },
                }
            }
            ErrorCode::Busy => Self::Busy(message.clone()),
            ErrorCode::NotAvailable => Self::NotAvailable(message.clone()),
            ErrorCode::Plugin if plugin.is_some() => {
                let plugin = plugin.map_or_else(|| FailedPlugin::new("", None), |plugin| *plugin);
                Self::Plugin {
                    message: bare(&plugin.prefix()),
                    plugin: plugin.id,
                    point: plugin.point,
                }
            }
            _ => match hint {
                Some(hint) if code == ErrorCode::Other => Self::Hinted {
                    problem: message.clone(),
                    hint,
                },
                _ => Self::Other(message.clone()),
            },
        };
        // A peer of another version may know that what this one would try again is final.
        if error.is_retryable() && !retryable {
            return Self::Other(message);
        }
        error
    }
}

/// The catalog of provider transport failures.
///
/// Providers construct this rather than the coarse [`Error`]; conversion into
/// [`Error`] keeps every existing caller source compatible.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProviderError {
    /// The endpoint could not be reached.
    Connect(String),
    /// The request or read exceeded its deadline.
    Timeout(String),
    /// The endpoint returned a non-success status.
    Status {
        /// HTTP status.
        status: u16,
        /// Body or error envelope text, already truncated.
        message: String,
        /// Server-directed delay before retrying.
        retry_after_ms: Option<u64>,
        /// Envelope `type`.
        error_type: Option<String>,
        /// Envelope `code`.
        code: Option<String>,
        /// Envelope parameter blamed.
        param: Option<String>,
    },
    /// The response stream broke mid-flight.
    Stream(String),
    /// The body or tool-call arguments did not decode.
    Decode(String),
    /// The provider refused the request before sending it (e.g. a context limit).
    Refused {
        /// Stable code such as `context_length_exceeded`.
        code: String,
        /// Safe explanation.
        message: String,
    },
}

impl ProviderError {
    /// The stable wire classification for this error.
    #[must_use]
    pub fn kind(&self) -> ErrorCode {
        match self {
            Self::Connect(_) => ErrorCode::Connect,
            Self::Timeout(_) => ErrorCode::Timeout,
            Self::Status { .. } => ErrorCode::ProviderStatus,
            Self::Stream(_) => ErrorCode::Stream,
            Self::Decode(_) => ErrorCode::Decode,
            Self::Refused { .. } => ErrorCode::ProviderRefused,
        }
    }

    /// A serializable, secret-free view for logs and wire responses.
    #[must_use]
    pub fn envelope(&self) -> ErrorEnvelope {
        ErrorEnvelope {
            status: self.status(),
            ..ErrorEnvelope::new(self.kind(), self.to_string(), self.is_retryable())
        }
    }

    /// Whether retrying the same request could succeed.
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Connect(_) | Self::Timeout(_) | Self::Stream(_) => true,
            Self::Status { status, .. } => {
                let permanent = *status == 429
                    && (self.code() == Some("insufficient_quota")
                        || self.error_type() == Some("insufficient_quota"));
                !permanent && (matches!(status, 408 | 409 | 429) || (500..=599).contains(status))
            }
            Self::Decode(_) | Self::Refused { .. } => false,
        }
    }

    /// The HTTP status when one was returned.
    #[must_use]
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Status { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// The provider envelope type when present.
    #[must_use]
    pub fn error_type(&self) -> Option<&str> {
        match self {
            Self::Status { error_type, .. } => error_type.as_deref(),
            Self::Refused { code, .. } => Some(code),
            _ => None,
        }
    }

    /// The provider envelope code when present.
    #[must_use]
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Status { code, .. } => code.as_deref(),
            Self::Refused { code, .. } => Some(code),
            _ => None,
        }
    }

    /// The provider envelope parameter when present.
    #[must_use]
    pub fn param(&self) -> Option<&str> {
        match self {
            Self::Status { param, .. } => param.as_deref(),
            _ => None,
        }
    }

    /// The server-directed retry delay when present.
    #[must_use]
    pub fn retry_after(&self) -> Option<std::time::Duration> {
        match self {
            Self::Status {
                retry_after_ms: Some(ms),
                ..
            } => Some(std::time::Duration::from_millis(*ms)),
            _ => None,
        }
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(what) => write!(f, "Connect: {what}"),
            Self::Timeout(what) => write!(f, "Timeout: {what}"),
            Self::Status {
                status, message, ..
            } => write!(f, "HTTP {status}: {message}"),
            Self::Stream(what) => write!(f, "Stream: {what}"),
            Self::Decode(what) => write!(f, "Decode: {what}"),
            Self::Refused { code, message } => write!(f, "{code}: {message}"),
        }
    }
}

impl std::error::Error for ProviderError {}

/// An [`ApiError`] for the parts an envelope gave, or none when it gave none.
fn api_error(
    kind: Option<String>,
    code: Option<String>,
    param: Option<String>,
) -> Option<Box<ApiError>> {
    (kind.is_some() || code.is_some() || param.is_some()).then(|| {
        Box::new(ApiError {
            kind,
            code,
            param,
            error_kind: None,
        })
    })
}

impl From<ProviderError> for Error {
    fn from(error: ProviderError) -> Self {
        match error {
            ProviderError::Connect(what) => Self::Connect(what),
            ProviderError::Timeout(what) => Self::Timeout(what),
            ProviderError::Status {
                status,
                message,
                retry_after_ms,
                error_type,
                code,
                param,
            } => Self::Status {
                status,
                message,
                retry_after_ms,
                api_error: api_error(error_type, code, param),
            },
            ProviderError::Stream(what) => Self::Stream(what),
            ProviderError::Decode(what) => Self::Decode(what),
            ProviderError::Refused { code, message } => Self::Status {
                status: 400,
                message,
                retry_after_ms: None,
                api_error: api_error(Some(code.clone()), Some(code), None),
            },
        }
    }
}

impl TryFrom<Error> for ProviderError {
    type Error = Error;

    fn try_from(error: Error) -> std::result::Result<Self, Self::Error> {
        match error {
            Error::Connect(what) => Ok(Self::Connect(what)),
            Error::Timeout(what) => Ok(Self::Timeout(what)),
            Error::Status {
                status,
                message,
                retry_after_ms,
                api_error,
            } => {
                let api_error = api_error.map(|boxed| *boxed).unwrap_or_default();
                Ok(Self::Status {
                    status,
                    message,
                    retry_after_ms,
                    error_type: api_error.kind,
                    code: api_error.code,
                    param: api_error.param,
                })
            }
            Error::Stream(what) => Ok(Self::Stream(what)),
            Error::Decode(what) => Ok(Self::Decode(what)),
            other => Err(other),
        }
    }
}

/// A session operation the caller was not allowed to perform.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SessionError {
    /// A turn was asked of the session inside its own turn.
    Reentrant(String),
    /// Another process holds the session's writer lock.
    Locked(String),
    /// A request was rejected before anything was committed.
    Refused(String),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reentrant(what) => write!(f, "Reentrant: {what}"),
            Self::Locked(what) => write!(f, "Locked: {what}"),
            Self::Refused(what) => write!(f, "Invalid: {what}"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<SessionError> for Error {
    fn from(error: SessionError) -> Self {
        match error {
            SessionError::Reentrant(what) => Self::Reentrant(what),
            SessionError::Locked(what) => Self::Locked(what),
            SessionError::Refused(what) => Self::Invalid(what),
        }
    }
}

impl TryFrom<Error> for SessionError {
    type Error = Error;

    fn try_from(error: Error) -> std::result::Result<Self, Self::Error> {
        match error {
            Error::Reentrant(what) => Ok(Self::Reentrant(what)),
            Error::Locked(what) => Ok(Self::Locked(what)),
            Error::Invalid(what) => Ok(Self::Refused(what)),
            other => Err(other),
        }
    }
}

/// A secret-store failure. Its `Debug` form is redacted so a careless `{:?}`
/// in a diagnostic cannot print backend detail.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SecretError {
    /// What failed.
    pub problem: String,
    /// What to do about it.
    pub hint: String,
}

impl SecretError {
    /// `problem`, with `hint` saying what to do about it.
    #[must_use]
    pub fn new(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: hint.into(),
        }
    }
}

impl fmt::Debug for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretError([redacted])")
    }
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.problem, self.hint)
    }
}

impl std::error::Error for SecretError {}

impl From<SecretError> for Error {
    fn from(error: SecretError) -> Self {
        Self::Secret {
            problem: error.problem,
            hint: error.hint,
        }
    }
}

impl TryFrom<Error> for SecretError {
    type Error = Error;

    fn try_from(error: Error) -> std::result::Result<Self, Self::Error> {
        match error {
            Error::Secret { problem, hint } => Ok(Self { problem, hint }),
            other => Err(other),
        }
    }
}

/// A plugin failure attributed to its plugin and the hook point, when known.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginError {
    /// The plugin id.
    pub plugin: String,
    /// The point or command where it failed.
    pub point: Option<String>,
    /// Safe explanation.
    pub message: String,
}

impl PluginError {
    /// A failure of `plugin` at no hook point.
    #[must_use]
    pub fn new(plugin: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            plugin: plugin.into(),
            point: None,
            message: message.into(),
        }
    }

    with_fields!(with_point => point: Option<String>);
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.point {
            Some(point) => write!(f, "plugin {} at {point}: {}", self.plugin, self.message),
            None => write!(f, "plugin {}: {}", self.plugin, self.message),
        }
    }
}

impl std::error::Error for PluginError {}

impl From<PluginError> for Error {
    fn from(error: PluginError) -> Self {
        Self::Plugin {
            plugin: error.plugin,
            point: error.point,
            message: error.message,
        }
    }
}

impl TryFrom<Error> for PluginError {
    type Error = Error;

    fn try_from(error: Error) -> std::result::Result<Self, Self::Error> {
        match error {
            Error::Plugin {
                plugin,
                point,
                message,
            } => Ok(Self {
                plugin,
                point,
                message,
            }),
            other => Err(other),
        }
    }
}

#[cfg(test)]
mod tests;
