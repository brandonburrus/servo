//! Project trust across real processes: the headless refusal, the `servo trust`
//! command, and the trust file it writes.

#![cfg(unix)]

use std::process::Stdio;

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply};

fn project(scratch: &tempfile::TempDir) -> (std::path::PathBuf, std::path::PathBuf) {
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::create_dir_all(project.join(".git")).expect("a git directory");
    (home, project)
}

fn mode_620(path: &std::path::Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o777)
}

/// Without a trust grant the headless run refuses before any model call, names
/// the project and its gated keys, and never prompts.
#[test]
fn a_headless_run_refuses_an_untrusted_project_without_prompting() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let (home, project) = project(&scratch);
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#).expect("a project config");
    let mock = Mock::start(Vec::new());

    let out = harness::command(&project, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["run", "--json", "hi"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let root = project.canonicalize().expect("canonical project");
    assert!(
        stderr.contains(&format!("project {} is not trusted", root.display())),
        "{stderr}"
    );
    assert!(stderr.contains("secrets"), "{stderr}");
    assert!(stderr.contains("servo trust grant"), "{stderr}");
    assert!(!stdout.contains("Trust this project"), "{stdout}");
    assert!(
        !home.join("sessions").exists(),
        "a refused run must not create a session"
    );
    assert!(mock.requests().is_empty());
}

/// `servo trust` reports, grants, and revokes the canonical project root, and a
/// grant lets the next headless run proceed.
#[test]
fn trust_grant_lets_the_next_run_proceed_and_the_store_is_private() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let (home, project) = project(&scratch);
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#).expect("a project config");
    let root = project.canonicalize().expect("canonical project");
    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("trusted answer".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        usage: None,
    }]);

    let trust = |args: &[&str]| -> std::process::Output {
        harness::command(&project, &mock.base_url())
            .env("HOME", &home)
            .env("SERVO_HOME", &home)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("servo trust runs")
    };

    let status = trust(&["trust", "status", "--json"]);
    assert_eq!(status.status.code(), Some(0), "{status:?}");
    let value: serde_json::Value = serde_json::from_slice(&status.stdout).expect("status json");
    assert_eq!(value["root"], root.to_string_lossy().as_ref());
    assert_eq!(value["trusted"], false);

    let grant = trust(&["trust", "grant"]);
    assert_eq!(grant.status.code(), Some(0), "{grant:?}");
    assert!(
        String::from_utf8_lossy(&grant.stdout).contains(&format!("Trusted {}.", root.display())),
        "{grant:?}"
    );
    assert_eq!(
        mode_620(&home.join("trust.json")),
        Some(0o600),
        "the trust store is readable only by its owner"
    );

    let status = trust(&["trust", "status", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&status.stdout).expect("status json");
    assert_eq!(value["trusted"], true);

    let run = harness::command(&project, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["run", "--json", "hi"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    assert_eq!(mock.requests().len(), 1, "{:?}", mock.failures());

    let revoke = trust(&["trust", "revoke"]);
    assert_eq!(revoke.status.code(), Some(0), "{revoke:?}");
    let after = trust(&["trust", "status", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&after.stdout).expect("status json");
    assert_eq!(value["trusted"], false);
}

/// A corrupt store fails closed when trust is consulted, and is ignored when
/// the project config sets nothing gated.
#[test]
fn a_corrupt_trust_store_only_fails_when_a_project_config_is_gated() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let (home, project) = project(&scratch);
    std::fs::write(home.join("trust.json"), "{nope").expect("a corrupt store");
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#)
        .expect("a gated project config");
    let mock = Mock::start(Vec::new());

    let out = harness::command(&project, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["run", "--json", "hi"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("trust"), "{stderr}");
    assert!(stderr.contains("servo trust grant"), "{stderr}");

    std::fs::remove_file(project.join(".servo.json")).expect("remove config");
    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("ungated answer".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        usage: None,
    }]);
    let out = harness::command(&project, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["run", "--json", "hi"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(mock.requests().len(), 1);
}
