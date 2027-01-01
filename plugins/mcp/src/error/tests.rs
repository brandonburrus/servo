use super::*;

#[test]
fn a_login_error_names_the_server_and_both_ways_to_log_in() {
    let error = McpError::needs_login("linear");
    assert_eq!(error.kind(), Kind::NeedsLogin);
    assert_eq!(error.problem(), "mcp server linear needs authorization");
    assert!(error.hint().contains("servo mcp login linear"));
    assert!(error.hint().contains("/mcp login linear"));
}

#[test]
fn a_missing_secret_error_names_the_secret_and_the_command_that_stores_it() {
    let error = McpError::missing_secret("github", "github-pat");
    assert_eq!(error.kind(), Kind::MissingSecret);
    assert!(error.problem().contains("github-pat"));
    assert!(error.hint().contains("servo secret set github-pat"));
}

#[test]
fn a_build_without_a_secret_store_says_so_and_names_the_plugin() {
    let error = McpError::no_secret_store("github", "github-pat");
    assert_eq!(error.kind(), Kind::MissingSecret);
    assert!(error.problem().contains("no secret store"));
    assert!(error.hint().contains("secrets plugin"));
}

#[test]
fn the_display_form_is_the_problem_alone() {
    let error = McpError::connect("github", "no such file");
    assert_eq!(
        error.to_string(),
        "mcp server github could not be reached: no such file"
    );
}

#[test]
fn a_general_error_spells_controls_and_bidi_without_losing_newlines() {
    let error = McpError::new(
        Kind::Request,
        "first\u{1b}[31m\nsecond\u{202e}",
        "use\tthis\u{9b}",
    );
    assert_eq!(error.problem(), "first\\u{1b}[31m\nsecond\\u{202e}");
    assert_eq!(error.hint(), "use\tthis\\u{9b}");
    assert!(error.to_string().contains('\n'));
}

#[test]
fn a_usage_error_is_folded_to_one_line_and_escaped() {
    let error = McpError::usage("flag\n--mode <a\tb\u{1b}c>", "try\u{202e} again");
    assert_eq!(error.problem(), "flag --mode <a b\\u{1b}c>");
    assert_eq!(error.hint(), "try\\u{202e} again");
}

#[test]
fn converting_to_an_sdk_error_keeps_the_problem() {
    let error: servo_agent_plugin_sdk::Error = McpError::config("bad", "fix it").into();
    assert!(error.to_string().contains("bad"));
}

#[test]
fn an_error_says_in_a_session_what_works_there() {
    let errors = [
        McpError::connect("a", "no answer"),
        McpError::disabled("a", "user"),
        McpError::needs_login("a"),
        McpError::needs_approval("a"),
        McpError::missing_secret("a", "key"),
        McpError::no_secret_store("a", "key"),
        McpError::request("a", "no"),
    ];
    for error in errors {
        let hint = error.session_hint();
        assert!(!hint.contains("servo mcp"), "{hint}");
        assert!(!hint.contains("/mcp enable"), "{hint}");
    }
    let login = McpError::needs_login("a");
    assert_eq!(login.session_hint(), "run /mcp login a");
}

#[test]
fn what_a_server_wrote_is_told_apart_from_the_reason() {
    let error = McpError::request("db", "it took too long");
    assert_eq!(error.clone().with_wrote(None, false), error);
    let error = error.with_wrote(Some("no\nroute".to_owned()), false);
    assert_eq!(error.reason(), "mcp server db: it took too long");
    assert_eq!(error.wrote(), Some("no\nroute"));
    assert_eq!(
        error.problem(),
        "mcp server db: it took too long. The server wrote:\nno\nroute"
    );
}
