//! Owner questions across a real process: the headless solver is never offered
//! the `ask-user` command, so a model that tries it cannot reach an owner.

#![cfg(unix)]

use std::process::Stdio;

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply, ToolCall};

/// A headless run never advertises or hosts `ask-user`. A model call that tries it
/// fails as an unknown command, no question reaches a log, and the turn finishes.
#[test]
fn a_headless_run_does_not_offer_or_host_ask_user() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![
        Reply {
            assert: Assert::default(),
            text: None,
            tool_calls: vec![ToolCall {
                name: "bash".to_owned(),
                arguments: serde_json::json!({
                    "command": "ask-user \"Which color?\"",
                    "description": "Ask the owner",
                }),
            }],
            status: None,
            retry_after_s: None,
            delay_ms: 0,
            usage: None,
            ..Reply::default()
        },
        Reply {
            assert: Assert::default(),
            text: Some("the model saw the refusal".to_owned()),
            tool_calls: Vec::new(),
            status: None,
            retry_after_s: None,
            delay_ms: 0,
            usage: None,
            ..Reply::default()
        },
    ]);

    let output = harness::command(scratch.path(), &mock.base_url())
        .args(["run", "--no-stream", "start"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("the model saw the refusal"), "{stdout}");
    assert_eq!(mock.received(), 2, "the turn asked no owner");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    let first = mock.requests()[0].to_string();
    assert!(
        !first.contains("ask-user"),
        "the headless model is not offered ask-user: {first}"
    );

    let sessions = scratch.path().join(".servo/sessions");
    let session = std::fs::read_dir(&sessions)
        .expect("the session store")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.join("meta.json").is_file())
        .expect("one session");
    let log = std::fs::read_to_string(session.join("events.jsonl")).expect("the log");
    assert!(
        !log.contains("question.requested") && !log.contains("question.resolved"),
        "a headless run records no question: {log}"
    );
}
