//! A session on Google's Generate Content API, from a config file to a stored
//! request: the shipped binary has to select the provider, keep each signature on
//! the part it came on across processes, and build the same bytes again from its
//! log.

#![cfg(unix)]

use std::path::Path;
use std::process::Output;

use serde_json::{Value, json};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::mock::generate_content::signature_of;
use servo_agent_e2e::common::scenario::{Reply, ToolCall};

fn configure(home: &Path, mock: &Mock, extra_body: &Value) {
    let config = json!({
        "model": {"default": "google/gemini-4-neon"},
        "providers": {"google": {
            "api": "generate_content",
            "base_url": mock.base_url(),
            "api_key_env": "MOCK_API_KEY",
            "extra_body": extra_body,
            "capabilities": {"reasoning": {"efforts": ["low", "high"]}},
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

fn fails(home: &Path, args: &[&str]) -> String {
    let output = servo(home, args);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(!output.status.success(), "servo {args:?}: {stderr}");
    stderr
}

/// The one stored session's name, and the `seq` of every request in its log.
fn stored_requests(home: &Path) -> (String, Vec<String>) {
    let mut sessions = std::fs::read_dir(home.join(".servo/sessions"))
        .expect("a session was stored")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir());
    let session = sessions.next().expect("a session was stored");
    assert!(sessions.next().is_none(), "every turn was one session");
    let log = std::fs::read_to_string(session.path().join("events.jsonl")).expect("its log");
    let requests = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("an event"))
        .filter(|event| event["type"] == "model.request")
        .map(|event| event["seq"].to_string())
        .collect();
    (session.file_name().to_string_lossy().into_owned(), requests)
}

/// Every signature in a request, in the order it carries them.
fn signatures(request: &Value) -> Vec<String> {
    request["contents"]
        .as_array()
        .expect("contents")
        .iter()
        .flat_map(|content| content["parts"].as_array().expect("parts"))
        .filter_map(|part| part["thoughtSignature"].as_str().map(str::to_owned))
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
fn a_session_keeps_its_signatures_through_a_tool_call_and_a_resume_and_can_be_inspected() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![
        Reply {
            reasoning: Some("look first".to_owned()),
            tool_calls: vec![ToolCall {
                name: "bash".to_owned(),
                arguments: json!({"command": "echo from-the-shell", "description": "Print a line"}),
            }],
            ..Reply::default()
        },
        thinks("now answer", "It said from-the-shell."),
        thinks("carry on", "Still here."),
    ]);
    configure(home.path(), &mock, &json!({}));

    let said = succeeds(
        home.path(),
        &["run", "--effort", "high", "what does it say?"],
    );
    assert!(said.contains("It said from-the-shell."), "{said}");
    // A new process, which knows the session only from its log.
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
        ]
    );
    let second = &requests[1];
    assert_eq!(second["model"], "gemini-4-neon");
    let call = second["contents"][1]["parts"]
        .as_array()
        .and_then(|parts| parts.last())
        .expect("the call");
    assert_eq!(
        call["thoughtSignature"],
        signature_of("look first").as_str()
    );
    assert_eq!(call["functionCall"]["name"], "bash");
    let result = &second["contents"][2]["parts"][0]["functionResponse"];
    assert_eq!(result["id"], call["functionCall"]["id"]);
    assert!(
        result["response"]["output"]
            .as_str()
            .is_some_and(|output| output.contains("from-the-shell")),
        "{result}"
    );
    assert_eq!(
        second["generationConfig"]["thinkingConfig"],
        json!({"includeThoughts": true, "thinkingLevel": "HIGH"})
    );

    let (session, stored) = stored_requests(home.path());
    assert_eq!(stored.len(), 3);
    for seq in stored {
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
fn a_whole_reply_comes_from_the_other_method() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![thinks("brief", "Hello.")]);
    configure(home.path(), &mock, &json!({}));
    let said = succeeds(home.path(), &["run", "--no-stream", "hi"]);
    assert!(said.contains("Hello."), "{said}");
    assert_eq!(mock.requests()[0]["stream"], false);
}

#[test]
fn a_blocked_answer_is_a_refusal_and_not_an_empty_reply() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![Reply {
        finish_reason: Some("PROHIBITED_CONTENT".to_owned()),
        ..Reply::default()
    }]);
    configure(home.path(), &mock, &json!({}));
    let output = servo(home.path(), &["run", "hi"]);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(said.contains("refus"), "{said}");
    assert_eq!(mock.received(), 1, "a refusal is not retried");
}

#[test]
fn a_key_google_does_not_know_is_reported_as_a_rejected_key() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![Reply {
        status: Some(400),
        error_body: Some(json!({"error": {
            "code": 400,
            "message": "API key not valid. Please pass a valid API key.",
            "status": "INVALID_ARGUMENT",
            "details": [{
                "@type": "type.googleapis.com/google.rpc.ErrorInfo",
                "reason": "API_KEY_INVALID",
                "domain": "googleapis.com",
            }],
        }})),
        ..Reply::default()
    }]);
    configure(home.path(), &mock, &json!({}));
    let stderr = fails(home.path(), &["run", "hi"]);
    assert!(stderr.contains("401"), "{stderr}");
    assert!(stderr.contains("API key not valid"), "{stderr}");
    assert_eq!(mock.received(), 1, "a rejected key is not retried");
}

#[test]
fn a_setting_that_needs_data_kept_at_google_is_refused_before_anything_is_sent() {
    let home = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    configure(
        home.path(),
        &mock,
        &json!({"cachedContent": "cachedContents/x"}),
    );
    let stderr = fails(home.path(), &["run", "hi"]);
    assert!(stderr.contains("cachedContent"), "{stderr}");
    assert_eq!(mock.received(), 0);
}
