//! A session on the Anthropic Messages API, from a config file to a stored
//! request: the shipped binary has to select the provider, keep signed thinking
//! across processes, and build the same bytes again from its log.

#![cfg(unix)]

use std::path::Path;
use std::process::Output;

use serde_json::{Value, json};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::mock::messages::signature_of;
use servo_agent_e2e::common::scenario::{Reply, ToolCall};

fn configure(home: &Path, mock: &Mock, caching: &Value) {
    let config = json!({
        "model": {"default": "anthropic/claude-opus-5-6"},
        "providers": {"anthropic": {
            "api": "messages",
            "base_url": mock.base_url(),
            "api_key_env": "MOCK_API_KEY",
            "caching": caching,
        }},
    });
    std::fs::create_dir_all(home.join(".servo")).expect("the servo home");
    std::fs::write(home.join(".servo/config.json"), config.to_string()).expect("the config");
}

fn servo(home: &Path, args: &[&str]) -> Output {
    harness::command(home, "")
        .env_remove("SERVO_MODEL")
        .env_remove("SERVO_BASE_URL")
        .env_remove("SERVO_API_KEY_ENV")
        .args(args)
        .output()
        .expect("servo runs")
}

fn succeeds(home: &Path, args: &[&str]) -> String {
    let output = servo(home, args);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "servo {args:?}: {stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
}

fn events(home: &Path) -> (String, Vec<Value>) {
    let mut sessions = std::fs::read_dir(home.join(".servo/sessions"))
        .expect("a session was stored")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir());
    let session = sessions.next().expect("a session was stored");
    assert!(sessions.next().is_none(), "every turn was one session");
    let log = std::fs::read_to_string(session.path().join("events.jsonl")).expect("its log");
    let events = log
        .lines()
        .map(|line| serde_json::from_str(line).expect("an event"))
        .collect();
    (session.file_name().to_string_lossy().into_owned(), events)
}

/// Every signature in a request, in the order it carries them.
fn signatures(request: &Value) -> Vec<String> {
    request["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .flat_map(|message| message["content"].as_array().expect("blocks"))
        .filter_map(|block| block["signature"].as_str().map(str::to_owned))
        .collect()
}

fn thinks(thought: &str, text: &str) -> Reply {
    Reply {
        reasoning: Some(thought.to_owned()),
        text: Some(text.to_owned()),
        ..Reply::default()
    }
}

#[test]
fn a_session_keeps_its_thinking_recovers_from_a_refusal_and_can_be_inspected() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![
        Reply {
            reasoning: Some("look first".to_owned()),
            tool_calls: vec![ToolCall {
                name: "bash".to_owned(),
                arguments: json!({
                    "command": "echo from-the-shell",
                    "description": "Print a word",
                }),
            }],
            ..Reply::default()
        },
        thinks("now answer", "It said from-the-shell."),
        Reply {
            status: Some(400),
            error_body: Some(json!({"type": "error", "error": {
                "type": "invalid_request_error",
                "message": "messages.1.content.0: Invalid `signature` in `thinking` block",
            }})),
            ..Reply::default()
        },
        thinks("start over", "Recovered."),
        thinks("carry on", "Still here."),
    ]);
    configure(home.path(), &mock, &json!({"ttl": "1h"}));

    let said = succeeds(home.path(), &["run", "what does it say?"]);
    assert!(said.contains("It said from-the-shell."), "{said}");
    let said = succeeds(home.path(), &["run", "-r", "and now?"]);
    assert!(said.contains("Recovered."), "{said}");
    let said = succeeds(home.path(), &["run", "-r", "still there?"]);
    assert!(said.contains("Still here."), "{said}");
    assert_eq!(mock.failures(), Vec::<String>::new());

    let requests = mock.requests();
    let carried: Vec<_> = requests.iter().map(signatures).collect();
    let signed = |thoughts: &[&str]| -> Vec<String> {
        thoughts
            .iter()
            .map(|thought| signature_of(thought))
            .collect()
    };
    assert_eq!(
        carried,
        [
            signed(&[]),
            signed(&["look first"]),
            signed(&["look first", "now answer"]),
            signed(&[]),
            signed(&["start over"]),
        ]
    );
    let second = &requests[1];
    assert_eq!(
        second["messages"][1]["content"][1]["type"], "tool_use",
        "the thought comes before the call it led to: {second}"
    );
    assert_eq!(second["messages"][2]["content"][0]["type"], "tool_result");
    let result = &second["messages"][2]["content"][0];
    assert_ne!(result["is_error"], true, "{result}");
    assert!(
        result["content"].to_string().contains("from-the-shell"),
        "the command ran: {result}"
    );
    let marker = json!({"type": "ephemeral", "ttl": "1h"});
    assert_eq!(second["cache_control"], marker);
    assert_eq!(second["system"][0]["cache_control"], marker);
    assert_eq!(second["thinking"]["type"], "adaptive");

    let (session, events) = events(home.path());
    let of = |kind: &str| events.iter().filter(|event| event["type"] == kind).count();
    assert_eq!((of("model.request"), of("thinking.dropped")), (5, 1));
    for event in events
        .iter()
        .filter(|event| event["type"] == "model.request")
    {
        let seq = event["seq"].to_string();
        let report = succeeds(
            home.path(),
            &["session", "inspect", "request", &session, &seq],
        );
        assert!(
            report.contains("the replayed bytes match the record"),
            "{report}"
        );
    }
}

#[test]
fn a_whole_reply_and_a_turned_off_cache_work_too() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![thinks("brief", "Hello.")]);
    configure(home.path(), &mock, &json!({"mode": "none"}));
    let said = succeeds(home.path(), &["run", "--no-stream", "hi"]);
    assert!(said.contains("Hello."), "{said}");
    let request = &mock.requests()[0];
    assert_eq!(request["stream"], false);
    assert!(!request.to_string().contains("cache_control"), "{request}");
}

#[test]
fn a_parameter_the_api_does_not_have_is_refused_before_anything_is_sent() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    configure(home.path(), &mock, &json!({}));
    let path = home.path().join(".servo/config.json");
    let config = std::fs::read_to_string(&path).expect("the config");
    let config = config.replacen(
        r#""api":"messages""#,
        r#""api":"messages","extra_body":{"temperature":0.2}"#,
        1,
    );
    assert!(config.contains("temperature"), "{config}");
    std::fs::write(&path, config).expect("the config");
    let output = servo(home.path(), &["run", "hi"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("temperature"), "{stderr}");
    assert_eq!(mock.received(), 0);
}
