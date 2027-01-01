use super::*;
use servo_agent_plugin_sdk::SettingsLayer;

fn parse(entry: Value) -> Result<ServerDef, McpError> {
    parse_server("github", &entry, "config.json")
}

fn layer(scope: ConfigScope, file: &str, settings: Value) -> SettingsLayer {
    SettingsLayer::new(
        scope,
        file,
        settings.as_object().cloned().expect("an object"),
    )
}

fn problem(result: Result<ServerDef, McpError>) -> String {
    result.expect_err("is refused").problem().to_owned()
}

#[test]
fn a_stdio_server_parses_with_args_env_and_a_secret_reference() {
    let def = parse(json!({
        "command": "github-mcp-server",
        "args": ["stdio"],
        "env": { "TOKEN": { "secret": "github-pat" }, "MODE": "ro" },
        "description": "GitHub issues and pull requests."
    }))
    .expect("parses");
    assert_eq!(
        def.transport,
        Transport::Stdio {
            command: "github-mcp-server".into(),
            args: vec!["stdio".into()],
            env: BTreeMap::from([
                ("MODE".into(), ValueSource::Plain("ro".into())),
                ("TOKEN".into(), ValueSource::Secret("github-pat".into())),
            ]),
            cwd: None,
        }
    );
    assert_eq!(def.summary(), "GitHub issues and pull requests.");
    assert_eq!(def.command_name(), "mcp-github");
}

#[test]
fn a_remote_server_parses_with_headers_and_a_preregistered_oauth_client() {
    let def = parse(json!({
        "type": "http",
        "url": "https://mcp.example.com/mcp",
        "headers": { "X-Api-Key": { "secret": "key" } },
        "oauth": {
            "client_id": "abc",
            "client_secret": { "secret": "client-secret" },
            "scopes": ["read", "write"],
            "callback_port": 8123
        }
    }))
    .expect("parses");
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
    assert_eq!(headers["X-Api-Key"], ValueSource::Secret("key".into()));
    assert_eq!(
        oauth,
        Some(OAuthConfig {
            client_id: Some("abc".into()),
            client_secret: Some("client-secret".into()),
            scopes: vec!["read".into(), "write".into()],
            callback_port: Some(8123),
        })
    );
}

#[test]
fn an_sse_server_is_a_remote_server_of_its_own_kind() {
    let def = parse(json!({
        "type": "sse",
        "url": "http://localhost:9000/sse",
        "insecure": true
    }))
    .unwrap();
    assert_eq!(def.transport.kind(), "sse");
    assert_eq!(
        def.transport.url().map(Address::as_str),
        Some("http://localhost:9000/sse")
    );
    let Transport::Sse { insecure, .. } = def.transport else {
        panic!("an sse server");
    };
    assert!(insecure);
}

#[test]
fn the_default_summary_names_the_server_and_how_to_list_its_tools() {
    let def = parse(json!({ "command": "x" })).unwrap();
    assert_eq!(
        def.summary(),
        "Call tools on the github MCP server; run mcp-github to list them."
    );
}

#[test]
fn an_entry_round_trips_through_its_config_form() {
    for entry in [
        json!({ "command": "run", "args": ["a"], "env": { "K": "v", "S": { "secret": "s" } }, "description": "d" }),
        json!({ "type": "http", "url": "https://h.example/mcp", "headers": { "A": "b" } }),
        json!({ "type": "sse", "url": "https://h.example/sse", "oauth": { "client_id": "i", "scopes": ["x"], "callback_port": 4000 } }),
        json!({ "type": "http", "url": "http://127.0.0.1:9000/mcp", "insecure": true }),
        json!({ "command": "run", "start": "eager" }),
        json!({ "type": "http", "url": "https://h.example/mcp", "start": "eager" }),
        json!({ "command": "run", "start": "lazy" }),
    ] {
        let def = parse(entry.clone()).expect("parses");
        assert_eq!(parse(def.to_json()).expect("reparses"), def);
    }
}

#[test]
fn servers_start_lazily_unless_configured_eager() {
    let lazy = parse(json!({ "command": "run" })).unwrap();
    assert_eq!(lazy.start, Start::Lazy);
    assert!(lazy.to_json().get("start").is_none());

    let eager = parse(json!({ "command": "run", "start": "eager" })).unwrap();
    assert_eq!(eager.start, Start::Eager);
    assert_eq!(eager.to_json()["start"], Value::String("eager".into()));
    assert_ne!(lazy.definition_sha256(), eager.definition_sha256());

    let explicit_lazy = parse(json!({ "command": "run", "start": "lazy" })).unwrap();
    assert_eq!(explicit_lazy.definition_sha256(), lazy.definition_sha256());

    let message = problem(parse(json!({ "command": "run", "start": "warm" })));
    assert!(message.contains("mcp.servers.github.start"), "{message}");
    assert!(message.contains("\"lazy\" or \"eager\""), "{message}");

    let remote =
        parse(json!({ "type": "http", "url": "https://h.example/mcp", "start": "eager" })).unwrap();
    assert_eq!(remote.start, Start::Eager);
}

