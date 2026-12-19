//! The one error type that crosses the plugin boundary.

use std::fmt;

/// A `Result` whose error is the harness-wide [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What an endpoint's error body says went wrong, as far as it says.
///
/// Every field is optional because endpoints disagree on which they send. The
/// strings are kept as the endpoint wrote them, so a rule that keys on one
/// (`insufficient_quota`, `context_length_exceeded`) matches the endpoint's own
/// spelling rather than a servo-defined enum that would go stale.
///
/// Non-exhaustive so a later field does not break a plugin that builds one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApiError {
    /// The error's `type`.
    pub kind: Option<String>,
    /// The error's `code`.
    pub code: Option<String>,
    /// The request parameter the error blames, when it names one.
    pub param: Option<String>,
}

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

    /// Whether the endpoint refused for want of quota or credit.
    ///
    /// Only a 429 can say so: the code lives in the same error body as a plain
    /// rate limit, and the status is what makes the difference between the two
    /// worth reading.
    pub fn is_quota(&self) -> bool {
        const QUOTA: &str = "insufficient_quota";
        self.status() == Some(429)
            && self.api_error().is_some_and(|api_error| {
                api_error.code.as_deref() == Some(QUOTA) || api_error.kind.as_deref() == Some(QUOTA)
            })
    }

    /// Whether the endpoint refused the request for being longer than the
    /// model's context window.
    pub fn is_context_length(&self) -> bool {
        self.api_error()
            .is_some_and(|api_error| api_error.code.as_deref() == Some("context_length_exceeded"))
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
            api_error: None,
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
            api_error: None,
        };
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
    fn display_names_the_kind_before_the_detail() {
        assert_eq!(
            Error::Status {
                status: 429,
                message: "slow down".into(),
                retry_after_ms: None,
                api_error: None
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

    fn rate_limited(api_error: Option<Box<ApiError>>) -> Error {
        Error::Status {
            status: 429,
            message: String::new(),
            retry_after_ms: None,
            api_error,
        }
    }

    fn api_error(kind: Option<&str>, code: Option<&str>) -> Option<Box<ApiError>> {
        Some(Box::new(ApiError {
            kind: kind.map(str::to_owned),
            code: code.map(str::to_owned),
            ..ApiError::default()
        }))
    }

    /// An exhausted quota stays exhausted, so trying again only spends the
    /// retries and delays the message that says what to do.
    #[test]
    fn a_429_for_an_exhausted_quota_is_not_retried() {
        let by_code = rate_limited(api_error(None, Some("insufficient_quota")));
        let by_kind = rate_limited(api_error(Some("insufficient_quota"), None));
        assert!(!by_code.is_retryable());
        assert!(!by_kind.is_retryable());
        assert!(by_code.is_quota());
        assert!(by_kind.is_quota());
    }

    #[test]
    fn any_other_429_is_still_retried() {
        assert!(rate_limited(None).is_retryable());
        assert!(rate_limited(Some(Box::default())).is_retryable());
        assert!(
            rate_limited(api_error(Some("requests"), Some("rate_limit_exceeded"))).is_retryable()
        );
        assert!(!rate_limited(None).is_quota());
    }

    /// The quota code on another status says nothing about pacing: only a 429
    /// is a rate limit that could have been transient.
    #[test]
    fn a_quota_code_on_a_server_error_does_not_change_the_status_rule() {
        let status = |status| Error::Status {
            status,
            message: String::new(),
            retry_after_ms: None,
            api_error: api_error(None, Some("insufficient_quota")),
        };
        assert!(status(503).is_retryable());
        assert!(!status(403).is_retryable());
        assert!(!status(503).is_quota());
    }

    #[test]
    fn a_context_length_rejection_is_named_by_its_code() {
        let over = Error::Status {
            status: 400,
            message: "too long".into(),
            retry_after_ms: None,
            api_error: api_error(
                Some("invalid_request_error"),
                Some("context_length_exceeded"),
            ),
        };
        assert!(over.is_context_length());
        assert!(!over.is_retryable());

        let other = Error::Status {
            status: 400,
            message: "bad".into(),
            retry_after_ms: None,
            api_error: api_error(Some("invalid_request_error"), Some("invalid_value")),
        };
        assert!(!other.is_context_length());
        assert!(!rate_limited(None).is_context_length());
        assert!(!Error::Connect("refused".into()).is_context_length());
    }

    #[test]
    fn the_api_error_does_not_change_how_a_status_prints() {
        let error = Error::Status {
            status: 429,
            message: "slow down".into(),
            retry_after_ms: None,
            api_error: api_error(Some("x"), Some("insufficient_quota")),
        };
        assert_eq!(error.to_string(), "HTTP 429: slow down");
    }

    /// Every fallible function in the workspace returns this by value, and the
    /// lint that guards that (`result_large_err`) fires at 128 bytes once an
    /// error holds another error, as the shell's does. The api error is boxed to
    /// stay clear of it.
    #[test]
    fn an_error_stays_small_enough_to_hold_inside_another() {
        assert!(
            std::mem::size_of::<Error>() <= 64,
            "{} bytes",
            std::mem::size_of::<Error>()
        );
    }
}
