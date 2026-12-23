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
