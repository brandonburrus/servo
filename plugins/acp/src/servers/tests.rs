use serde_json::{Value, json};

use super::*;

fn of(servers: Value) -> Vec<GivenServer> {
    given(serde_json::from_value(servers).expect("they are servers"))
}

#[test]
fn each_way_to_reach_a_server_is_taken() {
    let servers = of(json!([
        {"name": "a", "command": "/bin/a", "args": ["-x"], "env": [{"name": "K", "value": "v"}]},
        {"type": "http", "name": "b", "url": "https://b", "headers": [{"name": "H", "value": "v"}]},
        {"type": "sse", "name": "c", "url": "https://c", "headers": []},
        {"type": "acp", "name": "d", "id": "x"},
    ]));
    let one = |values: &[(&str, &str)]| {
        let values = values.iter();
        values
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    };
    let wanted = [
        GivenServer::new(
            "a",
            ServerReached::Stdio {
                command: "/bin/a".to_owned(),
                args: vec!["-x".to_owned()],
                env: one(&[("K", "v")]),
            },
        ),
        GivenServer::new(
            "b",
            ServerReached::Http {
                url: "https://b".to_owned(),
                headers: one(&[("H", "v")]),
            },
        ),
        GivenServer::new(
            "c",
            ServerReached::Sse {
                url: "https://c".to_owned(),
                headers: one(&[]),
            },
        ),
    ];
    assert!(servers == wanted, "{servers:?}");
}

#[test]
fn the_chat_names_each_server_and_its_command() {
    let said = |given: Value| said(&serde_json::from_value(given).expect("an answer"));
    assert_eq!(said(json!({"waits": false, "servers": []})), None);
    let waits = said(json!({"waits": true, "servers": []})).expect("it is said");
    assert!(waits.contains("once this turn is over"));
    let both = said(json!({"waits": false, "servers": [
        {"name": "a", "command": "mcp-a", "detail": "npx"},
        {"name": "b", "detail": "it needs https"},
    ]}));
    let wanted = "MCP servers:\n\n- `mcp-a`: `npx`\n- `b` is left out: it needs https";
    assert_eq!(both.as_deref(), Some(wanted));
}
