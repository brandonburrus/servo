//! Theme selection as a command line sees it: the config key, its validation,
//! and the environment layer.

#![cfg(unix)]

use std::path::Path;
use std::process::{Output, Stdio};

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;

fn servo(cwd: &Path, mock: &Mock, args: &[&str], env: &[(&str, &str)]) -> Output {
    harness::command(cwd, &mock.base_url())
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .output()
        .expect("servo runs")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn user_config(cwd: &Path) -> std::path::PathBuf {
    cwd.join(".servo/config.json")
}

/// A name that is not a theme is refused before anything is written, and the
/// refusal names the themes there are.
#[test]
fn an_unknown_theme_is_refused_and_the_config_is_not_written() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let output = servo(
        scratch.path(),
        &mock,
        &["config", "set", "theme", "solarized"],
        &[],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let said = text(&output.stderr);
    assert!(said.contains("solarized"), "{said}");
    assert!(said.contains("dark-high-contrast"), "{said}");
    assert!(
        !user_config(scratch.path()).exists(),
        "the refusal wrote a file"
    );
}

/// A built-in is written as a string, read back, and a written theme loads.
#[test]
fn a_built_in_theme_is_saved_and_read_back() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let set = servo(
        scratch.path(),
        &mock,
        &["config", "set", "theme", "ansi"],
        &[],
    );
    assert_eq!(set.status.code(), Some(0), "{set:?}");
    let get = servo(scratch.path(), &mock, &["config", "get", "theme"], &[]);
    assert_eq!(get.status.code(), Some(0), "{get:?}");
    assert!(text(&get.stdout).contains("ansi"), "{}", text(&get.stdout));
}

/// A project file cannot choose how a terminal looks.
#[test]
fn a_project_file_cannot_set_the_theme() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let project = scratch.path().join("project");
    std::fs::create_dir_all(project.join(".git")).expect("a repository root");
    std::fs::write(project.join(".servo.json"), r#"{"theme": "light"}"#).expect("a project config");
    let output = servo(&project, &mock, &["run", "hello"], &[]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let said = text(&output.stderr);
    assert!(said.contains("theme"), "{said}");
    assert!(said.contains("only user config may set"), "{said}");
}

/// The environment variable is the environment layer of the key: a name that is
/// not a theme is a configuration error, not something ignored.
#[test]
fn a_bad_theme_in_the_environment_is_a_configuration_error() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let output = servo(
        scratch.path(),
        &mock,
        &["run", "hello"],
        &[("SERVO_THEME", "solarized")],
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let said = text(&output.stderr);
    assert!(said.contains("SERVO_THEME"), "{said}");
    assert!(said.contains("solarized"), "{said}");
}

/// `light` is a theme like any other, so the old spelling keeps working, and an
/// empty value is no value at all.
#[test]
fn the_old_light_spelling_and_an_empty_value_both_still_run() {
    for value in ["light", ""] {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let mock = Mock::start(vec![servo_agent_e2e::common::scenario::Reply {
            assert: servo_agent_e2e::common::scenario::Assert::default(),
            text: Some("ok".to_owned()),
            tool_calls: Vec::new(),
            status: None,
            retry_after_s: None,
            delay_ms: 0,
            usage: None,
            ..servo_agent_e2e::common::scenario::Reply::default()
        }]);
        let output = servo(
            scratch.path(),
            &mock,
            &["run", "--no-stream", "hello"],
            &[("SERVO_THEME", value)],
        );
        assert_eq!(output.status.code(), Some(0), "{value:?}: {output:?}");
    }
}
