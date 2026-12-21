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

#[test]
fn codes_are_stable_wire_strings_and_unknown_serde_values_are_other() {
    let cases = [
        (Error::Connect("x".into()), ErrorCode::Connect, "connect"),
        (Error::Timeout("x".into()), ErrorCode::Timeout, "timeout"),
        (Error::Invalid("x".into()), ErrorCode::Invalid, "invalid"),
        (Error::Other("x".into()), ErrorCode::Other, "other"),
    ];
    for (error, kind, wire) in cases {
        assert_eq!(error.kind(), kind);
        assert_eq!(kind.as_str(), wire);
        assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{wire}\""));
    }
    let future: ErrorCode = serde_json::from_str("\"budget_exhausted\"").unwrap();
    assert_eq!(future, ErrorCode::Other);
}

#[test]
fn envelopes_redact_secret_problem_and_hint_without_losing_them() {
    let error = Error::Secret {
        problem: "keychain unavailable".into(),
        hint: "unlock the login keychain".into(),
    };
    let envelope = error.envelope();
    assert_eq!(envelope.code, ErrorCode::Secret);
    assert_eq!(envelope.message, "keychain unavailable");
    assert_eq!(envelope.hint.as_deref(), Some("unlock the login keychain"));
    assert!(!envelope.retryable);
    assert_eq!(envelope.status, None);

    let error = Error::Plugin {
        plugin: "hello".into(),
        point: Some("tool_before".into()),
        message: "denied".into(),
    };
    assert_eq!(error.kind(), ErrorCode::Plugin);
    assert_eq!(error.to_string(), "plugin hello at tool_before: denied");
    assert_eq!(
        Error::Plugin {
            plugin: "hello".into(),
            point: None,
            message: "denied".into(),
        }
        .to_string(),
        "plugin hello: denied"
    );
}

#[test]
fn provider_errors_round_trip_through_the_wide_error_and_refused_maps_to_status() {
    for error in [
        ProviderError::Connect("dns".into()),
        ProviderError::Timeout("read".into()),
        ProviderError::Status {
            status: 503,
            message: "busy".into(),
            retry_after_ms: Some(20),
            error_type: Some("server_error".into()),
            code: Some("overloaded".into()),
            param: Some("messages".into()),
        },
        ProviderError::Stream("cut".into()),
        ProviderError::Decode("bad".into()),
    ] {
        let wide: Error = error.clone().into();
        assert_eq!(ProviderError::try_from(wide).unwrap(), error);
        assert_eq!(error.envelope().code, error.kind());
        assert_eq!(error.envelope().retryable, error.is_retryable());
    }

    let refused = ProviderError::Refused {
        code: "context_length_exceeded".into(),
        message: "too long".into(),
    };
    assert_eq!(refused.kind(), ErrorCode::ProviderRefused);
    assert_eq!(refused.envelope().code, ErrorCode::ProviderRefused);
    assert_eq!(refused.code(), Some("context_length_exceeded"));
    assert_eq!(refused.error_type(), Some("context_length_exceeded"));
    assert!(!refused.is_retryable());
    let wide: Error = refused.into();
    assert_eq!(wide.kind(), ErrorCode::ProviderStatus);
    assert_eq!(wide.status(), Some(400));
    assert!(wide.is_context_length_exceeded());
    assert!(ProviderError::try_from(Error::Process("x".into())).is_err());
}

#[test]
fn session_secret_and_plugin_errors_convert_and_redact() {
    let session: Error = SessionError::Locked("held".into()).into();
    assert_eq!(session.kind(), ErrorCode::Locked);
    assert_eq!(
        SessionError::try_from(session).unwrap(),
        SessionError::Locked("held".into())
    );
    assert_eq!(
        Error::from(SessionError::Refused("bad".into())).kind(),
        ErrorCode::Invalid
    );
    assert!(SessionError::try_from(Error::Other("x".into())).is_err());

    let secret = SecretError {
        problem: "missing".into(),
        hint: "set it".into(),
    };
    assert_eq!(format!("{secret:?}"), "SecretError([redacted])");
    assert_eq!(format!("{secret}"), "missing (set it)");
    assert_eq!(
        Error::from(secret.clone()),
        Error::Secret {
            problem: "missing".into(),
            hint: "set it".into(),
        }
    );
    assert_eq!(
        SecretError::try_from(Error::from(secret)).unwrap(),
        SecretError {
            problem: "missing".into(),
            hint: "set it".into(),
        }
    );

    let plugin = PluginError {
        plugin: "hello".into(),
        point: None,
        message: "boom".into(),
    };
    let wide: Error = plugin.clone().into();
    assert_eq!(PluginError::try_from(wide).unwrap(), plugin);
    assert_eq!(plugin.to_string(), "plugin hello: boom");
}
