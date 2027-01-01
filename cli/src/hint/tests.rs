use servo_agent_plugin_sdk::ErrorKind;

use super::*;

fn context() -> Context {
    Context {
        provider: "gw".to_owned(),
        api: "chat_completions".to_owned(),
        base_url: "https://gw.example/openai/v1".to_owned(),
        key: KeyHint::Env("GW_API_KEY".to_owned()),
    }
}

fn hint(kind: &str, status: Option<u16>) -> String {
    model_error(kind, status, &context()).expect("a hint")
}

#[test]
fn a_wrong_path_points_at_the_base_url_that_decided_it() {
    let hint = hint("http_status", Some(404));
    assert!(hint.contains("providers.gw.base_url"), "{hint}");
    assert!(hint.contains("https://gw.example/openai/v1"), "{hint}");
}

/// Each API has its own path, and a missing model is a 404 on some of them.
#[test]
fn a_wrong_path_names_the_path_of_the_api_in_use() {
    for (api, path) in [
        ("chat_completions", "/chat/completions"),
        ("messages", "/messages"),
        ("responses", "/responses"),
        ("generate_content", "/models"),
        ("interactions", "/interactions"),
    ] {
        let context = Context {
            api: api.to_owned(),
            ..context()
        };
        let hint = model_error("invalid_request", Some(404), &context).expect("a hint");
        assert!(hint.contains(&format!("own {path} begins")), "{hint}");
        assert!(hint.contains("model"), "{hint}");
    }
    let plugin = Context {
        api: "acme".to_owned(),
        ..context()
    };
    let hint = model_error("invalid_request", Some(404), &plugin).expect("a hint");
    assert!(hint.contains("providers.gw.base_url"), "{hint}");
    assert!(!hint.contains("/chat/completions"), "{hint}");
}

#[test]
fn a_rejected_key_names_the_variable_and_not_the_key() {
    let hint = hint("http_status", Some(401));
    assert!(hint.contains("$GW_API_KEY"), "{hint}");
    assert!(hint.contains("providers.gw.api_key_env"), "{hint}");
    assert!(!hint.contains("sk-"), "{hint}");
}

#[test]
fn a_rejected_keychain_key_names_the_secret_and_the_command() {
    let mut context = context();
    context.key = KeyHint::Secret {
        name: "provider/gw".to_owned(),
        default: true,
    };
    let hint = model_error("http_status", Some(401), &context).expect("a hint");
    assert!(hint.contains("providers.gw.api_key_secret"), "{hint}");
    assert!(hint.contains("provider/gw"), "{hint}");
    assert!(hint.contains("servo secret set provider/gw"), "{hint}");

    context.key = KeyHint::Secret {
        name: "team/gw".to_owned(),
        default: false,
    };
    let hint = model_error("http_status", Some(403), &context).expect("a hint");
    assert!(hint.contains("team/gw"), "{hint}");
    assert!(hint.contains("servo secret set team/gw"), "{hint}");
}

#[test]
fn a_body_the_endpoint_refuses_points_at_the_model() {
    for status in [400, 422] {
        let hint = hint("http_status", Some(status));
        assert!(hint.contains("providers.gw.model"), "{hint}");
    }
}

#[test]
fn unreachable_and_slow_endpoints_point_at_the_host() {
    for kind in ["connect", "timeout"] {
        let hint = hint(kind, None);
        assert!(hint.contains("https://gw.example/openai/v1"), "{hint}");
    }
}

#[test]
fn a_retry_that_already_failed_says_where_to_look_next() {
    let limited = hint("http_status", Some(429));
    assert!(limited.contains("limit to reset"), "{limited}");
    // One that resets after every retry is not retried at all.
    assert!(!limited.contains("already retried"), "{limited}");

    let failed = hint("http_status", Some(503));
    assert!(failed.contains("provider's status page"), "{failed}");
}

#[test]
fn an_answer_outside_the_dialect_names_the_api_and_the_base_url() {
    for kind in ["decode", "stream"] {
        let hint = hint(kind, None);
        assert!(hint.contains("chat_completions"), "{hint}");
        assert!(hint.contains("providers.gw.base_url"), "{hint}");
    }
}

