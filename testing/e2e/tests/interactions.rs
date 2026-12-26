//! A session on the Google Interactions API, from a config file to a stored
//! request: the shipped binary has to select the provider, carry the whole
//! conversation with every request, and build the same bytes again from its log.

#![cfg(unix)]

use std::path::Path;
use std::process::Output;

use serde_json::{Value, json};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::mock::interactions::signature_of;
use servo_agent_e2e::common::scenario::{Reply, ToolCall};

fn configure(home: &Path, mock: &Mock, extra_body: &Value) {
    let config = json!({
        "model": {"default": "google/gemini-test"},
        "providers": {"google": {
            "api": "interactions",
            "base_url": mock.base_url(),
            "api_key_env": "MOCK_API_KEY",
            "extra_body": extra_body,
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

/// The types of a request's steps, in order.
fn steps(request: &Value) -> Vec<&str> {
    request["input"]
        .as_array()
        .expect("steps")
        .iter()
        .map(|step| step["type"].as_str().expect("a type"))
        .collect()
}

/// Every signature in a request, in the order it carries them.
fn signatures(request: &Value) -> Vec<&str> {
    request["input"]
        .as_array()
        .expect("steps")
        .iter()
        .filter_map(|step| step["signature"].as_str())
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
fn a_session_carries_its_thinking_across_processes_and_can_be_inspected() {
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
        thinks("carry on", "Still here."),
    ]);
    configure(home.path(), &mock, &json!({}));

    let said = succeeds(home.path(), &["run", "what does it say?"]);
    assert!(said.contains("It said from-the-shell."), "{said}");
    let said = succeeds(home.path(), &["run", "-r", "still there?"]);
    assert!(said.contains("Still here."), "{said}");
    assert_eq!(mock.failures(), Vec::<String>::new());

    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(
        steps(&requests[1]),
        ["user_input", "thought", "function_call", "function_result"]
    );
    assert_eq!(
        steps(&requests[2]),
        [
            "user_input",
            "thought",
            "function_call",
            "function_result",
            "thought",
            "model_output",
            "user_input"
        ]
    );
    assert_eq!(
        signatures(&requests[2]),
        [signature_of("look first"), signature_of("now answer")]
    );
    assert_eq!(
        requests[2]["input"][1]["summary"],
        json!([{"type": "text", "text": "look first"}])
    );
    let result = &requests[1]["input"][3];
    assert_eq!(result["name"], "bash");
    assert_ne!(result["is_error"], true, "{result}");
    assert!(
        result["result"].to_string().contains("from-the-shell"),
        "the command ran: {result}"
    );

    let (session, events) = events(home.path());
    let sent: Vec<_> = events
        .iter()
        .filter(|event| event["type"] == "model.request")
        .collect();
    assert_eq!(sent.len(), 3);
    for event in sent {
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
fn a_whole_reply_works_too() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![thinks("brief", "Hello.")]);
    configure(home.path(), &mock, &json!({"service_tier": "flex"}));
    let said = succeeds(home.path(), &["run", "--no-stream", "hi"]);
    assert!(said.contains("Hello."), "{said}");
    let request = &mock.requests()[0];
    assert_eq!(request["stream"], false);
    assert_eq!(request["service_tier"], "flex");
}

#[test]
fn a_rejected_key_says_what_to_check() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![Reply {
        status: Some(401),
        error_body: Some(json!({"error": {
            "code": "authentication", "message": "The API key is invalid."
        }})),
        ..Reply::default()
    }]);
    configure(home.path(), &mock, &json!({}));
    let output = servo(home.path(), &["run", "hi"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("The API key is invalid."), "{stderr}");
    assert!(stderr.contains("MOCK_API_KEY"), "{stderr}");
    assert_eq!(mock.received(), 1, "a bad key is not tried again");
}

#[test]
fn a_request_that_would_be_stored_is_refused_before_anything_is_sent() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    configure(home.path(), &mock, &json!({"store": true}));
    let output = servo(home.path(), &["run", "hi"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("remove store"), "{stderr}");
    assert_eq!(mock.received(), 0);
}
