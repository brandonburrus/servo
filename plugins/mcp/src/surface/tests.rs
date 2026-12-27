use std::collections::BTreeMap;

use super::*;
use crate::config::{OAuthConfig, ValueSource};

fn built(
    name: &str,
    flags: &[(&str, &str)],
    program: &[&str],
) -> Result<(ServerDef, ConfigScope), McpError> {
    let mut request = AddRequest::new(name);
    for (flag, value) in flags {
        request.flag(flag, value)?;
    }
    request.program(program.iter().map(|word| (*word).to_owned()).collect());
    request.build()
}

fn refused(name: &str, flags: &[(&str, &str)], program: &[&str]) -> McpError {
    built(name, flags, program).expect_err("the request is refused")
}

#[test]
fn scope_names_parse_to_their_scope() {
    assert_eq!(parse_scope("user").unwrap(), ConfigScope::User);
    assert_eq!(parse_scope("project").unwrap(), ConfigScope::Project);
}

#[test]
fn a_scope_that_is_neither_is_a_usage_error_naming_both() {
    let error = parse_scope("global").expect_err("not a scope");
    assert_eq!(error.kind(), crate::Kind::Usage);
    assert!(error.problem().contains("global"), "{}", error.problem());
    assert!(error.hint().contains("user") && error.hint().contains("project"));
}

#[test]
fn a_stdio_server_builds_with_args_plain_env_and_a_secret_reference() {
    let (def, scope) = built(
        "github",
        &[
            ("env", "MODE=ro"),
            ("env-secret", "GITHUB_TOKEN=github-pat"),
            ("description", "GitHub issues."),
        ],
        &["github-mcp-server", "stdio"],
    )
    .expect("builds");

    assert_eq!(scope, ConfigScope::User, "the scope defaults to the user's");
    assert_eq!(def.name, "github");
    assert_eq!(def.description.as_deref(), Some("GitHub issues."));
    assert_eq!(
        def.transport,
        Transport::Stdio {
            command: "github-mcp-server".into(),
            args: vec!["stdio".into()],
            env: BTreeMap::from([
                ("MODE".into(), ValueSource::Plain("ro".into())),
                (
                    "GITHUB_TOKEN".into(),
                    ValueSource::Secret("github-pat".into())
                ),
            ]),
            cwd: None,
        },
        "a secret flag stores the secret's name as a reference, never as a value"
    );
}

#[test]
fn a_remote_server_builds_with_headers_and_a_preregistered_oauth_client() {
    let (def, scope) = built(
        "linear",
        &[
            ("type", "http"),
            ("url", "https://mcp.example.com/mcp"),
            ("header", "X-Team=core"),
            ("header-secret", "X-Api-Key=linear-key"),
            ("oauth-client-id", "abc"),
            ("oauth-client-secret", "linear-client"),
            ("oauth-scope", "read"),
            ("oauth-scope", "write"),
            ("oauth-callback-port", "8123"),
            ("scope", "project"),
        ],
        &[],
    )
    .expect("builds");

    assert_eq!(scope, ConfigScope::Project);
    let Transport::Http {
        url,
        headers,
        oauth,
        insecure,
    } = def.transport
    else {
        panic!("an http server");
    };
    assert_eq!(url.as_str(), "https://mcp.example.com/mcp");
    assert!(!insecure);
    assert_eq!(
        headers,
        BTreeMap::from([
            ("X-Team".into(), ValueSource::Plain("core".into())),
            ("X-Api-Key".into(), ValueSource::Secret("linear-key".into())),
        ])
    );
    assert_eq!(
        oauth,
        Some(OAuthConfig {
            client_id: Some("abc".into()),
            client_secret: Some("linear-client".into()),
            scopes: vec!["read".into(), "write".into()],
            callback_port: Some(8123),
        })
    );
}

