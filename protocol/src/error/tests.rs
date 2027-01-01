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
        api_error: Some(Box::new(ApiError {
            kind: Some("rate_limit_error".into()),
            code: Some("rate_limit_exceeded".into()),
            ..ApiError::default()
        })),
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
        api_error: Some(Box::new(ApiError {
            kind: Some("insufficient_quota".into()),
            code: Some("insufficient_quota".into()),
            ..ApiError::default()
        })),
    };
    assert!(!error.is_retryable());
    assert_eq!(error.code(), Some("insufficient_quota"));
    let context = Error::Status {
        status: 400,
        message: "too long".into(),
        retry_after_ms: None,
        api_error: Some(Box::new(ApiError {
            kind: Some("invalid_request_error".into()),
            code: Some("context_length_exceeded".into()),
            param: Some("messages".into()),
            ..ApiError::default()
        })),
    };
    assert!(context.is_context_length());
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
    assert!(wide.is_context_length());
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
    assert!(rate_limited(api_error(Some("requests"), Some("rate_limit_exceeded"))).is_retryable());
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

/// Google has no credit left at a 402, which is never a rate limit.
#[test]
fn a_402_with_the_quota_code_is_an_exhausted_quota() {
    let status = |api_error| Error::Status {
        status: 402,
        message: String::new(),
        retry_after_ms: None,
        api_error,
    };
    let quota = status(api_error(None, Some("insufficient_quota")));
    assert!(quota.is_quota());
    assert!(!quota.is_retryable());
    assert!(!status(None).is_quota());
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
/// stay clear of it; the widest variant is `Plugin`, with its three strings.
#[test]
fn an_error_stays_small_enough_to_hold_inside_another() {
    assert!(
        std::mem::size_of::<Error>() <= 80,
        "{} bytes",
        std::mem::size_of::<Error>()
    );
}

fn stated(status: u16, kind: &str) -> Error {
    Error::Status {
        status,
        message: String::new(),
        retry_after_ms: None,
        api_error: Some(Box::new(ApiError {
            error_kind: Some(ErrorKind::new(kind)),
            ..ApiError::default()
        })),
    }
}

#[test]
fn a_kind_the_provider_stated_is_read_back() {
    let error = stated(503, ErrorKind::OVERLOADED);
    assert_eq!(
        error.error_kind().map(ErrorKind::as_str),
        Some("overloaded")
    );
    assert_eq!(error.code(), None);
    assert_eq!(rate_limited(None).error_kind(), None);
    assert_eq!(Error::Connect("refused".into()).error_kind(), None);
}

/// What the log calls a failure and what is done about it cannot disagree.
#[test]
fn a_stated_quota_or_context_length_is_acted_on_like_one_the_code_names() {
    let quota = stated(429, ErrorKind::QUOTA);
    assert!(quota.is_quota());
    assert!(!quota.is_retryable());
    assert!(stated(400, ErrorKind::CONTEXT_LENGTH).is_context_length());

    let limited = stated(429, ErrorKind::RATE_LIMIT);
    assert!(!limited.is_quota());
    assert!(!limited.is_context_length());
    assert!(limited.is_retryable());
}

/// A surface in another process asks an error the same questions as one in this process.
#[test]
fn an_error_answers_the_same_on_the_other_side_of_the_wire() {
    let said = |kind: &str, param: Option<&str>| {
        Some(Box::new(ApiError {
            kind: Some(kind.to_owned()),
            code: Some("some_code".to_owned()),
            param: param.map(str::to_owned),
            error_kind: Some(ErrorKind::new(ErrorKind::CONTEXT_LENGTH)),
        }))
    };
    let status = |status, retry_after_ms, api_error| Error::Status {
        status,
        message: "no".to_owned(),
        retry_after_ms,
        api_error,
    };
    for error in [
        status(429, Some(7_000), None),
        status(402, None, api_error(None, Some("insufficient_quota"))),
        status(429, None, api_error(None, Some("insufficient_quota"))),
        status(400, None, said("invalid_request", Some("effort"))),
        status(500, None, None),
        Error::Plugin {
            plugin: "jobs".to_owned(),
            point: Some("turn_start".to_owned()),
            message: "it broke".to_owned(),
        },
        Error::Plugin {
            plugin: "jobs".to_owned(),
            point: None,
            message: "it broke".to_owned(),
        },
        Error::Secret {
            problem: "locked".to_owned(),
            hint: "unlock it".to_owned(),
        },
        Error::Invalid("no".to_owned()),
        Error::Connect("refused".to_owned()),
        Error::Other("no".to_owned()),
        Error::Hinted {
            problem: "no".to_owned(),
            hint: "ask again".to_owned(),
        },
    ] {
        let line = serde_json::to_string(&error.envelope()).unwrap();
        let read: ErrorEnvelope = serde_json::from_str(&line).unwrap();
        assert_eq!(Error::from(read), error, "{line}");
    }
}