#[test]
fn a_call_timeout_is_two_minutes_unless_the_entry_sets_one() {
    let unset = parse(json!({ "command": "run" })).unwrap();
    assert_eq!(unset.call_timeout(), Duration::from_secs(120));
    assert!(unset.to_json().get("timeout_s").is_none());

    for entry in [
        json!({ "command": "run", "timeout_s": 600 }),
        json!({ "type": "http", "url": "https://h.example/mcp", "timeout_s": 600 }),
        json!({ "type": "sse", "url": "https://h.example/sse", "timeout_s": 600 }),
    ] {
        let set = parse(entry).expect("parses");
        assert_eq!(set.call_timeout(), Duration::from_secs(600));
        assert_eq!(set.to_json()["timeout_s"], json!(600));
        assert_eq!(parse(set.to_json()).expect("reparses"), set);
    }
    // A changed timeout is a changed definition, so a project approval lapses.
    let set = parse(json!({ "command": "run", "timeout_s": 600 })).unwrap();
    assert_ne!(set.definition_sha256(), unset.definition_sha256());
}

#[test]
fn a_call_timeout_that_is_not_a_positive_whole_number_is_refused() {
    for value in [json!(0), json!(-1), json!(1.5), json!("30"), json!(null)] {
        let message = problem(parse(json!({ "command": "run", "timeout_s": value })));
        assert!(
            message.contains("mcp.servers.github.timeout_s must be a whole number of seconds"),
            "{value}: {message}"
        );
    }
}

#[test]
fn names_are_lower_case_words_that_fit_a_command_name() {
    assert!(is_valid_name("github"));
    assert!(is_valid_name("my-server2"));
    assert!(is_valid_name(&"a".repeat(MAX_NAME_LEN)));
    assert!(!is_valid_name(&"a".repeat(MAX_NAME_LEN + 1)));
    for bad in ["", "GitHub", "1abc", "a--b", "a-", "-a", "a_b", "a b"] {
        assert!(!is_valid_name(bad), "{bad:?} is refused");
    }
}

#[test]
fn a_key_written_as_null_holds_a_wrong_value_rather_than_being_left_out() {
    for (entry, key) in [
        (
            json!({ "command": "x", "args": null }),
            "mcp.servers.github.args",
        ),
        (
            json!({ "command": "x", "start": null }),
            "mcp.servers.github.start",
        ),
        (
            json!({ "type": "http", "url": "https://example.com", "oauth": null }),
            "mcp.servers.github.oauth",
        ),
    ] {
        let problem = problem(parse(entry));
        assert!(problem.contains(key), "{key}: {problem}");
    }
}

#[test]
fn a_bad_server_name_is_refused_with_the_rule() {
    let error =
        parse_server("Bad_Name", &json!({ "command": "x" }), "config.json").expect_err("refused");
    assert!(error.problem().contains("Bad_Name"));
    assert!(error.hint().contains("lower-case"));
}

#[test]
fn secret_names_follow_the_store_spelling() {
    assert!(is_valid_secret_name("github-pat"));
    assert!(is_valid_secret_name("mcp/github"));
    for bad in ["", "/a", "a/", "a//b", "a b", &"x".repeat(201)] {
        assert!(!is_valid_secret_name(bad), "{bad:?} is refused");
    }
}

#[test]
fn a_missing_command_is_refused_with_the_key_path() {
    let message = problem(parse(json!({ "args": [] })));
    assert!(message.contains("config.json: mcp.servers.github.command is required"));
}

#[test]
fn a_key_for_the_other_transport_is_refused_by_name() {
    let message = problem(parse(json!({ "command": "x", "url": "https://h.example" })));
    assert!(message.contains("mcp.servers.github.url"));
    assert!(message.contains("only to http and sse"));
    let message = problem(parse(
        json!({ "type": "http", "url": "https://h.example", "command": "x" }),
    ));
    assert!(message.contains("only to stdio"));
}

#[test]
fn an_unknown_key_is_refused_and_the_accepted_keys_are_listed() {
    let error = parse(json!({ "command": "x", "colour": "red" })).expect_err("refused");
    assert!(error.problem().contains("mcp.servers.github.colour"));
    assert!(error.hint().contains("command, args, env"));
}

#[test]
fn an_unknown_transport_type_is_refused() {
    let message = problem(parse(
        json!({ "type": "websocket", "url": "https://h.example" }),
    ));
    assert!(message.contains("mcp.servers.github.type"));
}

#[test]
fn a_url_must_be_an_absolute_http_or_https_url_without_credentials() {
    for (url, expect) in [
        ("not a url", "is not a URL"),
        ("ftp://h.example/x", "http or https"),
        ("https://user:pw@h.example/x", "user name or password"),
    ] {
        let message = problem(parse(json!({ "type": "http", "url": url })));
        assert!(message.contains(expect), "{url}: {message}");
    }
}

#[test]
fn plain_http_is_refused_without_an_explicit_opt_in_even_on_loopback() {
    for url in [
        "http://example.com/mcp",
        "http://127.0.0.1:9000/mcp",
        "http://[::1]:9000/mcp",
    ] {
        let error = parse(json!({ "type": "http", "url": url })).expect_err("refused");
        let message = error.problem();
        assert!(
            message.contains("mcp.servers.github.url"),
            "{url}: {message}"
        );
        assert!(message.contains("cleartext"), "{url}: {message}");
        assert!(error.hint().contains("insecure"), "{url}: {}", error.hint());
    }
    let def = parse(json!({
        "type": "http",
        "url": "http://127.0.0.1:9000/mcp",
        "insecure": true
    }))
    .expect("opted in");
    assert_eq!(def.to_json()["insecure"], Value::Bool(true));
}

