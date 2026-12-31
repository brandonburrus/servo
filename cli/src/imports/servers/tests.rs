use super::*;

const HOME: &str = "/home/me";

fn read(tool: Tool, server: Value) -> Result<Server, String> {
    let written = Map::from_iter([("one".to_owned(), server)]);
    let (mut servers, mut refused) = all(tool, &written, Path::new(HOME));
    match servers.pop() {
        Some(server) => Ok(server),
        None => Err(refused.remove(0).why),
    }
}

/// The entry of `server`, and its stored values.
fn entry(tool: Tool, server: Value) -> (Value, Vec<(String, String)>) {
    let server = read(tool, server).expect("it can be copied");
    let (entry, stored) = server.entry(|_| false);
    let stored = stored.into_iter();
    let stored = stored.map(|(name, value)| (name, value.expose_secret().to_owned()));
    (entry, stored.collect())
}

fn why(tool: Tool, server: Value) -> String {
    read(tool, server).expect_err("it cannot be copied")
}

fn env(tool: Tool, value: &str) -> Result<Value, String> {
    let server = read(tool, json!({ "command": "a", "env": { "X": value } }))?;
    Ok(server.shape()["env"]["X"].clone())
}

#[test]
fn a_value_goes_to_the_keychain_whatever_its_name_says() {
    let written = json!({ "command": "a", "env": { "PLAIN_NAME": "v", "EMPTY": "", "N": 3 } });
    let (entry, stored) = entry(Tool::Claude, written);
    let secret = |name: &str| json!({ "secret": name });
    assert_eq!(entry["env"]["PLAIN_NAME"], secret("one/plain_name"));
    assert_eq!(entry["env"]["EMPTY"], "");
    assert_eq!(entry["env"]["N"], secret("one/n"));
    let mut stored: Vec<_> = stored
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    stored.sort_unstable();
    assert_eq!(stored, [("one/n", "3"), ("one/plain_name", "v")]);
}

#[test]
fn a_taken_name_gets_a_number_and_a_server_never_shows_a_value() {
    let server = json!({ "command": "a", "env": { "K": "hidden", "k": "too" } });
    let server = read(Tool::Cursor, server).unwrap();
    assert!(!format!("{server:?}").contains("hidden"));
    let (_, stored) = server.entry(|name| name == "one/k");
    let names: Vec<&str> = stored.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["one/k-2", "one/k-3"]);
}

#[test]
fn each_form_of_a_variable_becomes_servos() {
    for (tool, written, read) in [
        (Tool::Claude, "${A}", "${A}"),
        (Tool::Claude, "${A:-b}", "${A:-b}"),
        (Tool::Copilot, "$A/${B}", "${A}/${B}"),
        (Tool::Cursor, "${env:A}", "${A}"),
        (Tool::Cursor, "${env:A}:${userHome}", "${A}:/home/me"),
        (Tool::OpenCode, "x {env:A}", "x ${A}"),
        (Tool::Pi, "${A}", "${A}"),
    ] {
        assert_eq!(env(tool, written), Ok(json!(read)), "{written}");
    }
    for (tool, written, why) in [
        (Tool::Claude, "${A:?b}", "${A:?b}"),
        (Tool::Cursor, "${workspaceFolder}", "${workspaceFolder}"),
        (Tool::Codex, "${A}", "only Servo would fill in"),
        (Tool::OpenCode, "{file:~/key}", "comes from a file"),
        (Tool::OpenCode, "{env:a b}", "names no variable"),
        (Tool::Pi, "!pass show key", "comes from a command"),
    ] {
        let said = env(tool, written).expect_err(written);
        assert!(said.contains(why), "{said}");
    }
}

