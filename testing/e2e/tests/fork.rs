//! Forking a session while another process is running it.
//!
//! A fork reads its source without the source's lock and takes a lock of its
//! own, so neither process waits on the other. That is a property of two real
//! processes and an `flock`, so it lives here rather than beside the store's unit
//! tests that prove the same read in one process.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply};

/// How long the test gives the writer to reach the model before giving up.
const PATIENCE: Duration = Duration::from_secs(20);

fn reply(text: &str, delay_ms: u64, assert: Assert) -> Reply {
    Reply {
        assert,
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms,
        ..Reply::default()
    }
}

/// The session directories the store under `cwd` holds.
fn sessions(cwd: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(cwd.join(".servo/sessions"))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_running_session_is_forked_and_the_fork_runs_beside_it() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![
        reply("the first answer", 0, Assert::default()),
        // Held back so the second turn is still running while the fork is made
        // and used. The test kills the writer rather than waiting for it.
        reply("too late to matter", 20_000, Assert::default()),
        reply(
            "the fork's answer",
            0,
            Assert {
                body: Some("first question".to_owned()),
                body_not: Some("second question".to_owned()),
                ..Assert::default()
            },
        ),
    ]);

    let first = harness::command(scratch.path(), &mock.base_url())
        .args(["run", "first question"])
        .stdin(Stdio::null())
        .output()
        .expect("the first turn runs");
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let [source] = sessions(scratch.path()).try_into().expect("one session");
    let id = source
        .file_name()
        .expect("a directory has a name")
        .to_string_lossy()
        .into_owned();

    // The writer: a resume holding the session's lock for its whole turn.
    let mut writer = harness::command(scratch.path(), &mock.base_url())
        .args(["run", "-r", "second question"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the writer starts");
    let deadline = Instant::now() + PATIENCE;
    while mock.received() < 2 {
        assert!(
            Instant::now() < deadline,
            "the writer never reached the model: {:?}",
            writer.try_wait()
        );
        std::thread::sleep(Duration::from_millis(25));
    }

    // The fork is made from the finished turn while the writer is mid-turn, and
    // the source's log is the same bytes after it as before.
    let log = source.join("events.jsonl");
    let before = std::fs::read(&log).expect("the source log");
    let forked = harness::command(scratch.path(), &mock.base_url())
        .args(["session", "fork", &id])
        .output()
        .expect("the fork runs");
    let stdout = String::from_utf8_lossy(&forked.stdout);
    assert_eq!(forked.status.code(), Some(0), "{forked:?}");
    assert!(
        stdout.contains(&format!("Forked {id} at turn 1 into ")),
        "{stdout}"
    );
    assert_eq!(std::fs::read(&log).expect("the source log"), before);
    let fork = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Resume with: servo session resume "))
        .unwrap_or_else(|| panic!("the fork names how to resume it: {stdout}"))
        .to_owned();

    // The fork takes a lock of its own, so it runs while the source is held.
    let resumed = harness::command(scratch.path(), &mock.base_url())
        .args(["run", &format!("--resume={fork}"), "another way"])
        .stdin(Stdio::null())
        .output()
        .expect("the fork resumes");
    assert_eq!(resumed.status.code(), Some(0), "{resumed:?}");
    assert!(
        String::from_utf8_lossy(&resumed.stdout).contains("the fork's answer"),
        "{resumed:?}"
    );
    assert!(
        writer.try_wait().expect("the writer's status").is_none(),
        "the writer was still mid-turn the whole time"
    );
    writer.kill().expect("stop the writer");
    let _ = writer.wait();
    assert_eq!(mock.failures(), Vec::<String>::new());
}
