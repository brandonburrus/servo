use std::path::Path;

use serde_json::Value;
use servo_agent_core::Sources;

use super::*;

const CONFIG: &str = r#"{
  "model": {"default": "local/m"},
  "providers": {
    "local": {
      "base_url": "http://127.0.0.1:9",
      "api": "chat_completions",
      "api_key_env": "DOCTOR_TEST_KEY"
    }
  }
}"#;

/// A project, a home, and a user config holding `config`, all inside `dir`.
fn sources(dir: &Path, config: &str) -> Sources {
    let home = dir.join("home");
    let servo_home = home.join(".servo");
    let cwd = dir.join("work");
    std::fs::create_dir_all(&servo_home).expect("servo home");
    std::fs::create_dir_all(&cwd).expect("work dir");
    let user_config = servo_home.join("config.json");
    std::fs::write(&user_config, config).expect("config");
    Sources::new(cwd)
        .with_user_config(user_config)
        .with_env("HOME", home.to_str().expect("utf8"))
        .with_env("SERVO_HOME", servo_home.to_str().expect("utf8"))
        .with_env("DOCTOR_TEST_KEY", "planted-doctor-value")
}

fn check<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|check| check["id"] == id)
        .unwrap_or_else(|| panic!("no {id} check"))
}

#[test]
fn a_healthy_setup_reports_every_check_in_order_and_exits_zero() {
    let dir = tempfile::tempdir().expect("temp dir");

    let (output, exit_code) =
        report_on(DoctorArgs::Json, &sources(dir.path(), CONFIG)).expect("report");

    let report: Value = serde_json::from_str(&output).expect("json");
    let ids: Vec<&str> = report["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .filter_map(|check| check["id"].as_str())
        .collect();
    assert_eq!(
        ids,
        [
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
            "log"
        ]
    );
    assert_eq!(exit_code, 0, "{output}");
    assert_eq!(check(&report, "config")["status"], "pass");
    assert_eq!(check(&report, "credentials")["status"], "pass");
    assert_eq!(check(&report, "trust")["status"], "skip");
    assert!(!output.contains("planted-doctor-value"), "{output}");
}

#[test]
fn a_config_that_does_not_parse_fails_the_report_and_names_the_broken_layer() {
    let dir = tempfile::tempdir().expect("temp dir");

    let (output, exit_code) =
        report_on(DoctorArgs::Json, &sources(dir.path(), "{nope")).expect("report");

    let report: Value = serde_json::from_str(&output).expect("json");
    assert_eq!(exit_code, 1);
    assert_eq!(report["status"], "fail");
    assert_eq!(check(&report, "config")["status"], "fail");
    assert_eq!(
        check(&report, "config")["data"]["layers"][0]["state"],
        "invalid"
    );
}

#[test]
fn a_repository_is_named_by_the_trust_and_git_checks() {
    let dir = tempfile::tempdir().expect("temp dir");
    let sources = sources(dir.path(), CONFIG);
    let init = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&sources.cwd)
        .status()
        .expect("git runs");
    assert!(init.success());

    let (output, _) = report_on(DoctorArgs::Json, &sources).expect("report");

    let report: Value = serde_json::from_str(&output).expect("json");
    assert_eq!(check(&report, "trust")["status"], "warn");
    assert_eq!(check(&report, "git")["data"]["inside_repository"], true);
}

#[test]
fn the_diagnostic_bundle_never_names_the_home_directory() {
    let dir = tempfile::tempdir().expect("temp dir");
    let sources = sources(dir.path(), CONFIG);
    let home = sources.env["HOME"].clone();

    let (human, _) = report_on(DoctorArgs::Human, &sources).expect("human");
    let (bundle, _) = report_on(DoctorArgs::Diagnostic, &sources).expect("bundle");

    assert!(human.contains(&home), "{human}");
    assert!(!bundle.contains(&home), "{bundle}");
    assert!(!bundle.contains("planted-doctor-value"), "{bundle}");
}

#[test]
fn a_report_walks_each_checkout_once() {
    let checkouts = crate::checkouts::Checkouts::trusted();
    for (cwd, expected) in checkouts.each() {
        let sources = checkouts.sources(&cwd);
        let (walks, (output, _)) =
            checkouts.walks(|| report_on(DoctorArgs::Json, &sources).expect("report"));

        let report: Value = serde_json::from_str(&output).expect("json");
        assert_eq!(check(&report, "trust")["data"]["trusted"], true, "{output}");
        assert_eq!(walks, expected, "{}", cwd.display());
    }
}

/// The report says what a start would find, and a start takes a config that changed for one
/// nobody trusted.
#[test]
fn a_config_written_while_a_report_reads_is_not_trusted() {
    let checkouts = crate::checkouts::Checkouts::trusted();
    let sources = checkouts.sources(&checkouts.main());
    let writer = checkouts.plant_during_the_next_read();

    let (output, _) = report_on(DoctorArgs::Json, &sources).expect("report");
    writer.join().expect("the project changed");

    let report: Value = serde_json::from_str(&output).expect("json");
    assert_eq!(
        check(&report, "trust")["data"]["trusted"],
        false,
        "{output}"
    );
    assert_eq!(
        check(&report, "config")["data"]["layers"][1]["skipped_keys"],
        serde_json::json!(["mcp.servers"]),
        "{output}"
    );
}
