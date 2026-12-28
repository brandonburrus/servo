use super::*;

#[test]
fn debug_reports_only_the_value_count() {
    let redactions = Redactions::from_values(vec![
        "provider-key-value".to_owned(),
        "header-secret".to_owned(),
    ]);
    let rendered = format!("{redactions:?}");
    assert!(!rendered.contains("provider-key-value"));
    assert!(!rendered.contains("header-secret"));
    assert!(rendered.contains('2'));
}

#[test]
fn redacts_quoted_json_credentials() {
    let redactions = Redactions::default();
    assert_eq!(
        redactions.sanitize(r#"{"password":"strawberry-747"}"#),
        r#"{"password":"[redacted]"}"#
    );
    assert_eq!(
        redactions.sanitize(r#"{"password": "strawberry-747"}"#),
        r#"{"password": "[redacted]"}"#
    );
    assert_eq!(
        redactions.sanitize(r#"{"api_key":"abc\"def\\ghi"}"#),
        r#"{"api_key":"[redacted]"}"#
    );
    assert_eq!(
        redactions.sanitize(r#"{"secret":"abc\\"}"#),
        r#"{"secret":"[redacted]"}"#
    );
    assert_eq!(
        redactions.sanitize("'access_token': 'token-value'"),
        "'access_token': '[redacted]'"
    );
    assert_eq!(
        redactions.sanitize(r#"{"authorization":"Bearer abcdef123"}"#),
        r#"{"authorization":"Bearer [redacted]"}"#
    );
}

#[test]
fn leaves_quoted_prose_and_unquoted_credentials_intact() {
    let redactions = Redactions::default();
    assert_eq!(
        redactions.sanitize(r#""password" is a field name"#),
        r#""password" is a field name"#
    );
    assert_eq!(
        redactions.sanitize("the token in prose"),
        "the token in prose"
    );
    assert_eq!(
        redactions.sanitize("password=abc123"),
        "password=[redacted]"
    );
}

/// What a person is shown of an endpoint's error: where a link goes, and nothing
/// a path or a query could carry.
#[test]
fn an_endpoint_error_keeps_a_links_host_and_nothing_past_it() {
    for (said, shown) in [
        (
            "see https://help.test/console/wrk_01/go (now)",
            "see https://help.test (now)",
        ),
        ("(https://help.test/a_(b)/c).", "(https://help.test)."),
        (
            "HTTPS://user:pw@help.test:8443/a?token=abc#x",
            "HTTPS://help.test:8443",
        ),
        (
            "url=http://[::1]:80/a, then http://[::1]",
            "url=http://[::1]:80, then http://[::1]",
        ),
        (
            r#"{"u":"https://help.test/a?k=v"}"#,
            r#"{"u":"https://help.test"}"#,
        ),
        ("https://help.test/x?api_key=abc123def", "https://help.test"),
        ("https://a.test/x,https://b.test/y\\z", "https://a.test"),
        ("no link here", "no link here"),
        ("", ""),
    ] {
        assert_eq!(endpoint_text(&[], said), shown, "{said}");
    }
}

#[test]
fn an_endpoint_error_drops_a_configured_value_before_it_cuts_a_link() {
    let values = ["tenant-secret-1".to_owned()];
    assert_eq!(
        endpoint_text(&values, "at https://tenant-secret-1.help.test/a"),
        "at https://[redacted].help.test"
    );
}

#[test]
fn logs_and_traces_still_hide_a_whole_link() {
    assert_eq!(
        Redactions::default().sanitize("see https://help.test/a"),
        "see [redacted]"
    );
}

#[test]
fn the_secrets_of_given_servers_are_their_headers_and_named_variables() {
    let servers = serde_json::json!([
        {"name": "a", "transport": "stdio", "command": "a", "args": ["--plain"],
         "env": {"API_TOKEN": "of-the-program", "LANG": "en"}},
        {"name": "b", "transport": "http", "url": "https://b", "headers": {"Authorization": "Bearer of-the-site"}},
        {"name": "c", "transport": "sse", "url": "https://c", "headers": {"X-Any": "of-the-stream"}},
    ]);
    let given: GivenServers = serde_json::from_value(servers).expect("they are servers");
    assert_eq!(
        given_server_secrets(&given),
        [
            "of-the-program",
            "of-the-site",
            "Bearer of-the-site",
            "of-the-stream"
        ]
    );
}
