//! Reading a stored request while the process that owns the session is still
//! running it.
//!
//! The lock is what this is about: a session has one writer, and the value of
//! inspecting one is highest while that writer is mid-turn. That is a property of
//! two real processes and an `flock`, so it lives here rather than beside the
//! unit tests that prove the same read is lock-free in one process.
//!
//! The other shape a second process can see — a torn tail, a log a writer is
//! halfway through appending — is not scriptable through the mock model, and a
//! reader leaving it alone is a unit test on the store.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply};

/// How long the test gives the writer to reach the model before giving up.
const PATIENCE: Duration = Duration::from_secs(20);

/// A reply held back long enough that the writer is still mid-turn while the
/// inspection runs. The test kills the writer rather than waiting for it.
fn slow_reply() -> Reply {
    Reply {
        assert: Assert::default(),
        text: Some("too late to matter".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 20_000,
        ..Reply::default()
    }
}

/// The one session directory the store under `cwd` holds.
fn only_session(cwd: &Path) -> PathBuf {
    let root = cwd.join(".servo/sessions");
    let deadline = Instant::now() + PATIENCE;
    loop {
        let found: Vec<PathBuf> = std::fs::read_dir(&root)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|path| path.is_dir())
                    .collect()
            })
            .unwrap_or_default();
        if let [one] = found.as_slice() {
            return one.clone();
        }
        assert!(
            Instant::now() < deadline,
            "{} holds {} session directories, and the test needs exactly one",
            root.display(),
            found.len()
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// What the log recorded for the first `model.request`, once there is one: the
/// event's `seq` and the fingerprint the inspection has to reproduce.
struct Recorded {
    seq: u64,
    body_sha256: String,
    body_len: u64,
}

fn first_request(path: &Path) -> Recorded {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let log = std::fs::read_to_string(path).unwrap_or_default();
        if let Some(recorded) = log.lines().find_map(|line| {
            let event: serde_json::Value = serde_json::from_str(line).ok()?;
            if event["type"] != "model.request" {
                return None;
            }
            Some(Recorded {
                seq: event["seq"].as_u64()?,
                body_sha256: event["body_sha256"].as_str()?.to_owned(),
                body_len: event["body_len"].as_u64()?,
            })
        }) {
            return recorded;
        }
        assert!(
            Instant::now() < deadline,
            "{} never recorded a `model.request`; it holds {log:?}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn a_running_sessions_request_is_inspected_without_waiting_for_its_writer() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![slow_reply()]);

    // The writer: a real `servo run` holding the session's lock for the whole
    // turn, with the model's answer held back so the turn outlives the test's
    // inspection by a wide margin.
    let mut writer = harness::command(scratch.path(), &mock.base_url())
        .args(["run", "--json", "hold the turn open"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the writer starts");

    // The request has reached the model, which means it was committed and synced
    // to the log a moment earlier.
    let deadline = Instant::now() + PATIENCE;
    while mock.received() == 0 {
        assert!(
            Instant::now() < deadline,
            "the writer never reached the model: {:?}",
            writer.try_wait()
        );
        assert!(
            writer.try_wait().expect("the writer's status").is_none(),
            "the writer exited before its turn got anywhere"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    let session = only_session(scratch.path());
    let id = session
        .file_name()
        .expect("a directory has a name")
        .to_string_lossy()
        .into_owned();
    let recorded = first_request(&session.join("events.jsonl"));

    // A resume of the same session is refused: the writer really does hold the
    // lock, so the inspection below is not passing by accident.
    let refused = harness::command(scratch.path(), &mock.base_url())
        .args(["run", "-r", "--json", "carry on"])
        .stdin(Stdio::null())
        .output()
        .expect("the competing resume runs");
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        stderr.contains("is open in another servo process"),
        "a second writer is refused while the first holds the lock; stderr was {stderr:?}"
    );

    // The inspection: the committed request is read without the lock, and the
    // bytes it re-encodes are the bytes the writer has on the wire right now.
    let inspected = harness::command(scratch.path(), &mock.base_url())
        .args([
            "session",
            "inspect",
            "request",
            &id,
            &recorded.seq.to_string(),
        ])
        .output()
        .expect("the inspection runs");
    let stdout = String::from_utf8_lossy(&inspected.stdout);
    let stderr = String::from_utf8_lossy(&inspected.stderr);
    assert_eq!(inspected.status.code(), Some(0), "stderr was {stderr:?}");
    assert!(stderr.is_empty(), "{stderr:?}");
    assert!(
        stdout.contains("the replayed bytes match the record"),
        "{stdout}"
    );
    // Both fingerprints in the report are the one the log recorded, and the body
    // printed above them is exactly that many bytes: the bytes are the request.
    let fingerprint = format!("sha256:{}  {} B", recorded.body_sha256, recorded.body_len);
    let recorded_line = stdout
        .lines()
        .find(|line| line.starts_with("recorded:"))
        .unwrap_or_else(|| panic!("the report names the recorded fingerprint: {stdout}"));
    let replayed_line = stdout
        .lines()
        .find(|line| line.starts_with("replayed:"))
        .unwrap_or_else(|| panic!("the report names the replayed fingerprint: {stdout}"));
    assert!(recorded_line.contains(&fingerprint), "{recorded_line}");
    assert!(replayed_line.contains(&fingerprint), "{replayed_line}");
    let body = stdout
        .split_once("\n\nrequest:")
        .map(|(body, _)| body)
        .expect("the body comes before its accounting");
    assert_eq!(
        body.len() as u64,
        recorded.body_len,
        "the printed body is the recorded length"
    );

    // And the writer was still in flight the whole time: the inspection did not
    // wait for the turn to end, which is the property the scenario is for.
    assert!(
        writer.try_wait().expect("the writer's status").is_none(),
        "the writer finished before the inspection did, so nothing was proven about a live session"
    );
    let _ = writer.kill();
    let _ = writer.wait();
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// What the log recorded for the first `model.response`: its `seq` and hash.
#[derive(Debug)]
struct RecordedResponse {
    seq: u64,
    reply_sha256: String,
}

fn first_response(path: &Path) -> RecordedResponse {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let log = std::fs::read_to_string(path).unwrap_or_default();
        if let Some(recorded) = log.lines().find_map(|line| {
            let event: serde_json::Value = serde_json::from_str(line).ok()?;
            if event["type"] != "model.response" {
                return None;
            }
            Some(RecordedResponse {
                seq: event["seq"].as_u64()?,
                reply_sha256: event["reply_sha256"].as_str()?.to_owned(),
            })
        }) {
            return recorded;
        }
        assert!(
            Instant::now() < deadline,
            "{} never recorded a `model.response`; it holds {log:?}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// The fixture plugin reaches the prompt the model reads and the command index,
/// with its own block before the index line.
#[test]
fn the_fixture_plugin_reaches_the_prompt_and_the_index() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let output = harness::command_for("servo-fixture", scratch.path(), &mock.base_url())
        .args(["session", "inspect", "--system-prompt"])
        .output()
        .expect("the inspection runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr was {stderr:?}");
    assert!(stderr.is_empty(), "{stderr:?}");
    let rules = stdout
        .find(servo_agent_fixture_plugin::RULES)
        .unwrap_or_else(|| panic!("the plugin's prompt block is missing: {stdout}"));
    let hello = stdout
        .find(servo_agent_fixture_plugin::HELLO_SUMMARY)
        .unwrap_or_else(|| panic!("the hello index line is missing: {stdout}"));
    let delegate = stdout
        .find(servo_agent_fixture_plugin::DELEGATE_SUMMARY)
        .unwrap_or_else(|| panic!("the delegate index line is missing: {stdout}"));
    assert!(
        rules < hello && rules < delegate,
        "the plugin's prompt block must come before the command index: {stdout}"
    );
    // A pipe gets the report at 80 columns: the prompt between two lines, each
    // block named.
    assert!(stdout.starts_with(&"─".repeat(80)), "{stdout}");
    for name in [
        "[core.base]",
        "[hello.rules]",
        "[core.index]",
        "[core.environment]",
    ] {
        assert!(stdout.contains(name), "{name} is missing: {stdout}");
    }
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// The published binary, with every plugin it ships, keeps the base prompt inside its
/// budget, from a folder whose path is longer than the prompt has room for.
#[test]
fn the_shipped_base_prompt_fits_its_budget() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let folder = scratch.path().join("checkout-name/".repeat(18));
    std::fs::create_dir_all(&folder).expect("a folder with a long path");
    let mock = Mock::start(Vec::new());
    let output = harness::command(scratch.path(), &mock.base_url())
        .current_dir(&folder)
        .args(["session", "inspect", "--system-prompt", "--json"])
        .output()
        .expect("the inspection runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr was {stderr:?}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("a JSON report");
    let tokens = |name: &str| report[name].as_u64().expect("a number of tokens");
    let (base, budget) = (tokens("base_tokens"), tokens("base_budget_tokens"));
    assert!(base > 0 && base <= budget, "{base} of {budget}: {report}");
    assert!(
        report["prompt"].to_string().contains("- cwd: …"),
        "{report}"
    );
}

/// A prompt over `budgets.system_prompt_warn_limit` says so once: the report
/// carries the line, and a second copy on stderr shows up twice in a terminal.
#[test]
fn an_over_budget_prompt_warns_once_in_the_human_report() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let config = scratch.path().join(".servo");
    std::fs::create_dir_all(&config).expect("a servo home");
    std::fs::write(
        config.join("config.json"),
        r#"{"budgets": {"system_prompt_warn_limit": 1}}"#,
    )
    .expect("a config");
    let mock = Mock::start(Vec::new());
    let output = harness::command_for("servo-fixture", scratch.path(), &mock.base_url())
        .args(["session", "inspect", "--system-prompt"])
        .output()
        .expect("the inspection runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr was {stderr:?}");
    let said = format!("{stdout}{stderr}");
    assert_eq!(
        said.matches("over budgets.system_prompt_warn_limit of 1")
            .count(),
        1,
        "stdout was {stdout:?}, stderr was {stderr:?}"
    );
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

#[test]
fn a_stored_response_is_inspected_and_its_parsed_reply_verified() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("the stored answer".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
    }]);

    let run = harness::command(scratch.path(), &mock.base_url())
        .args(["run", "--json", "answer once"])
        .stdin(Stdio::null())
        .output()
        .expect("the turn runs");
    assert_eq!(
        run.status.code(),
        Some(0),
        "stderr was {:?}",
        String::from_utf8_lossy(&run.stderr)
    );

    let session = only_session(scratch.path());
    let id = session
        .file_name()
        .expect("a directory has a name")
        .to_string_lossy()
        .into_owned();
    let recorded = first_response(&session.join("events.jsonl"));
    let reply_ref = format!("sha256:{}", recorded.reply_sha256);
    assert_eq!(recorded.reply_sha256.len(), 64, "{recorded:?}");

    let inspected = harness::command(scratch.path(), &mock.base_url())
        .args([
            "session",
            "inspect",
            "response",
            &id,
            &recorded.seq.to_string(),
        ])
        .output()
        .expect("the inspection runs");
    let stdout = String::from_utf8_lossy(&inspected.stdout);
    let stderr = String::from_utf8_lossy(&inspected.stderr);
    assert_eq!(inspected.status.code(), Some(0), "stderr was {stderr:?}");
    assert!(stderr.is_empty(), "{stderr:?}");
    assert!(stdout.starts_with("the stored answer\n"), "{stdout}");
    assert!(
        stdout.contains("fidelity:  parsed reply (provider wire bytes are not stored)"),
        "{stdout}"
    );
    assert!(stdout.contains(&reply_ref), "{stdout}");
    assert!(stdout.contains("verified"), "{stdout}");
    assert!(
        stdout.contains("finish:    stop (not interrupted)"),
        "{stdout}"
    );

    let json = harness::command(scratch.path(), &mock.base_url())
        .args([
            "session",
            "inspect",
            "response",
            &id,
            &recorded.seq.to_string(),
            "--json",
        ])
        .output()
        .expect("the JSON inspection runs");
    assert_eq!(json.status.code(), Some(0), "{:?}", json.stderr);
    assert!(json.stderr.is_empty(), "{:?}", json.stderr);
    let report: serde_json::Value =
        serde_json::from_slice(&json.stdout).expect("the report is JSON");
    assert_eq!(report["session"], id);
    assert_eq!(report["seq"], recorded.seq);
    assert_eq!(report["fidelity"], "parsed_reply");
    assert_eq!(report["raw_wire_bytes"], false);
    assert_eq!(report["blob"]["ref"], reply_ref);
    assert_eq!(report["blob"]["verified"], true);
    assert_eq!(report["response"]["text"], "the stored answer");
    assert_eq!(report["response"]["reasoning"], serde_json::Value::Null);
    assert_eq!(report["response"]["tool_calls"], serde_json::json!([]));
    assert_eq!(report["response"]["finish_reason"], "stop");
    assert_eq!(report["response"]["interrupted"], false);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// Every file under `dir`, so a test can say what none of them may hold.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(files_under(&path));
        } else {
            files.push(path);
        }
    }
    files
}

/// Markers are an input to the bytes and never part of the transcript: the log
/// records only that they were asked for, and the replay builds them again.
#[test]
fn a_marked_request_replays_with_its_markers_and_the_log_never_stores_them() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    std::fs::create_dir_all(scratch.path().join(".servo")).expect("the servo home");
    std::fs::write(
        scratch.path().join(".servo/config.json"),
        r#"{ "providers": { "mock": { "models": { "scenario": { "caching": { "mode": "markers" } } } } } }"#,
    )
    .expect("the user config");
    let mock = Mock::start(vec![Reply {
        assert: Assert {
            body: Some(r#""cache_control":\{"type":"ephemeral"\}"#.to_owned()),
            ..Assert::default()
        },
        text: Some("marked answer".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
    }]);

    let run = harness::command(scratch.path(), &mock.base_url())
        .args(["run", "--json", "answer once"])
        .stdin(Stdio::null())
        .output()
        .expect("the turn runs");
    assert_eq!(
        run.status.code(),
        Some(0),
        "stderr was {:?}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    let session = only_session(scratch.path());
    let id = session
        .file_name()
        .expect("a directory has a name")
        .to_string_lossy()
        .into_owned();
    let log = std::fs::read_to_string(session.join("events.jsonl")).expect("the log");
    let request: serde_json::Value = log
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .find(|event: &serde_json::Value| event["type"] == "model.request")
        .expect("the log recorded the request");
    assert_eq!(request["cache_markers"], true, "{request}");
    assert!(request["shared_prompt"].is_u64(), "{request}");

    let inspected = harness::command(scratch.path(), &mock.base_url())
        .args([
            "session",
            "inspect",
            "request",
            &id,
            &request["seq"].as_u64().expect("a seq").to_string(),
        ])
        .output()
        .expect("the inspection runs");
    let stdout = String::from_utf8_lossy(&inspected.stdout);
    assert_eq!(inspected.status.code(), Some(0), "{stdout}");
    assert!(
        stdout.contains("the replayed bytes match the record"),
        "{stdout}"
    );
    assert!(
        stdout.contains(r#""cache_control":{"type":"ephemeral"}"#),
        "{stdout}"
    );

    for file in files_under(&session) {
        let bytes = std::fs::read(&file).expect("a session file");
        assert!(
            !bytes
                .windows(b"cache_control".len())
                .any(|window| window == b"cache_control"),
            "{} holds a marker, which belongs on the wire only",
            file.display()
        );
    }
}
