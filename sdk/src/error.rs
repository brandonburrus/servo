//! The one error type that crosses the plugin boundary.

use std::fmt;

/// A `Result` whose error is the harness-wide [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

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
        /// A provider fills this in from `retry-after-ms`, whole seconds, or an
        /// HTTP-date; the retry wrapper treats it as the earliest time worth
        /// trying again, which is how a rate-limited endpoint paces its own
        /// retries.
        retry_after_ms: Option<u64>,
        /// The error envelope's `type`, when the endpoint sent one.
        error_type: Option<String>,
        /// The error envelope's `code`, when the endpoint sent one.
        code: Option<String>,
        /// The parameter the error envelope blamed, when it named one.
        param: Option<String>,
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
    /// Anything that does not fit the variants above.
    Other(String),
}

impl Error {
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
        match self {
            Self::Status { error_type, .. } => error_type.as_deref(),
            _ => None,
        }
    }

    /// The provider error envelope's `code`, when it sent one.
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Status { code, .. } => code.as_deref(),
            _ => None,
        }
    }

    /// The parameter the provider error envelope blamed, when it named one.
    pub fn param(&self) -> Option<&str> {
        match self {
            Self::Status { param, .. } => param.as_deref(),
            _ => None,
        }
    }

    /// Whether the endpoint refused the prompt for exceeding the model's
    /// context window. The meter can read this as the over-limit signal rather
    /// than guessing from the status.
    pub fn is_context_length_exceeded(&self) -> bool {
        self.code() == Some("context_length_exceeded")
            || self.error_type() == Some("context_length_exceeded")
    }

    /// Whether a status error is a permanent refusal even when its status is
    /// one that normally retries. A quota-exhausted 429 is paid out, not slow.
    fn is_permanent_status(&self) -> bool {
        matches!(self, Self::Status { status: 429, .. })
            && (self.code() == Some("insufficient_quota")
                || self.error_type() == Some("insufficient_quota"))
    }

    /// Whether retrying the same request could succeed.
    ///
    /// This is the whole contract the retry wrapper uses, so it lives on the
    /// error rather than in the wrapper: a provider knows which of its failures
    /// are permanent. 429 and the 5xx family are transient server-side
    /// conditions; 408 and 409 are the client-side timeouts and conflicts that
    /// the OpenAI-compatible endpoints return for the same reason.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Connect(_) | Self::Timeout(_) | Self::Stream(_) => true,
            Self::Status { status, .. } => {
                !self.is_permanent_status()
                    && (matches!(status, 408 | 409 | 429) || (500..=599).contains(status))
            }
            Self::Decode(_)
            | Self::Process(_)
            | Self::Invalid(_)
            | Self::Reentrant(_)
            | Self::Locked(_)
            | Self::Secret { .. }
            | Self::Other(_) => false,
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
            Self::Secret { problem, hint } => write!(f, "{problem} ({hint})"),
            Self::Other(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_failures_are_retryable() {
        assert!(Error::Connect("refused".into()).is_retryable());
        assert!(Error::Timeout("no bytes".into()).is_retryable());
        assert!(Error::Stream("closed".into()).is_retryable());
    }

    #[test]
    fn only_the_transient_statuses_are_retryable() {
        let status = |status| Error::Status {
            status,
            message: String::new(),
            retry_after_ms: None,
            error_type: None,
            code: None,
            param: None,
        };
        for retryable in [408, 409, 429, 500, 502, 503, 529, 599] {
            assert!(status(retryable).is_retryable(), "{retryable} should retry");
        }
        for permanent in [400, 401, 403, 404, 422, 600] {
            assert!(
                !status(permanent).is_retryable(),
                "{permanent} should not retry"
            );
        }
    }

    #[test]
    fn retry_after_is_carried_by_the_status_error() {
        let error = Error::Status {
            status: 429,
            message: String::new(),
            retry_after_ms: Some(2_500),
            error_type: Some("rate_limit_error".into()),
            code: Some("rate_limit_exceeded".into()),
            param: None,
        };
        assert_eq!(error.code(), Some("rate_limit_exceeded"));
        assert_eq!(error.error_type(), Some("rate_limit_error"));
        assert_eq!(error.param(), None);
        assert_eq!(
            error.retry_after(),
            Some(std::time::Duration::from_millis(2_500))
        );
        assert_eq!(error.status(), Some(429));
        assert_eq!(Error::Connect("refused".into()).retry_after(), None);
        assert_eq!(Error::Connect("refused".into()).status(), None);
    }

    #[test]
    fn a_bad_request_is_never_retried() {
        assert!(!Error::Decode("unexpected token".into()).is_retryable());
        assert!(!Error::Invalid("no model".into()).is_retryable());
        assert!(!Error::Process("spawn failed".into()).is_retryable());
        assert!(!Error::Other("unknown".into()).is_retryable());
        assert!(!Error::Reentrant("itself".into()).is_retryable());
        assert!(!Error::Locked("held by 4242".into()).is_retryable());
    }

    #[test]
    fn a_quota_exhausted_rate_limit_is_permanent_and_codes_are_readable() {
        let error = Error::Status {
            status: 429,
            message: "quota".into(),
            retry_after_ms: None,
            error_type: Some("insufficient_quota".into()),
            code: Some("insufficient_quota".into()),
            param: None,
        };
        assert!(!error.is_retryable());
        assert_eq!(error.code(), Some("insufficient_quota"));
        let context = Error::Status {
            status: 400,
            message: "too long".into(),
            retry_after_ms: None,
            error_type: Some("invalid_request_error".into()),
            code: Some("context_length_exceeded".into()),
            param: Some("messages".into()),
        };
        assert!(context.is_context_length_exceeded());
        assert_eq!(context.param(), Some("messages"));
        assert!(!context.is_retryable());
    }

    #[test]
    fn display_names_the_kind_before_the_detail() {
        assert_eq!(
            Error::Status {
                status: 429,
                message: "slow down".into(),
                retry_after_ms: None,
                error_type: None,
                code: None,
                param: None,
            }
            .to_string(),
            "HTTP 429: slow down"
        );
        assert_eq!(
            Error::Connect("refused".into()).to_string(),
            "Connect: refused"
        );
        assert_eq!(Error::Other("plain".into()).to_string(), "plain");
    }
}