#[test]
fn insecure_must_be_a_boolean_remote_only_and_omitted_when_false() {
    let message = problem(parse(json!({
        "type": "http",
        "url": "https://h.example",
        "insecure": "yes"
    })));
    assert!(message.contains("mcp.servers.github.insecure"), "{message}");
    let message = problem(parse(json!({ "command": "x", "insecure": true })));
    assert!(message.contains("mcp.servers.github.insecure"), "{message}");
    assert!(message.contains("only to http and sse"), "{message}");
    let def = parse(json!({
        "type": "http",
        "url": "https://h.example",
        "insecure": false
    }))
    .expect("parses");
    assert!(def.to_json().get("insecure").is_none());
}

#[test]
fn headers_the_transport_owns_are_refused_in_any_case() {
    for name in [
        "Accept",
        "content-type",
        "Mcp-Session-Id",
        "MCP-PROTOCOL-VERSION",
        "Last-Event-Id",
    ] {
        let message = problem(parse(json!({
            "type": "http", "url": "https://h.example", "headers": { name: "x" }
        })));
        assert!(
            message.contains("set by the transport"),
            "{name}: {message}"
        );
    }
    let message = problem(parse(json!({
        "type": "http", "url": "https://h.example", "headers": { "bad header": "x" }
    })));
    assert!(message.contains("not a valid header name"));
}

#[test]
fn an_environment_name_must_be_a_variable_name() {
    let message = problem(parse(json!({ "command": "x", "env": { "1BAD": "v" } })));
    assert!(message.contains("mcp.servers.github.env.1BAD"));
}

#[test]
fn a_value_must_be_a_string_or_a_one_key_secret_reference() {
    for value in [
        json!(5),
        json!({ "secret": "ok", "extra": 1 }),
        json!({ "nope": "x" }),
        json!({ "secret": 3 }),
    ] {
        let message = problem(parse(json!({ "command": "x", "env": { "K": value } })));
        assert!(message.contains("string or"), "{message}");
    }
    let message = problem(parse(
        json!({ "command": "x", "env": { "K": { "secret": "bad name" } } }),
    ));
    assert!(message.contains("not a valid secret name"));
}

#[test]
fn args_must_be_an_array_of_strings() {
    assert!(problem(parse(json!({ "command": "x", "args": "a" }))).contains("array of strings"));
    assert!(problem(parse(json!({ "command": "x", "args": ["a", 1] }))).contains("only strings"));
}

#[test]
fn a_description_is_one_short_non_empty_string() {
    assert!(problem(parse(json!({ "command": "x", "description": "" }))).contains("non-empty"));
    assert!(problem(parse(json!({ "command": "x", "description": 4 }))).contains("non-empty"));
    let long = "word ".repeat(61);
    assert!(
        problem(parse(json!({ "command": "x", "description": long }))).contains("over 60 words")
    );
    let ok = "word ".repeat(60);
    assert!(parse(json!({ "command": "x", "description": ok })).is_ok());
}

#[test]
fn an_oauth_block_takes_only_its_keys_and_a_secret_reference_for_the_secret() {
    let remote =
        |oauth: Value| json!({ "type": "http", "url": "https://h.example", "oauth": oauth });
    assert!(
        problem(parse(remote(json!({ "colour": 1 })))).contains("mcp.servers.github.oauth.colour")
    );
    assert!(
        problem(parse(remote(
            json!({ "client_id": "a", "client_secret": "plain" })
        )))
        .contains("secret reference")
    );
    assert!(
        problem(parse(remote(json!({ "client_secret": { "secret": "s" } }))))
            .contains("oauth.client_id")
    );
    assert!(problem(parse(remote(json!({ "client_id": "" })))).contains("non-empty"));
    assert!(problem(parse(remote(json!(3)))).contains("must be an object"));
}

#[test]
fn the_callback_port_is_an_unprivileged_port() {
    let remote = |port: Value| {
        json!({
            "type": "http", "url": "https://h.example", "oauth": { "callback_port": port }
        })
    };
    for bad in [
        json!(80),
        json!(1023),
        json!(70000),
        json!("8000"),
        json!(-1),
    ] {
        assert!(problem(parse(remote(bad))).contains("1024 to 65535"));
    }
    assert!(parse(remote(json!(1024))).is_ok());
    assert!(parse(remote(json!(65535))).is_ok());
}

#[test]
fn the_oauth_scopes_must_be_strings() {
    let message = problem(parse(json!({
        "type": "http", "url": "https://h.example", "oauth": { "scopes": [1] }
    })));
    assert!(message.contains("only strings"));
}

#[test]
fn an_entry_that_is_not_an_object_is_refused() {
    assert!(problem(parse(json!("github-mcp-server"))).contains("must be an object"));
}