#[test]
fn a_url_alone_makes_an_http_server_and_the_type_flag_picks_sse() {
    let (implied, _) = built("remote", &[("url", "https://example.com/mcp")], &[]).unwrap();
    assert_eq!(implied.transport.kind(), "http");

    let (sse, _) = built(
        "legacy",
        &[("type", "sse"), ("url", "https://example.com/sse")],
        &[],
    )
    .unwrap();
    assert_eq!(sse.transport.kind(), "sse");
}

#[test]
fn plain_http_needs_insecure() {
    let refused = refused("local", &[("url", "http://127.0.0.1:9000/mcp")], &[]);
    assert!(
        refused.problem().contains("cleartext"),
        "{}",
        refused.problem()
    );
    assert!(refused.hint().contains("insecure"), "{}", refused.hint());
}

#[test]
fn an_env_value_keeps_every_equals_sign_after_the_first() {
    let (def, _) = built("db", &[("env", "DSN=host=a;user=b")], &["db-mcp"]).unwrap();
    let Transport::Stdio { env, .. } = def.transport else {
        panic!("a stdio server");
    };
    assert_eq!(env["DSN"], ValueSource::Plain("host=a;user=b".into()));
}

#[test]
fn a_stdio_server_with_no_arguments_after_the_program_has_none() {
    let (def, _) = built("solo", &[], &["solo-mcp"]).unwrap();
    let Transport::Stdio { command, args, .. } = def.transport else {
        panic!("a stdio server");
    };
    assert_eq!(command, "solo-mcp");
    assert!(args.is_empty());
}

#[test]
fn an_unknown_flag_is_refused_and_the_flags_that_exist_are_listed() {
    let mut request = AddRequest::new("x");
    let error = request.flag("token", "abc").expect_err("no such flag");
    assert_eq!(error.kind(), crate::Kind::Usage);
    assert!(error.problem().contains("--token"), "{}", error.problem());
    for flag in [
        "--env-secret",
        "--header-secret",
        "--oauth-client-secret",
        "--scope",
    ] {
        assert!(
            error.hint().contains(flag),
            "{flag} missing: {}",
            error.hint()
        );
    }
}

#[test]
fn a_pair_flag_without_an_equals_sign_is_refused() {
    for flag in ["env", "env-secret", "header", "header-secret"] {
        let mut request = AddRequest::new("x");
        let error = request.flag(flag, "NOEQUALS").expect_err("not KEY=VALUE");
        assert_eq!(error.kind(), crate::Kind::Usage, "--{flag}");
        assert!(
            error.problem().contains(&format!("--{flag}")),
            "{}",
            error.problem()
        );
        assert!(error.hint().contains('='), "{}", error.hint());
    }
    let mut request = AddRequest::new("x");
    assert!(
        request.flag("env", "=value").is_err(),
        "an empty key is no key"
    );
}

#[test]
fn a_stdio_server_with_no_program_is_refused_with_the_form_to_write() {
    let error = refused("github", &[("env", "A=b")], &[]);
    assert_eq!(error.kind(), crate::Kind::Usage);
    assert!(error.hint().contains("--"), "{}", error.hint());
}

#[test]
fn a_remote_server_with_no_url_is_refused() {
    for kind in ["http", "sse"] {
        let error = refused("remote", &[("type", kind)], &[]);
        assert_eq!(error.kind(), crate::Kind::Usage, "{kind}");
        assert!(error.problem().contains("--url"), "{}", error.problem());
    }
}

#[test]
fn a_flag_for_the_other_transport_is_refused_by_the_config_rules() {
    let remote_with_env = refused(
        "remote",
        &[("url", "https://example.com/mcp"), ("env", "A=b")],
        &[],
    );
    assert!(
        remote_with_env.problem().contains("env"),
        "{}",
        remote_with_env.problem()
    );

    let stdio_with_header = refused("local", &[("header", "A=b")], &["prog"]);
    assert!(
        stdio_with_header.problem().contains("headers"),
        "{}",
        stdio_with_header.problem()
    );

    let remote_with_program = refused("remote", &[("url", "https://example.com/mcp")], &["prog"]);
    assert!(
        remote_with_program.problem().contains("command"),
        "{}",
        remote_with_program.problem()
    );
}

