//! `servo doctor`: the installed CLI's environment diagnostics as a real process.

#![cfg(unix)]

use std::path::Path;
use std::process::{Output, Stdio};

use serde_json::Value;
use tempfile::TempDir;

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;

const CHECK_IDS: [&str; 11] = [
    "install",
    "config",
    "plugins",
    "credentials",
    "trust",
    "permissions",
    "sandbox",
    "terminal",
    "git",
    "storage",
    "log",
];

/// So that a computer that cannot run the sandbox is clean too.
const NO_SANDBOX: &[&str] = &["-c", "sandbox.mode=none"];

const CLEAN_STATUSES: [&str; 11] = [
    "pass", "pass", "pass", "pass", "skip", "pass", "pass", "pass", "pass", "pass", "pass",
];

fn run(cwd: &Path, mock: &Mock, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = harness::command(cwd, &mock.base_url());
    command
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .output()
        .expect("running servo")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("utf-8 stdout")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("utf-8 stderr")
}

fn version_line(cwd: &Path, mock: &Mock) -> String {
    let output = run(cwd, mock, &["--version"], &[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    stdout(&output).trim().to_owned()
}

fn rows(human: &str) -> Vec<(String, String)> {
    human
        .lines()
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with(' ')
                && !line.starts_with("Servo doctor:")
                && !line.starts_with("version:")
        })
        .map(|line| {
            let mut fields = line.split_whitespace();
            (
                fields.next().expect("a check id").to_owned(),
                fields.next().expect("a check status").to_owned(),
            )
        })
        .collect()
}

#[test]
fn human_output_reports_checks_in_order_and_leaves_a_clean_environment_passing() {
    let scratch = TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let version = version_line(scratch.path(), &mock);

    let output = run(
        scratch.path(),
        &mock,
        &[NO_SANDBOX, &["doctor"]].concat(),
        &[],
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).is_empty());
    let human = stdout(&output);
    assert!(
        human.starts_with(&format!("Servo doctor: pass\nversion: {version}\n\n")),
        "{human}"
    );
    assert!(human.ends_with('\n'));
    assert!(
        !human.contains('\x1b'),
        "plain output carries no ANSI: {human}"
    );
    let expected_rows: Vec<(String, String)> = CHECK_IDS
        .iter()
        .zip(CLEAN_STATUSES)
        .map(|(id, status)| ((*id).to_owned(), status.to_ascii_uppercase()))
        .collect();
    assert_eq!(rows(&human), expected_rows, "{human}");
    assert!(human.contains("not inside a Git repository"), "{human}");
    assert_eq!(mock.received(), 0, "doctor makes no network request");
}

#[test]
fn json_output_has_the_versioned_fixed_schema() {
    let scratch = TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let version = version_line(scratch.path(), &mock);

    let output = run(
        scratch.path(),
        &mock,
        &[NO_SANDBOX, &["doctor", "--json"]].concat(),
        &[],
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).is_empty());
    let text = stdout(&output);
    assert!(text.ends_with('\n'));
    assert!(!text.contains('\x1b'));

    let report: Value = serde_json::from_str(&text).expect("json report");
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["version"], version.as_str());
    assert_eq!(report["status"], "pass");
    let checks = report["checks"].as_array().expect("checks array");
    let ids: Vec<&str> = checks
        .iter()
        .map(|check| check["id"].as_str().expect("check id"))
        .collect();
    assert_eq!(ids, CHECK_IDS);

    let schema = text.find("\"schema_version\"").expect("schema_version");
    let version_key = text.find("\"version\"").expect("version");
    let status = text.find("\"status\"").expect("status");
    let checks_key = text.find("\"checks\"").expect("checks");
    assert!(schema < version_key && version_key < status && status < checks_key);
    for (index, check) in checks.iter().enumerate() {
        assert_eq!(
            check.as_object().expect("a check object").len(),
            5,
            "{check}"
        );
        for key in ["id", "status", "summary", "hint", "data"] {
            assert!(check.get(key).is_some(), "missing {key}: {check}");
        }
        assert_eq!(check["id"], CHECK_IDS[index], "{check}");
        assert_eq!(check["status"], CLEAN_STATUSES[index], "{check}");
    }
    let git = checks
        .iter()
        .find(|check| check["id"] == "git")
        .expect("git check");
    assert_eq!(git["data"]["inside_repository"], false);
    assert_eq!(mock.received(), 0);
}