#[test]
fn the_nearest_file_wins_whole_and_the_loser_is_reported() {
    let config = PluginConfig::new(Map::new()).with_extension(vec![
        layer(
            ConfigScope::User,
            "/home/me/.servo/config.json",
            json!({ "servers": {
                    "github": { "command": "user-gh", "env": { "A": "1" } },
                    "only-user": { "command": "u" }
                } }),
        ),
        layer(
            ConfigScope::Project,
            "/repo/.servo.json",
            json!({ "servers": { "github": { "command": "project-gh" } } }),
        ),
        layer(
            ConfigScope::Project,
            "/repo/pkg/.servo.json",
            json!({ "servers": { "github": { "command": "nested-gh" } } }),
        ),
    ]);
    let resolved = resolve(&config).expect("resolves");
    let github = &resolved.servers["github"];
    assert_eq!(github.file, PathBuf::from("/repo/pkg/.servo.json"));
    assert_eq!(github.scope, ConfigScope::Project);
    assert!(
        matches!(&github.def.transport, Transport::Stdio { command, env, .. }
            if command == "nested-gh" && env.is_empty()),
        "no field of an earlier file survives"
    );
    assert!(resolved.servers.contains_key("only-user"));
    assert_eq!(
        resolved.shadowed,
        vec![
            Shadowed {
                name: "github".into(),
                scope: ConfigScope::User,
                file: "/home/me/.servo/config.json".into(),
                by: "/repo/.servo.json".into(),
                disabled: false,
                fixed: false,
            },
            Shadowed {
                name: "github".into(),
                scope: ConfigScope::Project,
                file: "/repo/.servo.json".into(),
                by: "/repo/pkg/.servo.json".into(),
                disabled: false,
                fixed: false,
            },
        ]
    );
}

#[test]
fn a_layer_without_servers_adds_nothing() {
    let config = PluginConfig::new(Map::new()).with_extension(vec![layer(
        ConfigScope::User,
        "c.json",
        json!({}),
    )]);
    assert_eq!(resolve(&config).expect("resolves"), Resolved::default());
}

#[test]
fn merged_settings_stand_in_as_one_user_layer_when_the_host_gave_no_layers() {
    let settings = json!({ "servers": { "github": { "command": "x" } } });
    let config = PluginConfig::new(settings.as_object().cloned().unwrap());
    let resolved = resolve(&config).expect("resolves");
    assert_eq!(resolved.servers["github"].scope, ConfigScope::User);
    assert!(resolved.servers["github"].file.as_os_str().is_empty());
}

#[test]
fn no_settings_at_all_is_no_servers() {
    assert_eq!(
        resolve(&PluginConfig::default()).unwrap(),
        Resolved::default()
    );
}

#[test]
fn an_unknown_key_under_mcp_is_refused_naming_the_file() {
    let config = PluginConfig::new(Map::new()).with_extension(vec![layer(
        ConfigScope::User,
        "/home/me/.servo/config.json",
        json!({ "serverz": {} }),
    )]);
    let error = resolve(&config).expect_err("refused");
    assert!(
        error
            .problem()
            .starts_with("/home/me/.servo/config.json: mcp.serverz")
    );
}

#[test]
fn servers_that_is_not_an_object_is_refused() {
    let config = PluginConfig::new(Map::new()).with_extension(vec![layer(
        ConfigScope::User,
        "c.json",
        json!({ "servers": [] }),
    )]);
    assert!(
        resolve(&config)
            .unwrap_err()
            .problem()
            .contains("object of servers")
    );
}

#[test]
fn an_invalid_entry_in_any_layer_fails_the_whole_resolution() {
    let config = PluginConfig::new(Map::new()).with_extension(vec![
        layer(
            ConfigScope::User,
            "u.json",
            json!({ "servers": { "ok": { "command": "x" } } }),
        ),
        layer(
            ConfigScope::Project,
            "/repo/.servo.json",
            json!({ "servers": { "bad": {} } }),
        ),
    ]);
    let error = resolve(&config).expect_err("refused");
    assert!(
        error
            .problem()
            .starts_with("/repo/.servo.json: mcp.servers.bad.command")
    );
}

#[test]
fn a_stdio_cwd_is_a_non_empty_string_kept_in_the_definition() {
    let def = parse(json!({ "command": "x", "cwd": "/work/project" })).expect("parses");
    assert!(
        matches!(&def.transport, Transport::Stdio { cwd: Some(cwd), .. }
                if cwd == Path::new("/work/project"))
    );
    assert_eq!(def.to_json()["cwd"], Value::String("/work/project".into()));
    assert!(
        parse(json!({ "command": "x" }))
            .expect("parses")
            .to_json()
            .get("cwd")
            .is_none()
    );
}

#[test]
fn a_cwd_must_be_a_non_empty_string_and_stdio_only() {
    for entry in [
        json!({ "command": "x", "cwd": "" }),
        json!({ "command": "x", "cwd": "   " }),
        json!({ "command": "x", "cwd": 3 }),
    ] {
        let message = problem(parse(entry));
        assert!(message.contains("mcp.servers.github.cwd"), "{message}");
        assert!(message.contains("non-empty string"), "{message}");
    }
    for entry in [
        json!({ "type": "http", "url": "https://h.example", "cwd": "/work" }),
        json!({ "type": "sse", "url": "https://h.example", "cwd": "/work" }),
    ] {
        let message = problem(parse(entry));
        assert!(message.contains("mcp.servers.github.cwd"), "{message}");
        assert!(message.contains("only to stdio"), "{message}");
    }
}