#[test]
fn a_single_valued_flag_given_twice_is_refused() {
    let mut request = AddRequest::new("x");
    request.flag("url", "https://a.example/mcp").unwrap();
    let error = request
        .flag("url", "https://b.example/mcp")
        .expect_err("twice");
    assert!(error.problem().contains("--url"), "{}", error.problem());
}

#[test]
fn an_env_key_given_twice_is_refused_even_across_plain_and_secret() {
    let mut request = AddRequest::new("x");
    request.flag("env", "TOKEN=a").unwrap();
    let error = request
        .flag("env-secret", "TOKEN=name")
        .expect_err("same key");
    assert!(error.problem().contains("TOKEN"), "{}", error.problem());
}

#[test]
fn a_type_that_is_not_a_transport_is_refused_with_the_three_that_are() {
    let mut request = AddRequest::new("x");
    let error = request.flag("type", "websocket").expect_err("not a type");
    assert!(error.hint().contains("stdio") && error.hint().contains("sse"));
}

#[test]
fn a_port_that_is_not_a_port_number_is_refused() {
    for value in ["eighty", "70000", "-1"] {
        let mut request = AddRequest::new("x");
        let error = request.flag("oauth-callback-port", value).expect_err(value);
        assert!(
            error.problem().contains("--oauth-callback-port"),
            "{}",
            error.problem()
        );
    }
}

#[test]
fn a_port_below_the_unprivileged_range_is_refused_when_the_entry_is_checked() {
    let error = refused(
        "remote",
        &[
            ("url", "https://example.com/mcp"),
            ("oauth-callback-port", "80"),
        ],
        &[],
    );
    assert!(
        error.problem().contains("callback_port"),
        "{}",
        error.problem()
    );
}

#[test]
fn a_name_the_command_could_not_take_is_refused_before_anything_is_written() {
    let error = refused("GitHub", &[], &["prog"]);
    assert_eq!(error.kind(), crate::Kind::Config);
    assert!(error.problem().contains("GitHub"), "{}", error.problem());
}

#[test]
fn a_secret_name_that_could_not_be_stored_is_refused() {
    let error = refused("x", &[("env-secret", "TOKEN=has space")], &["prog"]);
    assert!(error.problem().contains("TOKEN"), "{}", error.problem());
}

#[test]
fn each_status_is_worded_the_way_the_listing_prints_it() {
    assert_eq!(status_text(&RowStatus::Ready { tools: 3 }), "ready");
    assert_eq!(status_text(&RowStatus::NeedsLogin), "needs login");
    assert_eq!(status_text(&RowStatus::NeedsApproval), "needs approval");
    assert_eq!(
        status_text(&RowStatus::Failed("it did not answer in time".into())),
        "failed: it did not answer in time"
    );
    assert_eq!(
        status_text(&RowStatus::Shadowed {
            by: "/repo/.servo.json".into()
        }),
        "shadowed by /repo/.servo.json"
    );
}

#[test]
fn a_failure_reason_is_flattened_to_one_line_and_cut_to_fit_a_cell() {
    let reason = format!("it exited\nstderr:   {}", "x".repeat(300));
    let text = status_text(&RowStatus::Failed(reason));
    assert!(!text.contains('\n'), "{text:?}");
    assert!(text.starts_with("failed: it exited stderr: xxx"), "{text}");
    assert!(text.ends_with("..."), "{text}");
    assert_eq!(text.chars().count(), "failed: ".len() + 100, "{text}");
}

fn tool(name: &str, description: Option<&str>) -> ToolInfo {
    ToolInfo {
        name: name.into(),
        title: None,
        description: description.map(str::to_owned),
        input_schema: json!({ "type": "object" }),
    }
}

