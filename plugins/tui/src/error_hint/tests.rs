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