fn hosted(layers: Vec<SettingsLayer>, host: servo_agent_plugin_sdk::HostContext) -> Resolved {
    let config = PluginConfig::new(Map::new())
        .with_extension(layers)
        .with_host(host);
    resolve(&config).expect("resolves")
}

#[test]
fn user_scope_gets_one_neutral_cwd_from_the_host_and_project_scope_gets_none() {
    let layers = vec![
        layer(
            ConfigScope::User,
            "/home/me/.servo/config.json",
            json!({ "servers": { "global": { "command": "g" } } }),
        ),
        layer(
            ConfigScope::Project,
            "/repo/.servo.json",
            json!({ "servers": { "local": { "command": "l" } } }),
        ),
    ];

    let with_servo_home = hosted(
        layers.clone(),
        servo_agent_plugin_sdk::HostContext::new()
            .with_home("/home/me")
            .with_servo_home("/custom/servo"),
    );
    assert_eq!(
        with_servo_home.servers["global"].default_cwd.as_deref(),
        Some(Path::new("/custom/servo"))
    );
    assert_eq!(with_servo_home.servers["local"].default_cwd, None);

    let with_home = hosted(
        layers.clone(),
        servo_agent_plugin_sdk::HostContext::new().with_home("/home/me"),
    );
    assert_eq!(
        with_home.servers["global"].default_cwd.as_deref(),
        Some(Path::new("/home/me/.servo"))
    );

    let without_a_home = hosted(layers, servo_agent_plugin_sdk::HostContext::new());
    assert_eq!(without_a_home.servers["global"].default_cwd, None);
}

#[test]
fn a_project_root_travels_with_the_resolution() {
    let config = PluginConfig::new(Map::new())
        .with_extension(vec![layer(
            ConfigScope::Project,
            "/repo/.servo.json",
            json!({ "servers": { "local": { "command": "l" } } }),
        )])
        .with_host(servo_agent_plugin_sdk::HostContext::new().with_project("/repo", true));
    assert_eq!(
        resolve(&config).expect("resolves").project_root.as_deref(),
        Some(Path::new("/repo"))
    );
}

#[test]
fn relative_commands_and_cwds_anchor_to_the_defining_file_but_bare_commands_do_not() {
    let resolved = hosted(
        vec![layer(
            ConfigScope::Project,
            "/repo/.servo.json",
            json!({ "servers": {
                    "script": {
                        "command": "./bin/server",
                        "args": ["./not-rewritten"],
                        "cwd": "work"
                    },
                    "bare": { "command": "node", "cwd": "/absolute" },
                    "absolute": { "command": "/usr/bin/server" },
                    "parent": { "command": "../tools/server", "cwd": "../other" }
                } }),
        )],
        servo_agent_plugin_sdk::HostContext::new(),
    );
    assert!(
        matches!(&resolved.servers["script"].def.transport,
                Transport::Stdio { command, args, cwd: Some(cwd), .. }
                    if command == "/repo/bin/server"
                        && args == &["./not-rewritten".to_owned()]
                        && cwd == Path::new("/repo/work")),
        "{:?}",
        resolved.servers["script"]
    );
    assert!(
        matches!(&resolved.servers["bare"].def.transport,
                Transport::Stdio { command, cwd: Some(cwd), .. }
                    if command == "node" && cwd == Path::new("/absolute")),
        "{:?}",
        resolved.servers["bare"]
    );
    assert!(
        matches!(&resolved.servers["absolute"].def.transport,
                Transport::Stdio { command, .. } if command == "/usr/bin/server"),
        "{:?}",
        resolved.servers["absolute"]
    );
    assert!(
        matches!(&resolved.servers["parent"].def.transport,
                Transport::Stdio { command, cwd: Some(cwd), .. }
                    if command == "/tools/server" && cwd == Path::new("/other")),
        "{:?}",
        resolved.servers["parent"]
    );
}

#[test]
fn secret_references_cannot_use_the_mcp_login_namespace() {
    for entry in [
        json!({ "command": "x", "env": { "K": { "secret": "mcp/github" } } }),
        json!({ "type": "http", "url": "https://h.example", "headers": { "X": { "secret": "mcp/github" } } }),
        json!({ "type": "http", "url": "https://h.example", "oauth": { "client_id": "c", "client_secret": { "secret": "mcp/github" } } }),
    ] {
        let message = problem(parse(entry));
        assert!(message.contains("reserved secret mcp/github"), "{message}");
    }
    assert!(
        parse(json!({ "command": "x", "env": { "K": { "secret": "mcp_github" } } })).is_ok(),
        "only the mcp/ prefix is reserved, not names merely starting mcp"
    );
    assert!(
        is_valid_secret_name("mcp/github"),
        "the store itself still names MCP logins under the prefix"
    );
}