/// `bundle` without the free space on the disk, which other processes change between two
/// runs.
fn without_free_space(bundle: &str) -> String {
    let free = regex::Regex::new(r#""free_bytes":\d+|[\d.]+ [KMGT]?i?B free"#).expect("a pattern");
    assert_eq!(free.find_iter(bundle).count(), 2, "{bundle}");
    free.replace_all(bundle, "<free>").into_owned()
}

#[test]
fn diagnostic_bundle_is_ascii_bounded_and_identical_for_both_flags() {
    let scratch = TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let version = version_line(scratch.path(), &mock);

    let short = run(
        scratch.path(),
        &mock,
        &[NO_SANDBOX, &["doctor", "-d"]].concat(),
        &[],
    );
    let long = run(
        scratch.path(),
        &mock,
        &[NO_SANDBOX, &["doctor", "--diagnostic"]].concat(),
        &[],
    );
    for output in [&short, &long] {
        assert_eq!(output.status.code(), Some(0), "{}", stderr(output));
        assert!(stderr(output).is_empty());
    }
    let bundle = stdout(&short);
    assert_eq!(
        without_free_space(&bundle),
        without_free_space(&stdout(&long))
    );
    assert!(bundle.is_ascii());
    assert!(bundle.len() <= 32 * 1024);
    assert!(bundle.ends_with('\n'));
    assert!(bundle.starts_with(&format!(
        "servo doctor diagnostic bundle\nschema_version: 1\nversion: {version}\nstatus: pass\n"
    )));
    let mut position = 0;
    for (id, status) in CHECK_IDS.iter().zip(CLEAN_STATUSES) {
        let header = format!("\n[{id}] {status}\nsummary: ");
        let found = bundle[position..]
            .find(&header)
            .unwrap_or_else(|| panic!("missing section {header:?} in {bundle}"));
        position += found + header.len();
    }
    assert!(bundle[position..].contains("\ndata: {"), "{bundle}");
    let scratch_text = scratch.path().to_string_lossy();
    assert!(!bundle.contains(scratch_text.as_ref()), "{bundle}");
    assert_eq!(mock.received(), 0);
}

#[test]
fn failures_exit_one_and_still_write_every_format() {
    let scratch = TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let config_dir = scratch.path().join(".servo");
    std::fs::create_dir_all(&config_dir).expect("config directory");
    std::fs::write(config_dir.join("config.json"), "{").expect("malformed config");

    let human = run(scratch.path(), &mock, &["doctor"], &[]);
    assert_eq!(human.status.code(), Some(1), "{}", stderr(&human));
    assert!(stderr(&human).is_empty());
    let human_text = stdout(&human);
    assert!(human_text.starts_with("Servo doctor: fail\nversion: "));
    let human_rows = rows(&human_text);
    assert_eq!(human_rows.len(), CHECK_IDS.len());
    assert_eq!(human_rows[1], ("config".to_owned(), "FAIL".to_owned()));
    assert!(human_text.contains("hint:"), "{human_text}");
    assert!(!human_text.contains("scenario-key"), "{human_text}");

    let json = run(scratch.path(), &mock, &["doctor", "--json"], &[]);
    assert_eq!(json.status.code(), Some(1), "{}", stderr(&json));
    let json_text = stdout(&json);
    assert!(!json_text.contains("scenario-key"), "{json_text}");
    let report: Value = serde_json::from_str(&json_text).expect("json report");
    assert_eq!(report["status"], "fail");
    let checks = report["checks"].as_array().expect("checks array");
    assert_eq!(checks.len(), CHECK_IDS.len());
    assert_eq!(checks[1]["id"], "config");
    assert_eq!(checks[1]["status"], "fail");
    assert!(checks[1]["hint"].is_string(), "{}", checks[1]);

    let bundle = run(
        scratch.path(),
        &mock,
        &[NO_SANDBOX, &["doctor", "-d"]].concat(),
        &[],
    );
    assert_eq!(bundle.status.code(), Some(1), "{}", stderr(&bundle));
    let bundle_text = stdout(&bundle);
    assert!(bundle_text.starts_with("servo doctor diagnostic bundle\n"));
    assert!(bundle_text.contains("\n[config] fail\n"));
    assert!(bundle_text.contains("\nhint: "), "{bundle_text}");
    assert!(!bundle_text.contains("scenario-key"), "{bundle_text}");
    assert!(bundle_text.is_ascii());
    assert_eq!(mock.received(), 0);
}

#[test]
fn doctor_is_read_only_and_does_not_create_logs_or_sessions() {
    let scratch = TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());

    for args in [
        vec!["doctor"],
        vec!["doctor", "--json"],
        vec!["doctor", "-d"],
    ] {
        let output = run(scratch.path(), &mock, &args, &[]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}",
            stderr(&output)
        );
    }
    assert!(
        !scratch.path().join(".servo").exists(),
        "doctor creates no home state"
    );

    let logs = scratch.path().join(".servo").join("logs");
    std::fs::create_dir_all(&logs).expect("log directory");
    let sentinel = logs.join("servo.log");
    let sentinel_text = "existing log line\n";
    std::fs::write(&sentinel, sentinel_text).expect("existing log");

    let output = run(
        scratch.path(),
        &mock,
        &[NO_SANDBOX, &["doctor", "--json"]].concat(),
        &[],
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let report: Value = serde_json::from_str(&stdout(&output)).expect("json report");
    let log = report["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .find(|check| check["id"] == "log")
        .expect("log check");
    assert_eq!(log["data"]["size_bytes"], sentinel_text.len());
    assert_eq!(
        std::fs::read_to_string(&sentinel).expect("existing log"),
        sentinel_text
    );
    assert_eq!(mock.received(), 0);
}

#[test]
fn doctor_stays_available_to_agent_runs_and_in_agent_help() {
    let scratch = TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());

    let output = run(
        scratch.path(),
        &mock,
        &["doctor", "--json"],
        &[("SERVO_BASH", "1")],
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let report: Value = serde_json::from_str(&stdout(&output)).expect("json report");
    // An agent cannot set the mode for it.
    let status = if cfg!(target_os = "linux") && !harness::has_sandbox() {
        "warn"
    } else {
        "pass"
    };
    assert_eq!(report["status"], status);

    let help = run(scratch.path(), &mock, &["--help"], &[("SERVO_BASH", "1")]);
    assert_eq!(help.status.code(), Some(0), "{}", stderr(&help));
    let help_text = stdout(&help);
    assert!(help_text.contains("doctor [options]"), "{help_text}");
    assert!(
        help_text.contains("Diagnose the installation and environment"),
        "{help_text}"
    );

    let topic = run(
        scratch.path(),
        &mock,
        &["help", "doctor"],
        &[("SERVO_BASH", "1")],
    );
    assert_eq!(topic.status.code(), Some(0), "{}", stderr(&topic));
    let topic_text = stdout(&topic);
    assert!(topic_text.contains("servo doctor"), "{topic_text}");
    assert!(topic_text.contains("--diagnostic"), "{topic_text}");
    assert_eq!(mock.received(), 0);
}
