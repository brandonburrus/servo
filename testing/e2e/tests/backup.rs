//! Backup models through the real binary: a second provider that carries on when the
//! first is down, in a run, in one that is resumed, and for an agent.

#![cfg(unix)]

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{Workspace, kinds, runs, says, stderr, to};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// A limit that outlasts every retry, so nothing here waits for one.
fn limited() -> Reply {
    Reply {
        status: Some(429),
        retry_after_s: Some(86_400),
        ..Reply::default()
    }
}

/// A project whose main model is on `mock`, with one on `spare` as its backup.
fn with_backup(spare: &Mock, switch: &str) -> Workspace {
    let work = Workspace::new();
    work.configure(&json!({
        "model": {"backup": ["spare/steady"], "backup_switch": switch},
        "sandbox": {"mode": "none"},
        "session": {"auto_title": false},
        "providers": {"spare": {
            "base_url": spare.base_url(),
            "api_key_env": harness::API_KEY,
        }},
    }));
    work
}

fn records<'a>(log: &'a [Value], kind: &str) -> Vec<&'a Value> {
    log.iter().filter(|event| event["type"] == kind).collect()
}

#[test]
fn a_run_goes_on_with_the_backup_and_a_resume_starts_on_the_main_model() {
    let main = Mock::start(vec![runs("echo from-main"), limited(), says("main again")]);
    let spare = Mock::start(vec![says("carried on")]);
    let work = with_backup(&spare, "auto");

    let ran = work.succeeds(&main, &["run", "do it"]);
    let told = format!("{}{}", String::from_utf8_lossy(&ran.stdout), stderr(&ran));
    assert!(told.contains("carried on"), "{told}");
    let line = "mock/scenario is not answering, using spare/steady as your backup for now";
    assert!(told.contains(line), "{told}");
    let asked = &spare.requests()[0];
    assert_eq!(asked["model"], "steady");
    assert!(asked.to_string().contains("from-main"), "{asked}");
    assert!(spare.failures().is_empty(), "{:?}", spare.failures());

    let log = work.logs().remove(0);
    let [switched] = records(&log, "model.changed")[..] else {
        panic!("one switch: {:?}", kinds(&log));
    };
    assert_eq!(switched["reason"], "backup");
    assert_eq!(switched["from"]["provider"], "mock");
    assert_eq!(switched["error_kind"], "rate_limit");
    assert!(records(&log, "model.error").is_empty());

    let resumed = work.succeeds(&main, &["run", "-r", "and now?"]);
    let told = String::from_utf8_lossy(&resumed.stdout).into_owned();
    assert!(told.contains("main again"), "{told}");
    assert_eq!(spare.received(), 1);
}

#[test]
fn a_run_that_should_ask_first_does_not_switch_and_says_why() {
    let main = Mock::start(vec![limited()]);
    let spare = Mock::start(Vec::new());
    let work = with_backup(&spare, "ask");

    let ran = work.servo(&main, &["run", "do it"]);

    assert!(!ran.status.success(), "{ran:?}");
    let told = stderr(&ran);
    assert!(told.contains("nobody was there to ask"), "{told}");
    assert_eq!(spare.received(), 0);
}

#[test]
fn an_agent_goes_on_with_a_backup_and_the_session_that_started_it_does_not() {
    let main = Mock::start(vec![
        to("start one", runs("agent run 'look around'")),
        to("look around", limited()),
        to("start one", says("all done")),
    ]);
    let spare = Mock::start(vec![says("looked around")]);
    let work = with_backup(&spare, "auto");

    let ran = work.succeeds(&main, &["run", "start one"]);

    let told = String::from_utf8_lossy(&ran.stdout).into_owned();
    assert!(told.contains("all done"), "{told}");
    assert_eq!(spare.received(), 1);
    let switches = |task| records(&work.log_of(task), "model.changed").len();
    assert_eq!((switches("look around"), switches("start one")), (1, 0));
}
