//! A session on the OpenAI Responses API, from a config file to a stored request:
//! the shipped binary has to select the provider, keep encrypted thinking across
//! processes, and build the same bytes again from its log.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::{Value, json};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::mock::responses::encrypted;
use servo_agent_e2e::common::scenario::{Reply, ToolCall};

fn configure(home: &Path, mock: &Mock, provider: &Value) {
    let mut entry = json!({
        "api": "responses",
        "base_url": mock.base_url(),
        "api_key_env": "MOCK_API_KEY",
    });
    for (key, value) in provider.as_object().expect("an object") {
        entry[key] = value.clone();
    }
    let config = json!({
        "model": {"default": "openai/gpt-test"},
        "providers": {"openai": entry},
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

/// The stored sessions' directories, oldest first.
fn sessions(home: &Path) -> Vec<PathBuf> {
    let mut sessions: Vec<PathBuf> = std::fs::read_dir(home.join(".servo/sessions"))
        .expect("a session was stored")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    sessions.sort();
    sessions
}

fn events(session: &Path) -> Vec<Value> {
    std::fs::read_to_string(session.join("events.jsonl"))
        .expect("its log")
        .lines()
        .map(|line| serde_json::from_str(line).expect("an event"))
        .collect()
}

fn id(session: &Path) -> &str {
    let name = session.file_name().expect("a name");
    name.to_str().expect("text")
}

/// The items of a request that have `key`, as what it holds.
fn each(request: &Value, key: &str) -> Vec<String> {
    request["input"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item[key].as_str().map(str::to_owned))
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
            text: Some("Looking.".to_owned()),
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
            error_body: Some(json!({"error": {
                "type": "invalid_request_error",
                "code": "invalid_encrypted_content",
                "message": "The encrypted content could not be verified.",
            }})),
            ..Reply::default()
        },
        thinks("start over", "Recovered."),
        thinks("carry on", "Still here."),
        thinks("elsewhere", "From the fork."),
    ]);
    configure(home.path(), &mock, &json!({}));

    let said = succeeds(home.path(), &["run", "what does it say?"]);
    assert!(said.contains("It said from-the-shell."), "{said}");
    let said = succeeds(home.path(), &["run", "-r", "and now?"]);
    assert!(said.contains("Recovered."), "{said}");
    let said = succeeds(home.path(), &["run", "-r", "still there?"]);
    assert!(said.contains("Still here."), "{said}");
    let session = sessions(home.path()).remove(0);
    succeeds(home.path(), &["session", "fork", id(&session)]);
    let said = succeeds(home.path(), &["run", "-r", "and here?"]);
    assert!(said.contains("From the fork."), "{said}");
    assert_eq!(mock.failures(), Vec::<String>::new());

    let requests = mock.requests();
    let carried: Vec<_> = requests
        .iter()
        .map(|request| each(request, "encrypted_content"))
        .collect();
    let kept = |thoughts: &[&str]| -> Vec<String> {
        thoughts.iter().map(|thought| encrypted(thought)).collect()
    };
    assert_eq!(
        carried,
        [
            kept(&[]),
            kept(&["look first"]),
            kept(&["look first", "now answer"]),
            kept(&[]),
            kept(&["start over"]),
            kept(&["start over", "carry on"]),
        ]
    );
    let second = &requests[1];
    let kinds: Vec<_> = second["input"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["type"].as_str().expect("a type"))
        .collect();
    assert_eq!(
        kinds,
        [
            "message",
            "message",
            "reasoning",
            "message",
            "function_call",
            "function_call_output"
        ],
        "{second}"
    );
    let output = &second["input"][5]["output"];
    assert!(
        output.to_string().contains("from-the-shell"),
        "the command ran: {output}"
    );
    assert_eq!(second["input"][2]["summary"][0]["text"], "look first");
    assert_eq!(each(second, "phase"), ["commentary"]);
    assert_eq!(second["store"], false);
    for request in &requests {
        assert_eq!(request["prompt_cache_key"], id(&session), "a fork's too");
    }
    assert!(
        mock.titles()
            .iter()
            .all(|title| title.get("prompt_cache_key").is_none())
    );

    let recorded = events(&session);
    let of = |kind: &str| {
        recorded
            .iter()
            .filter(|event| event["type"] == kind)
            .count()
    };
    assert_eq!((of("model.request"), of("thinking.dropped")), (5, 1));
    for session in sessions(home.path()) {
        for event in events(&session)
            .iter()
            .filter(|event| event["type"] == "model.request")
        {
            let seq = event["seq"].to_string();
            let report = succeeds(
                home.path(),
                &["session", "inspect", "request", id(&session), &seq],
            );
            assert!(
                report.contains("the replayed bytes match the record"),
                "{report}"
            );
        }
    }
}

#[test]
fn a_whole_reply_works_too() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![thinks("brief", "Hello.")]);
    configure(home.path(), &mock, &json!({}));
    let said = succeeds(home.path(), &["run", "--no-stream", "hi"]);
    assert!(said.contains("Hello."), "{said}");
    assert_eq!(mock.requests()[0]["stream"], false);
}

#[test]
fn what_would_store_the_conversation_is_refused_before_anything_is_sent() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    for (provider, says) in [
        (json!({"extra_body": {"store": true}}), "store"),
        (json!({"caching": {"mode": "markers"}}), "caching.mode"),
        (json!({"caching": {"ttl": "1h"}}), "caching.ttl"),
    ] {
        configure(home.path(), &mock, &provider);
        let output = servo(home.path(), &["run", "hi"]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{stderr}");
        assert!(stderr.contains(says), "{says}: {stderr}");
    }
    assert_eq!(mock.received(), 0);
}
