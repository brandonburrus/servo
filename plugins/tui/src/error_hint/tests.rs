use super::*;

#[test]
fn a_reason_is_what_the_endpoint_said_without_the_status_and_address() {
    for (message, said) in [
        (
            "HTTP 429: https://api.example/v1/chat/completions: Too many: slow down",
            "Too many: slow down",
        ),
        (
            "HTTP 503: https://api.example/v1/chat/completions",
            "HTTP 503",
        ),
        ("HTTP 429: slow down", "slow down"),
        (
            "Connect: could not reach api.example",
            "Connect: could not reach api.example",
        ),
        ("two\nlines", "two lines"),
        ("", ""),
    ] {
        assert_eq!(reason(message), said, "{message:?}");
    }
}

/// Checking the key and the model name does nothing for a spent limit.
#[test]
fn a_limit_is_told_apart_from_a_setting_to_check() {
    let http = ErrorKind::new(ErrorKind::HTTP_STATUS);
    assert!(model_error(&http, Some(429)).starts_with("wait for the provider's limit"));
    let quota = ErrorKind::new(ErrorKind::QUOTA);
    assert!(model_error(&quota, Some(429)).starts_with("add API credit"));
    for status in [Some(400), Some(503), None] {
        assert!(
            model_error(&http, status).starts_with("check the provider's credentials"),
            "{status:?}"
        );
    }
}
