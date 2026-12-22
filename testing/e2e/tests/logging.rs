//! The local diagnostic log as a real process writes it.

#![cfg(unix)]

use std::path::Path;
use std::process::Output;

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply};

fn reply(text: &str) -> Reply {
    Reply {
        assert: Assert::default(),
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
    }
}

fn run(cwd: &Path, mock: &Mock, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = harness::command(cwd, &mock.base_url());
    command
        .args(args)
        .envs(env.iter().copied())
        .stdin(std::process::Stdio::null())
        .output()
        .expect("running servo")
}

fn write_config(cwd: &Path, text: &str) {
    let path = cwd.join(".servo").join("config.json");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("config directory");
    std::fs::write(path, text).expect("config file");
}

#[test]
fn the_default_log_holds_structure_but_no_prompt_or_reply() {
    let scratch = tempfile::TempDir::new().expect("scratch");
    let mock = Mock::start(vec![reply("the private answer")]);
    let output = run(
        scratch.path(),
        &mock,
        &["run", "--no-stream", "the private prompt"],
        &[],
    );
    assert!(output.status.success(), "{output:?}");
    let path = scratch.path().join(".servo/logs/servo.log");
    let text = std::fs::read_to_string(&path).expect("the active log");
    assert!(text.contains("session.created"), "{text}");
    assert!(text.contains("turn.finished"), "{text}");
    assert!(!text.contains("the private prompt"), "{text}");
    assert!(!text.contains("the private answer"), "{text}");
    assert!(!text.contains("scenario-key"), "{text}");
}

#[test]
fn content_is_logged_only_when_the_user_config_enables_it() {
    let scratch = tempfile::TempDir::new().expect("scratch");
    write_config(
        scratch.path(),
        r#"{"logging": {"level": "info", "include_content": true}}"#,
    );
    let mock = Mock::start(vec![reply("the visible answer")]);
    let output = run(
        scratch.path(),
        &mock,
        &["run", "--no-stream", "the visible prompt"],
        &[],
    );
    assert!(output.status.success(), "{output:?}");
    let text = std::fs::read_to_string(scratch.path().join(".servo/logs/servo.log"))
        .expect("the active log");
    assert!(text.contains("content=\"the visible prompt\""), "{text}");
    assert!(text.contains("text=\"the visible answer\""), "{text}");
}

#[test]
fn an_off_level_creates_no_log() {
    let scratch = tempfile::TempDir::new().expect("scratch");
    let mock = Mock::start(vec![reply("the answer")]);
    let output = run(
        scratch.path(),
        &mock,
        &["run", "--no-stream", "say hello"],
        &[("SERVO_LOG_LEVEL", "off")],
    );
    assert!(output.status.success(), "{output:?}");
    assert!(!scratch.path().join(".servo/logs/servo.log").exists());
    assert!(!scratch.path().join(".servo/logs").exists());
}

#[test]
fn the_env_level_overrides_the_file_level() {
    let scratch = tempfile::TempDir::new().expect("scratch");
    write_config(scratch.path(), r#"{"logging": {"level": "error"}}"#);
    let mock = Mock::start(vec![reply("the answer")]);
    let output = run(
        scratch.path(),
        &mock,
        &["run", "--no-stream", "say hello"],
        &[("SERVO_LOG_LEVEL", "info")],
    );
    assert!(output.status.success(), "{output:?}");
    let text = std::fs::read_to_string(scratch.path().join(".servo/logs/servo.log"))
        .expect("the active log");
    assert!(text.contains("INFO session.created"), "{text}");
}

#[test]
fn an_unwritable_log_path_warns_once_and_the_run_still_finishes() {
    let scratch = tempfile::TempDir::new().expect("scratch");
    let logs = scratch.path().join(".servo").join("logs");
    std::fs::create_dir_all(logs.parent().expect("parent")).expect("servo directory");
    std::fs::write(&logs, "not a directory").expect("blocker");
    let mock = Mock::start(vec![reply("the answer still arrives")]);
    let output = run(
        scratch.path(),
        &mock,
        &["run", "--no-stream", "say hello"],
        &[],
    );
    assert!(
        output.status.success(),
        "logging must not fail the run: {output:?}"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("the answer still arrives"), "{stdout}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let warning = "local log file could not be written; lines are lost until a retry succeeds";
    assert_eq!(stderr.matches(warning).count(), 1, "{stderr}");
}
