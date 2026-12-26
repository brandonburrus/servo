//! `servo provider test` through the real binary: the free list, the paid probe, and
//! what a later run does with what they found.

#![cfg(unix)]

use std::process::Output;

use serde_json::json;
use servo_agent_e2e::common::agents::{Workspace, says};
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn rejects(status: u16, message: &str) -> Reply {
    Reply {
        status: Some(status),
        error_body: Some(json!({"error": {"message": message}})),
        ..Reply::default()
    }
}

#[test]
fn a_test_asks_only_for_the_list_and_says_who_states_each_value() {
    let work = Workspace::new();
    work.configure(&json!({"providers": {"mock": {"models": {"scenario": {
        "context_window": 64_000,
        "capabilities": {"parts": ["text", "image"]},
    }, "retired": {}}}}}));
    let mock =
        Mock::start(vec![says("done")]).listing(json!([{"id": "scenario"}, {"id": "other"}]));

    let tested = work.succeeds(&mock, &["provider", "test", "mock"]);
    let said = stdout(&tested);
    assert!(said.contains("mock lists 2 models at http://"), "{said}");
    assert!(said.contains("64000 tokens, from your config"), "{said}");
    assert!(said.contains("not known, so any is sent"), "{said}");
    assert!(
        said.contains("text, image; no pdf or audio, from your config"),
        "{said}"
    );
    assert!(said.contains("mock/retired (not in the list)"), "{said}");
    assert_eq!(mock.received(), 0, "nothing the provider bills is sent");
    assert_eq!(mock.asked_for_models(), 1);

    work.succeeds(&mock, &["run", "hello"]);
    assert_eq!(mock.asked_for_models(), 1, "a run asks for no list");

    let mut agent = work.command(&mock);
    agent
        .env("SERVO_BASH", "1")
        .args(["provider", "test", "mock"]);
    let agent = agent.output().expect("servo runs");
    assert_eq!(agent.status.code(), Some(2), "{agent:?}");
    assert_eq!(mock.asked_for_models(), 1);

    let unknown = work.servo(&mock, &["provider", "test", "nowhere"]);
    assert_eq!(unknown.status.code(), Some(2), "{unknown:?}");
    assert!(stderr(&unknown).contains("mock"), "{unknown:?}");
}

#[test]
fn an_endpoint_without_a_list_is_not_a_failure() {
    let work = Workspace::new();
    let mock = Mock::start(Vec::new());
    let tested = work.succeeds(&mock, &["provider", "test", "mock"]);
    let said = stdout(&tested);
    assert!(said.contains("mock has no list of models"), "{said}");
}

#[test]
fn a_probe_says_what_it_will_send_and_a_later_run_refuses_what_was_rejected() {
    let work = Workspace::new();
    // Levels from the lowest to the highest, then a schema.
    let mock = Mock::start(vec![
        says("OK"),
        rejects(400, "reasoning_effort: minimal is not supported"),
        says("OK"),
        says("OK"),
        says("OK"),
        rejects(400, "try again"),
        rejects(400, "reasoning_effort: max is not supported"),
        says("OK"),
        says("answered"),
    ])
    .listing(json!([{"id": "scenario"}]));

    let probed = work.succeeds(&mock, &["provider", "test", "mock", "--probe"]);
    let said = stdout(&probed);
    assert!(
        said.contains("Sending up to 8 requests to mock/scenario, each for at most 16 tokens"),
        "{said}"
    );
    assert_eq!(mock.received(), 8);
    assert!(said.contains("rejected: "), "{said}");
    assert!(said.contains("does not name it"), "{said}");
    assert!(said.contains("may still be ignored"), "{said}");

    let refused = work.servo(&mock, &["run", "--effort", "max", "hello"]);
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(
        stderr(&refused).contains("rejected reasoning effort max when it was probed"),
        "{refused:?}"
    );
    assert_eq!(mock.received(), 8, "the refusal sent nothing");
    work.succeeds(&mock, &["run", "--effort", "xhigh", "hello"]);

    let again = stdout(&work.succeeds(&mock, &["provider", "test", "mock"]));
    assert!(
        again.contains("minimal, max rejected, from a probe of the provider"),
        "{again}"
    );
}
