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
