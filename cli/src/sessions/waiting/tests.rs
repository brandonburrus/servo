use std::io::Write as _;
use std::path::Path;

use servo_agent_plugin_sdk::{Input, SessionRef as _};
use tokio::task::spawn_blocking;

use super::*;
use crate::host::tests::{STORED, at_home, files, running};
use crate::tests::{ThrowawayHome, store_session};

fn waits(id: &SessionId, timeout: Option<Duration>) -> WaitArgs {
    WaitArgs {
        id: id.to_string(),
        timeout,
        progress: true,
        json: false,
    }
}

/// Add `record` to the log of the stored session.
fn write(root: &Path, record: &str) {
    let log = root.join(format!("home/.servo/sessions/{STORED}/events.jsonl"));
    let mut log = std::fs::File::options()
        .append(true)
        .open(log)
        .expect("a log");
    writeln!(log, "{record}").expect("written");
}

#[test]
fn a_session_without_a_process_is_judged_by_its_log() {
    let home = ThrowawayHome::new();
    let root = home.path("");
    store_session(&root, STORED, "/elsewhere");
    let whole = |ran: &crate::tests::Ran| -> serde_json::Value {
        serde_json::from_str(ran.stdout.trim()).expect("one object")
    };
    // The start of its ID is enough, and its folder need not be there.
    let short = STORED[..24].to_lowercase();
    let done = home.servo(&["session", "wait", &short, "--json"]).exits(0);
    assert_eq!(
        whole(&done),
        serde_json::json!({"session_id": STORED, "reason": "completed", "exit_code": 0,
            "answer": null})
    );
    assert_eq!(done.stderr, "");

    write(
        &root,
        r#"{"seq":5,"ts":"2026-12-25T10:00:00.000Z","type":"turn.started","turn_id":"turn_2"}"#,
    );
    let crashed = home.servo(&["session", "wait", STORED, "--timeout", "60"]);
    let crashed = crashed.exits(1);
    assert_eq!(crashed.stdout.trim(), "");
    let resume = format!("servo session resume {STORED}");
    for told in ["ended before it was finished", &resume] {
        assert!(crashed.stderr.contains(told), "{}", crashed.stderr);
    }

    let nobody = home.servo(&["session", "wait", "nobody"]).exits(2);
    assert!(nobody.stderr.contains("nobody"), "{}", nobody.stderr);
}

/// The model cannot be reached, so its turn goes on until somebody ends it.
#[test]
fn a_session_that_works_is_waited_for_until_it_ends_or_time_is_up() {
    at_home(
        "sessions::waiting::tests::a_session_that_works_is_waited_for_until_it_ends_or_time_is_up",
        |root| async move {
            let id = running(&root, root.join("project")).await;
            let hosts = host::for_script().expect("a home");
            let session = hosts.running(&id).await.expect("a look").expect("it runs");
            let wait = |timeout| {
                let args = waits(&id, timeout);
                spawn_blocking(move || run(&args, &[]))
            };
            let new = wait(None).await.expect("it ends");
            assert_eq!(new.expect("nothing is to be done"), 0);

            session.send(Input::new("go on")).await.expect("it is sent");
            let gave_up = wait(Some(Duration::from_millis(300))).await;
            assert_eq!(gave_up.expect("it ends").expect("it gives up"), 124);
            assert!(files(&root).find(&id).expect("a look").is_some());
            assert!(session.activity().busy, "it was left alone");

            let waited = wait(None);
            session.stop().await.expect("it ends");
            let waited = waited.await.expect("it ends").expect("it is over");
            assert_eq!(waited, 3);
        },
    );
}

#[test]
fn only_what_waits_for_the_owner_is_told_as_that() {
    let transient = |kind, line: &str| {
        Event::transient(TransientPayload::Attention {
            kind,
            line: line.to_owned(),
            work_ms: None,
            agents: None,
        })
    };
    for need in [
        OwnerNeed::Keychain,
        OwnerNeed::Permission,
        OwnerNeed::Question,
    ] {
        let asks = transient(AttentionKind::NeedsYou, need.line());
        assert_eq!(announced(&asks), Some(need));
        let done = transient(AttentionKind::Finished, need.line());
        assert_eq!(announced(&done), None);
    }
    let unknown = transient(AttentionKind::NeedsYou, "Needs you: coffee");
    assert_eq!(announced(&unknown), None);
}

#[test]
fn what_a_session_came_to_is_told_without_an_exit_code() {
    let came = |payload: &[&str], waited| {
        let line = |(seq, rest): (usize, &&str)| {
            let ts = "2026-12-25T10:00:00.000Z";
            let json = format!(r#"{{"seq":{},"ts":"{ts}",{rest}}}"#, seq + 1);
            serde_json::from_str(&json).expect("an event")
        };
        let log: Vec<Event> = payload.iter().enumerate().map(line).collect();
        came_to(&SessionId::new(STORED), &log, &waited)
    };
    let ended =
        |reason: &str| format!(r#""type":"run.ended","turn_id":"turn_1","reason":"{reason}""#);
    let starts = r#""type":"run.started","limits":{}"#;
    let done = came(&[starts, &ended("completed")], Waited::Finished(None));
    assert_eq!(done, Came::Completed(None));
    let stopped = came(&[starts, &ended("stopped")], Waited::Finished(None));
    assert_eq!(stopped, Came::Stopped);
    let failed = came(&[starts, &ended("error")], Waited::Finished(None));
    assert!(matches!(failed, Came::Failed(_)), "{failed:?}");
}