/// A spent quota is filed under its own kind, so it needs its own line:
/// waiting does not bring credit back.
#[test]
fn a_spent_quota_names_the_key_whose_account_ran_out() {
    let said = hint(ErrorKind::QUOTA, Some(429));
    assert!(said.contains("quota"), "{said}");
    assert!(said.contains("providers.gw.api_key_env"), "{said}");
    assert!(said.contains("$GW_API_KEY"), "{said}");
    assert!(!said.contains("already retried"), "{said}");

    let mut context = context();
    context.key = KeyHint::Secret {
        name: "team/gw".to_owned(),
        default: false,
    };
    let said = model_error(ErrorKind::QUOTA, Some(429), &context).expect("a hint");
    assert!(said.contains("providers.gw.api_key_secret"), "{said}");
    assert!(said.contains("team/gw"), "{said}");
}

/// A request past the window is not fixed by checking the body, so the line
/// says what makes room.
#[test]
fn an_over_long_request_says_how_to_make_room() {
    for status in [Some(400), Some(413), None] {
        let said = hint(ErrorKind::CONTEXT_LENGTH, status);
        assert!(said.contains("context window"), "{said}");
        assert!(said.contains("/compact"), "{said}");
        assert!(said.contains("-m"), "{said}");
    }
}

#[test]
fn an_unexplained_failure_gets_no_hint_rather_than_a_wrong_one() {
    assert_eq!(model_error("http_status", Some(418), &context()), None);
    assert_eq!(model_error("http_permanent", Some(418), &context()), None);
    assert_eq!(model_error("other", None, &context()), None);
    assert_eq!(model_error("process", None, &context()), None);
}

/// A log written before the kinds were told apart has `http_status` for them all,
/// and gets the same advice.
#[test]
fn a_kind_gets_the_advice_its_status_got() {
    for (kind, status) in [
        (ErrorKind::INVALID_KEY, 401),
        (ErrorKind::INVALID_KEY, 403),
        (ErrorKind::INVALID_REQUEST, 403),
        (ErrorKind::INVALID_REQUEST, 404),
        (ErrorKind::INVALID_REQUEST, 400),
        (ErrorKind::INVALID_REQUEST, 422),
        (ErrorKind::RATE_LIMIT, 429),
        (ErrorKind::SERVER, 502),
    ] {
        assert_eq!(
            hint(kind, Some(status)),
            hint(ErrorKind::HTTP_STATUS, Some(status)),
            "{kind} {status}"
        );
    }
    assert_eq!(
        model_error(ErrorKind::INVALID_REQUEST, Some(418), &context()),
        None
    );
}

/// The kind says what the status does not: a gateway can answer either with 400.
#[test]
fn a_kind_gets_its_advice_whatever_the_status() {
    let key = hint(ErrorKind::INVALID_KEY, Some(400));
    assert!(key.contains("$GW_API_KEY"), "{key}");
    let limited = hint(ErrorKind::RATE_LIMIT, Some(503));
    assert!(limited.contains("limit to reset"), "{limited}");
    let busy = hint(ErrorKind::OVERLOADED, Some(529));
    assert!(busy.contains("try again later"), "{busy}");
    assert!(busy.contains("-m"), "{busy}");
}

#[test]
fn copilot_is_told_about_by_its_sign_in_and_not_an_address_or_a_key() {
    let context = Context {
        provider: "copilot".to_owned(),
        api: "copilot".to_owned(),
        base_url: "https://github.com".to_owned(),
        key: KeyHint::Unneeded,
    };
    let said = |kind: &str, status| model_error(kind, status, &context);
    for (kind, status, names) in [
        ("invalid_key", Some(401), "copilot login"),
        ("quota", Some(429), "AI credits"),
        ("rate_limit", Some(429), "wait"),
        ("http_status", Some(403), "plan"),
        ("context_length", Some(400), "/compact"),
        ("process", None, "copilot update"),
    ] {
        let hint = said(kind, status).expect("a hint");
        assert!(hint.contains(names), "{hint}");
        assert!(!hint.contains("base_url") && !hint.contains("  "), "{hint}");
    }
    assert_eq!(said("decode", None), None);
}
