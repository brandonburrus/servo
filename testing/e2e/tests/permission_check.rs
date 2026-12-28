//! `servo permissions check` through the real binary: this folder's config, an
//! untrusted project's restrictions, and no session.

#![cfg(unix)]

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::Workspace;
use servo_agent_e2e::common::mock::Mock;

#[test]
fn a_check_answers_from_this_folders_rules_and_runs_nothing() {
    let work = Workspace::repo();
    work.configure(&json!({"permissions": {"mode": "all", "commands": {"cargo publish*": "ask"}}}));
    work.write(
        ".servo.json",
        r#"{"permissions":{"commands":{"git push*":"deny"}}}"#,
    );
    let mock = Mock::start(Vec::new());
    let check = |args: &[&str]| {
        let mut all = vec!["permissions", "check"];
        all.extend(args);
        work.servo(&mock, &all)
    };
    let said = |args: &[&str]| {
        let output = check(args);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };

    let ran = work.project.join("ran");
    let allowed = said(&[&format!("touch {}", ran.display())]);
    assert!(allowed.starts_with("allow\n"), "{allowed}");
    assert!(!ran.exists(), "nothing is run");

    let asked = said(&["cargo publish --dry-run"]);
    assert!(asked.starts_with("ask\n"), "{asked}");
    assert!(asked.contains("entry \"cargo publish*\""), "{asked}");
    assert!(asked.contains("config.json"), "{asked}");

    // The project is not trusted, and its restriction counts all the same.
    let denied: Value = serde_json::from_str(&said(&["git push origin", "--json"])).expect("json");
    assert_eq!(denied["verdict"], "deny");
    assert_eq!(denied["items"][0]["entry"], "git push*");
    let source = denied["items"][0]["source"].as_str().expect("a file");
    assert!(source.ends_with(".servo.json"), "{source}");

    let reviewed = said(&["cargo build", "--mode", "auto"]);
    assert!(reviewed.starts_with("review\n"), "{reviewed}");
    let manual = said(&["ls; cargo build", "--mode", "manual"]);
    assert!(manual.starts_with("ask\n"), "{manual}");
    assert!(manual.contains("only reads"), "{manual}");
    assert!(manual.contains("mode manual"), "{manual}");
    assert!(work.logs().is_empty(), "no session is stored");

    let two = check(&["git", "push"]);
    assert_eq!(two.status.code(), Some(2), "{two:?}");
    let mut agent = work.command(&mock);
    agent
        .env("SERVO_BASH", "1")
        .args(["permissions", "check", "ls"]);
    let agent = agent.output().expect("servo runs");
    assert_eq!(agent.status.code(), Some(2), "{agent:?}");
}