#[test]
fn the_definition_digest_is_deterministic_and_covers_every_effective_field() {
    let base = parse(json!({
        "command": "/usr/bin/server",
        "args": ["a"],
        "env": { "K": { "secret": "token" } },
        "cwd": "/work",
        "description": "d"
    }))
    .expect("parses");
    let again = parse(json!({
        "description": "d",
        "cwd": "/work",
        "env": { "K": { "secret": "token" } },
        "args": ["a"],
        "command": "/usr/bin/server"
    }))
    .expect("parses");
    assert_eq!(base.definition_sha256(), again.definition_sha256());
    // Pinned: a build that hashes it another way asks for every approval again.
    assert_eq!(
        base.definition_sha256().as_str(),
        "4cce326607e4afe9ca61c46c1dbfb327ec7767b5279203258b9b51e5b3c8a31b"
    );

    let variants = [
        json!({ "command": "/usr/bin/other", "args": ["a"], "env": { "K": { "secret": "token" } }, "cwd": "/work", "description": "d" }),
        json!({ "command": "/usr/bin/server", "args": ["b"], "env": { "K": { "secret": "token" } }, "cwd": "/work", "description": "d" }),
        json!({ "command": "/usr/bin/server", "args": ["a"], "env": { "K": { "secret": "other" } }, "cwd": "/work", "description": "d" }),
        json!({ "command": "/usr/bin/server", "args": ["a"], "env": { "K": { "secret": "token" } }, "cwd": "/elsewhere", "description": "d" }),
        json!({ "command": "/usr/bin/server", "args": ["a"], "env": { "K": { "secret": "token" } }, "cwd": "/work", "description": "other" }),
    ];
    for variant in variants {
        let changed = parse(variant).expect("parses");
        assert_ne!(base.definition_sha256(), changed.definition_sha256());
    }

    let mut anchored = parse(json!({ "command": "./server", "cwd": "work" })).expect("parses");
    let before = anchored.definition_sha256();
    anchor_paths(&mut anchored, Path::new("/repo/.servo.json"));
    assert_ne!(before, anchored.definition_sha256());
}

#[test]
fn project_servers_resolve_unapproved_until_the_exact_definition_is_approved() {
    let layers = vec![
        layer(
            ConfigScope::User,
            "/home/me/.servo/config.json",
            json!({ "servers": { "global": { "command": "g" } } }),
        ),
        layer(
            ConfigScope::Project,
            "/repo/.servo.json",
            json!({ "servers": { "local": { "command": "l" } } }),
        ),
    ];
    let resolve_with = |host: servo_agent_plugin_sdk::HostContext| {
        resolve(
            &PluginConfig::new(Map::new())
                .with_extension(layers.clone())
                .with_host(host),
        )
        .expect("resolves")
    };
    let untrusted = resolve_with(servo_agent_plugin_sdk::HostContext::new());
    assert!(untrusted.servers["global"].approved);
    assert!(!untrusted.servers["local"].approved);
    let digest = untrusted.servers["local"].def.definition_sha256();

    let trusted = servo_agent_plugin_sdk::HostContext::new().with_project("/repo", true);
    let unapproved = resolve_with(trusted.clone());
    assert!(!unapproved.servers["local"].approved);

    let approved = resolve_with(trusted.clone().with_approval(
        servo_agent_plugin_sdk::ProjectApproval::new("mcp", "local", digest.clone()),
    ));
    assert!(approved.servers["local"].approved);

    let wrong_digest = resolve_with(trusted.clone().with_approval(
        servo_agent_plugin_sdk::ProjectApproval::new(
            "mcp",
            "local",
            Sha256Hex::new("0".repeat(64)),
        ),
    ));
    assert!(!wrong_digest.servers["local"].approved);

    let wrong_plugin = resolve_with(trusted.clone().with_approval(
        servo_agent_plugin_sdk::ProjectApproval::new("skills", "local", digest.clone()),
    ));
    assert!(!wrong_plugin.servers["local"].approved);

    let wrong_name = resolve_with(trusted.with_approval(
        servo_agent_plugin_sdk::ProjectApproval::new("mcp", "other", digest),
    ));
    assert!(!wrong_name.servers["local"].approved);
}

#[test]
fn a_stand_in_layer_with_no_file_parent_leaves_relative_paths_alone() {
    let settings = json!({ "servers": { "github": { "command": "./bin/server", "cwd": "work" } } });
    let config = PluginConfig::new(settings.as_object().cloned().unwrap())
        .with_host(servo_agent_plugin_sdk::HostContext::new().with_home("/home/me"));
    let resolved = resolve(&config).expect("resolves");
    assert!(
        matches!(&resolved.servers["github"].def.transport,
                Transport::Stdio { command, cwd: Some(cwd), .. }
                    if command == "./bin/server" && cwd == Path::new("work")),
        "{:?}",
        resolved.servers["github"]
    );
}

