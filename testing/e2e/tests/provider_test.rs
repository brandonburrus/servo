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

#[test]
fn a_provider_is_added_listed_used_and_removed_from_a_script() {
    let work = Workspace::new();
    let mock = Mock::start(vec![says("answered")]).listing(json!([{"id": "scenario"}]));
    let url = mock.base_url();

    let add = |extra: &[&str]| {
        let mut words = vec![
            "provider",
            "add",
            url.as_str(),
            "--name",
            "work",
            "--api",
            "chat_completions",
        ];
        words.extend(extra);
        work.servo(&mock, &words)
    };
    let no_key = add(&[]);
    assert_eq!(no_key.status.code(), Some(2), "{no_key:?}");
    assert!(stderr(&no_key).contains("--key-env"), "{no_key:?}");
    let no_api = add(&["--api", "smoke_signals", "--key-env", "PATH"]);
    assert_eq!(no_api.status.code(), Some(2), "{no_api:?}");
    assert!(stderr(&no_api).contains("no enabled plugin"), "{no_api:?}");
    assert_eq!(mock.asked_for_models(), 0);

    let added = add(&["--key-env", "PATH", "--model", "scenario", "--default"]);
    assert!(added.status.success(), "{added:?}");
    let said = stdout(&added);
    assert!(
        said.contains("It lists 1 model and takes the key"),
        "{said}"
    );
    assert!(
        said.contains("New sessions start on work/scenario"),
        "{said}"
    );
    assert_eq!(mock.asked_for_models(), 1);
    assert_eq!(mock.received(), 0, "nothing the provider bills is sent");

    let again = add(&["--key-env", "PATH"]);
    assert_eq!(again.status.code(), Some(2), "{again:?}");
    assert!(stderr(&again).contains("already a provider"), "{again:?}");

    let path = std::env::var("PATH").expect("PATH is set");
    for words in [&["provider"][..], &["provider", "show", "work"][..]] {
        let mut agent = work.command(&mock);
        agent.env("SERVO_BASH", "1").args(words);
        let shown = agent.output().expect("servo runs");
        assert!(shown.status.success(), "{shown:?}");
        let said = stdout(&shown);
        assert!(said.contains("$PATH (set)"), "{said}");
        assert!(!said.contains(&path), "{said}");
    }
    let mut agent = work.command(&mock);
    agent
        .env("SERVO_BASH", "1")
        .args(["provider", "rm", "work"]);
    let refused = agent.output().expect("servo runs");
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");

    work.succeeds(&mock, &["run", "hello"]);
    assert_eq!(mock.received(), 1, "the added provider serves a run");

    let used = work.servo(&mock, &["provider", "rm", "work"]);
    assert_eq!(used.status.code(), Some(2), "{used:?}");
    assert!(stderr(&used).contains("model.default"), "{used:?}");
    work.succeeds(&mock, &["config", "set", "model.default", "mock/scenario"]);
    let removed = work.succeeds(&mock, &["provider", "rm", "work"]);
    assert!(stdout(&removed).contains("Removed work"), "{removed:?}");
    let left = stdout(&work.succeeds(&mock, &["provider", "ls"]));
    assert!(!left.contains("work"), "{left}");
}

#[test]
fn a_provider_that_refuses_the_key_is_not_added() {
    let work = Workspace::new();
    let mock = Mock::start(Vec::new());
    let config = || stdout(&work.succeeds(&mock, &["config", "ls"]));
    let before = config();
    let gone = work.servo(
        &mock,
        &[
            "provider",
            "add",
            "http://127.0.0.1:1/v1",
            "--name",
            "gone",
            "--api",
            "chat_completions",
            "--key-env",
            "PATH",
        ],
    );
    assert_eq!(gone.status.code(), Some(1), "{gone:?}");
    assert!(stderr(&gone).contains("nothing was written"), "{gone:?}");
    assert_eq!(config(), before);
}

#[test]
fn a_decision_model_is_added_but_never_starts_a_session() {
    let work = Workspace::new();
    let mock = Mock::start(Vec::new());
    let add = |extra: &[&str]| {
        let mut words = vec!["provider", "add", "typesafe", "--no-check"];
        words.extend(["--key-env", "PATH", "--model", "jev-1.16.0"]);
        words.extend(extra);
        work.servo(&mock, &words)
    };
    let refused = add(&["--default"]);
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(
        stderr(&refused).contains("cannot hold a conversation"),
        "{refused:?}"
    );
    let added = add(&[]);
    assert!(added.status.success(), "{added:?}");
    assert!(
        stdout(&added).contains("model.permissions to typesafe/jev-1.16.0"),
        "{added:?}"
    );
}

#[test]
fn a_provider_is_added_with_the_model_that_reviews() {
    let work = Workspace::new();
    let mock = Mock::start(Vec::new());
    let add = |words: &[&str]| {
        let mut all = vec!["provider", "add"];
        all.extend(words);
        all.extend(["--no-check", "--key-env", "PATH", "--reviewer"]);
        work.servo(&mock, &all)
    };
    let nameless = add(&["openrouter"]);
    assert_eq!(nameless.status.code(), Some(2), "{nameless:?}");
    assert!(stderr(&nameless).contains("--model"), "{nameless:?}");

    // Every model of TypeSafe is one for this, so the newest needs no name.
    let added = add(&["typesafe"]);
    assert!(added.status.success(), "{added:?}");
    let said = stdout(&added);
    assert!(
        said.contains("typesafe/jev-1.16.0 reviews your commands in auto mode"),
        "{said}"
    );
    assert!(said.contains("goes to TypeSafe, with"), "{said}");
    let named = work.succeeds(&mock, &["config", "get", "model.permissions"]);
    assert!(stdout(&named).contains("typesafe/jev-1.16.0"), "{named:?}");
}

#[test]
fn showing_a_provider_names_where_the_environment_sends_it() {
    let mock = Mock::start(Vec::new());
    let work = Workspace::new();
    work.configure(&serde_json::json!({
        "providers": {"mock": {"base_url": "https://configured.test/v1", "api_key_env": "OTHER_KEY"}},
    }));

    let shown = work.succeeds(&mock, &["provider", "show", "mock"]);

    let shown = String::from_utf8_lossy(&shown.stdout);
    assert!(shown.contains("from $SERVO_BASE_URL"), "{shown}");
    assert!(shown.contains("from $SERVO_API_KEY_ENV"), "{shown}");
    assert!(!shown.contains("configured.test"), "{shown}");
}