#[test]
fn tools_list_by_name_with_the_first_line_of_their_description() {
    let listing = tool_listing(&[
        tool("search", Some("Search issues.\nSecond line is not shown.")),
        tool("fetch", Some("\n  Fetch a page.  ")),
    ]);
    assert_eq!(listing, "fetch   Fetch a page.\nsearch  Search issues.\n");
}

#[test]
fn a_tool_without_a_description_is_listed_by_its_name_alone() {
    assert_eq!(
        tool_listing(&[tool("ping", None), tool("pong", Some("  "))]),
        "ping\npong\n"
    );
}

#[test]
fn a_description_over_a_hundred_characters_is_cut_with_an_ellipsis() {
    let listing = tool_listing(&[tool("t", Some(&"d".repeat(150)))]);
    let line = listing.lines().next().expect("a line");
    let description = line.strip_prefix("t  ").expect("name and two spaces");
    assert_eq!(description.chars().count(), 100, "{line}");
    assert!(description.ends_with("..."), "{line}");
}

#[test]
fn no_tools_list_as_nothing() {
    assert_eq!(tool_listing(&[]), "");
}

#[test]
fn json_for_one_server_is_the_entry_that_add_would_write() {
    let flags = [("env", "MODE=ro")];
    let (added, _) = built("demo", &flags, &["npx", "-y", "some-server"]).expect("a server");
    let entry = r#"{ "command": "npx", "args": ["-y", "some-server"], "env": { "MODE": "ro" } }"#;
    let wrapped = format!(r#"{{ "mcpServers": {{ "demo": {entry} }} }}"#);
    for (name, text) in [(Some("demo"), entry), (None, wrapped.as_str())] {
        let def = server_from_json(name, text).expect("a server");
        assert_eq!(def.name, "demo");
        assert_eq!(def.to_json(), added.to_json(), "{text}");
    }
    let renamed = server_from_json(Some("mine"), &wrapped).expect("a server");
    assert_eq!(renamed.name, "mine", "a name that is given wins");
}

#[test]
fn json_with_a_url_alone_is_an_http_server() {
    let text = r#"{ "url": "https://mcp.example.com/mcp" }"#;
    let def = server_from_json(Some("remote"), text).expect("a server");
    assert_eq!(def.to_json()["type"], "http");
    let sse = r#"{ "type": "sse", "url": "https://mcp.example.com/sse" }"#;
    let def = server_from_json(Some("remote"), sse).expect("a server");
    assert_eq!(def.to_json()["type"], "sse");
}

#[test]
fn json_that_is_not_one_server_servo_can_run_is_refused_naming_what_is_wrong() {
    for (name, text, problem) in [
        (Some("a"), "{ not json", "cannot be read"),
        (Some("a"), "[]", "not an object"),
        (None, r#"{ "command": "x" }"#, "does not name the server"),
        (
            Some("a"),
            r#"{ "command": "x", "autoApprove": [] }"#,
            "autoApprove",
        ),
        (None, r#"{ "mcpServers": {} }"#, "holds no server"),
        (None, r#"{ "mcpServers": [] }"#, "not an object of servers"),
        (None, r#"{ "mcpServers": { "a": 1 } }"#, "not an object"),
        (
            None,
            r#"{ "mcpServers": { "a": { "command": "x" }, "b": { "command": "y" } } }"#,
            "2 servers: a, b",
        ),
        (
            None,
            r#"{ "mcpServers": { "a": { "command": "x" } }, "inputs": [] }"#,
            "inputs",
        ),
        (
            None,
            r#"{ "mcpServers": { "Bad Name": { "command": "x" } } }"#,
            "Bad Name",
        ),
    ] {
        let error = server_from_json(name, text).expect_err(text);
        assert!(error.to_string().contains(problem), "{text}: {error}");
        assert!(!error.hint().is_empty(), "{text}");
    }
}