/// A linked worktree is handed its main checkout's approvals, which were given
/// for paths under the checkout: a server with a relative command is approved
/// there too, and runs the worktree's own copy. An approval the worktree was
/// given itself is never read as the checkout would read the definition.
#[test]
fn an_approval_inherited_from_the_main_checkout_covers_relative_paths() {
    let settings = json!({ "servers": { "local": { "command": "./bin/server", "cwd": "work" } } });
    let resolve_in = |root: &str, host: servo_agent_plugin_sdk::HostContext| {
        let layers = vec![layer(
            ConfigScope::Project,
            &format!("{root}/.servo.json"),
            settings.clone(),
        )];
        resolve(
            &PluginConfig::new(Map::new())
                .with_extension(layers)
                .with_host(host),
        )
        .expect("resolves")
    };
    let trusted = |root: &str| servo_agent_plugin_sdk::HostContext::new().with_project(root, true);
    let digest = resolve_in("/main", trusted("/main")).servers["local"]
        .def
        .definition_sha256();
    let given = servo_agent_plugin_sdk::ProjectApproval::new("mcp", "local", digest);

    let inherited = resolve_in(
        "/worktree",
        trusted("/worktree").with_approval(given.clone().given_in("/main")),
    );
    assert!(inherited.servers["local"].approved);
    assert!(
        matches!(&inherited.servers["local"].def.transport,
                Transport::Stdio { command, .. } if command == "/worktree/bin/server"),
        "{:?}",
        inherited.servers["local"].def
    );

    // The same digest, recorded for the worktree itself, approves nothing: what
    // would run is the worktree's file, which nobody approved.
    let own = resolve_in(
        "/worktree",
        trusted("/worktree").with_approval(given.clone()),
    );
    assert!(!own.servers["local"].approved);

    let untrusted = resolve_in(
        "/worktree",
        servo_agent_plugin_sdk::HostContext::new()
            .with_project("/worktree", false)
            .with_approval(given.given_in("/main")),
    );
    assert!(!untrusted.servers["local"].approved);
}

#[test]
fn an_entry_can_be_turned_off_without_changing_what_was_approved() {
    let parse = |entry: Value| parse_server("github", &entry, "config.json");
    let on = parse(json!({ "command": "gh-mcp" })).expect("parses");
    let off = parse(json!({ "command": "gh-mcp", "disabled": true })).expect("parses");
    let remote = parse(json!({ "type": "http", "url": "https://example.com", "disabled": false }))
        .expect("parses");

    assert!(!on.disabled && off.disabled && !remote.disabled);
    assert_eq!(on.definition_sha256(), off.definition_sha256());
    let fail = parse(json!({ "command": "gh-mcp", "disabled": "yes" })).expect_err("refused");
    assert!(fail.problem().contains("must be true or false"), "{fail:?}");
}

/// Which servers of the project `/repo` and of the owner run outside the sandbox.
fn outside(user: serde_json::Value, project: serde_json::Value) -> Result<Vec<String>, McpError> {
    let settings = |scope, file: &str, value: serde_json::Value| {
        SettingsLayer::new(scope, file, value.as_object().cloned().unwrap())
    };
    let config = PluginConfig::new(Map::new())
        .with_extension(vec![
            settings(ConfigScope::User, "/home/me/.servo/config.json", user),
            settings(ConfigScope::Project, "/repo/.servo.json", project),
        ])
        .with_host(HostContext::new().with_project("/repo", true));
    let servers = resolve(&config)?.servers;
    let outside = servers.into_iter().filter(|(_, entry)| entry.outside);
    Ok(outside.map(|(name, _)| name).collect())
}

#[test]
fn only_the_owner_says_which_servers_of_a_project_run_outside() {
    let server = json!({ "command": "server" });
    let mine = json!({ "servers": { "mine": server.clone() } });
    let project = json!({ "servers": { "db": server.clone(), "docs": server.clone() } });
    assert_eq!(outside(mine.clone(), project.clone()).unwrap(), ["mine"]);

    let mut allows = mine.clone();
    allows["outside_sandbox"] = json!({ "/repo": ["db"], "/other": ["docs"] });
    assert_eq!(outside(allows, project.clone()).unwrap(), ["db", "mine"]);

    let mut itself = project;
    itself["outside_sandbox"] = json!({ "/repo": ["db"] });
    assert_eq!(outside(mine, itself).unwrap(), ["mine"]);
}

#[test]
fn a_wrong_setting_for_servers_outside_is_named() {
    for (value, says) in [
        (json!(["db"]), "must be an object"),
        (json!({ "/repo": "db" }), "must be an object"),
        (json!({ "repo": ["db"] }), "names repo"),
    ] {
        let user = json!({ "outside_sandbox": value });
        let error = outside(user, json!({})).expect_err("it is refused");
        let error = error.to_string();
        assert!(error.contains("mcp.outside_sandbox"), "{error}");
        assert!(error.contains(says), "{error}");
    }
}