#[test]
fn a_key_where_the_config_would_show_it_is_not_copied() {
    let key = "sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    for server in [
        json!({ "command": "a", "args": ["--api-key", "abc"] }),
        json!({ "command": "a", "args": ["--token=abc"] }),
        json!({ "command": "a", "args": ["--header", "Authorization: Bearer abc"] }),
        json!({ "command": "a", "args": [key] }),
        json!({ "type": "http", "url": "https://x.example/mcp?api_key=abc" }),
        json!({ "command": "a", "env": { "X": format!("${{A:-{key}}}") } }),
    ] {
        let said = why(Tool::Claude, server);
        assert!(said.contains("what looks like a key"), "{said}");
        assert!(!said.contains("abc") && !said.contains(key), "{said}");
    }
    for server in [
        json!({ "command": "a", "args": ["--api-key", "${KEY}"] }),
        json!({ "command": "a", "args": ["--key-file", "/etc/key"] }),
        json!({ "type": "http", "url": "https://x.example/mcp?api_key=${KEY}" }),
    ] {
        assert!(read(Tool::Claude, server.clone()).is_ok(), "{server}");
    }
}

#[test]
fn what_a_server_needs_and_servo_has_not_is_the_reason() {
    for (server, reason) in [
        (json!("a"), "not an object"),
        (json!({}), "no command"),
        (json!({ "type": "ws", "url": "wss://x" }), "transport ws"),
        (json!({ "command": "./run" }), "relative"),
        (json!({ "command": "a", "cwd": "sub" }), "whole path"),
        (json!({ "command": "a", "envFile": ".env" }), "in a file"),
        (
            json!({ "command": "a", "env": { "X": "a\nb" } }),
            "more than one line",
        ),
        (
            json!({ "url": "https://x.example", "headersHelper": "x" }),
            "come from a program",
        ),
        (
            json!({ "url": "https://x.example", "oauth": { "clientSecret": "x" } }),
            "a secret of a client",
        ),
        (json!({ "command": "a", "timeout": 0 }), "timeout"),
        (json!({ "url": "http://x.example" }), ""),
    ] {
        let said = why(Tool::Claude, server);
        assert!(said.contains(reason) && !said.is_empty(), "{said}");
    }
}

#[test]
fn an_address_keeps_its_headers_and_its_sign_in() {
    let (codex, stored) = entry(
        Tool::Codex,
        json!({
            "url": "http://localhost:3000/mcp",
            "bearer_token_env_var": "TOKEN",
            "env_http_headers": { "X-Team": "TEAM" },
            "tool_timeout_sec": 90,
            "scopes": ["read"]
        }),
    );
    assert_eq!(
        codex,
        json!({
            "type": "http",
            "url": "http://localhost:3000/mcp",
            "insecure": true,
            "headers": { "Authorization": "Bearer ${TOKEN}", "X-Team": "${TEAM}" },
            "timeout_s": 90,
            "oauth": { "scopes": ["read"] }
        })
    );
    assert!(stored.is_empty());
    let sign_in = json!({ "url": "https://x.example", "oauth": { "clientId": "me" } });
    assert_eq!(
        entry(Tool::Claude, sign_in).0["oauth"],
        json!({ "client_id": "me" })
    );
}

#[test]
fn what_is_off_or_limited_there_is_told_apart() {
    let server = |more: Value| {
        let mut server = json!({ "command": "a" });
        let fields = server.as_object_mut().unwrap();
        fields.extend(more.as_object().unwrap().clone());
        let server = read(Tool::Codex, server).unwrap();
        (server.off, server.limited)
    };
    assert_eq!(server(json!({})), (false, false));
    assert_eq!(server(json!({ "enabled": false })), (true, false));
    assert_eq!(server(json!({ "enabled_tools": ["x"] })), (false, true));
    assert_eq!(server(json!({ "tools": ["*"] })), (false, false));
    assert_eq!(server(json!({ "disabled_tools": [] })), (false, false));
}

#[test]
fn a_name_is_made_one_that_servo_takes_and_two_do_not_share_it() {
    let written = json!({ "My Server": { "command": "a" }, "my-server": { "command": "b" } });
    let (servers, refused) = all(Tool::Claude, written.as_object().unwrap(), Path::new(HOME));
    assert_eq!((servers.len(), refused.len()), (1, 1));
    assert!(refused[0].why.contains(&servers[0].name), "{refused:?}");
}