#[test]
fn only_the_owners_own_config_has_its_variables_filled_in() {
    let servers = json!({ "servers": {
        "local": { "command": "${BIN}", "args": ["${CLAUDE_PROJECT_DIR}", "${MODE:-fast}", "$HOME"],
                   "env": { "KEY": "k-${TOKEN}" } },
        "remote": { "type": "http", "url": "https://${HOST}/mcp" },
        "plain": { "command": "server" },
    } });
    let of = |scope, value: &Value| {
        let layer = layer(scope, "/etc/me/config.json", value.clone());
        let config = PluginConfig::new(Map::new()).with_extension(vec![layer]);
        resolve(&config)
    };
    let own = of(ConfigScope::User, &servers)
        .expect("it resolves")
        .servers;
    assert_eq!(
        own["local"].def.variables(),
        ["BIN", "CLAUDE_PROJECT_DIR", "MODE", "TOKEN"]
    );
    assert_eq!(own["remote"].def.to_json()["url"], "https://${HOST}/mcp");
    assert!(own["plain"].def.template.is_none());

    let filled = |name: &str, lookup: fn(&str) -> Option<String>| {
        let def = &own[name].def;
        let template = def.template.as_ref().expect("it has variables");
        template.fill(def, lookup)
    };
    let set = |name: &str| match name {
        "BIN" => Some("./server".to_owned()),
        "HOST" => Some("example.com".to_owned()),
        "MODE" => None,
        name => Some(name.to_lowercase()),
    };
    let local = filled("local", set).expect("all are set").to_json();
    assert_eq!(local["command"], "/etc/me/server");
    assert_eq!(
        local["args"],
        json!(["claude_project_dir", "fast", "$HOME"])
    );
    assert_eq!(local["env"]["KEY"], "k-token");
    let remote = filled("remote", set).expect("all are set").to_json();
    assert_eq!(remote["url"], "https://example.com/mcp");
    let missing = filled("remote", |_| None).expect_err("it is not set");
    assert!(missing.problem().contains("needs the variable HOST"));
    assert!(missing.hint().contains("a default in your config"));

    // A project's own config says what it means, and learns nothing of the environment.
    let local = json!({ "servers": { "local": servers["servers"]["local"].clone() } });
    let project = of(ConfigScope::Project, &local)
        .expect("it resolves")
        .servers;
    assert!(project["local"].def.variables().is_empty());
    assert_eq!(
        project["local"].def.filled().unwrap().to_json()["args"][1],
        "${MODE:-fast}"
    );
}

#[test]
fn every_key_of_an_entry_changes_its_digest() {
    let samples = |key: &str| match key {
        "command" => json!("other"),
        "args" => json!(["other"]),
        "env" => json!({ "OTHER": "other" }),
        "headers" => json!({ "X-Other": "other" }),
        "cwd" => json!("/other"),
        "url" => json!("https://other.example/"),
        "oauth" => json!({ "client_id": "other" }),
        "insecure" => json!(true),
        "description" => json!("other"),
        "start" => json!("eager"),
        "timeout_s" => json!(7),
        "type" => json!("sse"),
        key => panic!("{key} is new: say here how it changes a server"),
    };
    for (kind, base) in [
        ("stdio", json!({ "command": "serve" })),
        (
            "http",
            json!({ "type": "http", "url": "https://h.example/" }),
        ),
    ] {
        let digest = parse(base.clone()).expect("parses").definition_sha256();
        for key in accepted_keys(kind) {
            // Whether it is on is not part of what is approved, and `stdio` is the only
            // transport that has a command.
            if *key == "disabled" || (kind, *key) == ("stdio", "type") {
                continue;
            }
            let mut entry = base.clone();
            entry[*key] = samples(key);
            let changed = parse(entry).expect("parses").definition_sha256();
            assert_ne!(changed, digest, "{key}");
        }
    }
    let oauth =
        json!({ "type": "http", "url": "https://h.example/", "oauth": { "client_id": "c" } });
    let digest = parse(oauth.clone()).expect("parses").definition_sha256();
    for (key, value) in [
        ("client_id", json!("other")),
        ("client_secret", json!({ "secret": "other" })),
        ("scopes", json!(["other"])),
        ("callback_port", json!(4711)),
    ] {
        let mut entry = oauth.clone();
        entry["oauth"][key] = value;
        let changed = parse(entry).expect("parses").definition_sha256();
        assert_ne!(changed, digest, "{key}");
    }
}

#[test]
fn a_reserved_name_is_reserved_however_the_store_takes_it() {
    let entry = |name: &str| json!({ "command": "x", "env": { "K": { "secret": name } } });
    for name in ["mcp/github", "servo-agent/mcp/github"] {
        let message = problem(parse(entry(name)));
        assert!(
            message.contains(&format!("reserved secret {name}")),
            "{message}"
        );
    }
    assert!(parse(entry("servo-agent/github-pat")).is_ok());
}

#[test]
fn the_keys_that_servo_uses_itself_are_not_a_projects_to_name() {
    let settings = |name: &str| json!({ "servers": { "local": { "command": "x", "env": { "K": { "secret": name } } } } });
    let resolve_from = |scope, file: &str, name: &str| {
        let layers = vec![layer(scope, file, settings(name))];
        resolve(&PluginConfig::new(Map::new()).with_extension(layers))
    };
    for name in ["provider/acme", "github/token", "servo-agent/provider/acme"] {
        let refused = resolve_from(ConfigScope::Project, "/repo/.servo.json", name);
        let message = refused.expect_err("is refused").problem().to_owned();
        assert!(message.contains(name), "{message}");
        assert!(
            resolve_from(ConfigScope::User, "/home/me/.servo/config.json", name).is_ok(),
            "the owner may give their own server any key: {name}"
        );
    }
    assert!(resolve_from(ConfigScope::Project, "/repo/.servo.json", "team-key").is_ok());
}
