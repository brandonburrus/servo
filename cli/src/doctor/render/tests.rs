use serde_json::json;

use super::*;
use crate::doctor::report::check;

fn sample_report() -> DoctorReport {
    let checks = vec![
        check(
            "install",
            Status::Pass,
            "servo `0.9.0` is readable at `~/.cargo/bin/servo`",
            None,
            json!({"version": "0.9.0", "executable": "~/.cargo/bin/servo"}),
        ),
        check(
            "config",
            Status::Fail,
            "configuration error: bad\x1b[31m & terrible\u{1b}[0m\nnext",
            Some("fix it by `servo config`"),
            json!({
                "errors": [{"problem": "bad\nnext", "hint": "fix it"}],
                "details": ["bad\nnext", "second `value`"],
            }),
        ),
        check("terminal", Status::Skip, "skipped", None, json!({})),
        check(
            "trust",
            Status::Warn,
            "untrusted",
            Some("run `servo trust grant`"),
            json!({}),
        ),
    ];
    DoctorReport::new("0.9.0 (aarch64-apple-darwin)".to_owned(), checks)
}

#[test]
fn human_report_aligns_rows_and_shows_details_and_hints() {
    let human = render_human(&sample_report());
    assert!(human.starts_with("Servo doctor: fail\nversion: 0.9.0 (aarch64-apple-darwin)\n\n"));
    assert!(human.contains("install   PASS  servo 0.9.0 is readable at ~/.cargo/bin/servo"));
    assert!(human.contains("config    FAIL  configuration error:"));
    assert!(human.contains("                - bad next"));
    assert!(human.contains("                - second value"));
    assert!(human.contains("                hint: fix it by servo config"));
    assert!(human.contains("terminal  SKIP  skipped"));
    assert!(human.contains("trust     WARN  untrusted"));
    assert!(!human.contains('\x1b'));
    assert!(human.ends_with('\n'));
}

#[test]
fn json_report_has_fixed_schema_and_order_without_ansi() {
    let report = sample_report();
    let json = render_json(&report).unwrap();
    assert!(json.ends_with('\n'));
    assert!(!json.contains('\x1b'));
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["version"], "0.9.0 (aarch64-apple-darwin)");
    assert_eq!(value["status"], "fail");
    let checks = value["checks"].as_array().unwrap();
    let ids: Vec<&str> = checks
        .iter()
        .map(|check| check["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["install", "config", "terminal", "trust"]);
    let first = &json[json.find("\"checks\": [").unwrap()..];
    let position = |needle: &str| first.find(needle).unwrap();
    assert!(position("\"id\": \"install\"") < position("\"status\": \"pass\""));
    assert!(position("\"status\": \"pass\"") < position("\"summary\":"));
    assert!(position("\"summary\":") < position("\"hint\":"));
    assert!(position("\"hint\":") < position("\"data\":"));
    assert_eq!(checks[0]["status"], "pass");
    assert_eq!(checks[1]["hint"], "fix it by `servo config`");
}

#[test]
fn home_normalization_uses_longest_prefix_and_path_boundaries() {
    let homes = HomeNormalization::new(
        Some(Path::new("/Users/alice")),
        Some(Path::new("/Users/alice/.servo")),
    );
    assert_eq!(
        homes.normalize("/Users/alice/.servo/logs/servo.log"),
        "~/logs/servo.log"
    );
    assert_eq!(homes.normalize("/Users/alice/project"), "~/project");
    assert_eq!(
        homes.normalize("/Users/alice2/project"),
        "/Users/alice2/project"
    );
    assert_eq!(
        homes.normalize("/mnt/Users/alice/project"),
        "/mnt/Users/alice/project"
    );
    assert_eq!(
        homes.normalize("see `/Users/alice/.servo` and `/Users/alice/p`"),
        "see `~` and `~/p`"
    );
    let root = HomeNormalization::new(Some(Path::new("/")), None);
    assert_eq!(root.normalize("/etc/hosts"), "/etc/hosts");
}

#[test]
fn bundle_is_ascii_safe_normalized_and_has_all_sections() {
    let homes = HomeNormalization::new(
        Some(Path::new("/Users/alice")),
        Some(Path::new("/Users/alice/.servo")),
    );
    let report = DoctorReport::new(
        "0.9.0 (aarch64-apple-darwin)".to_owned(),
        vec![check(
            "install",
            Status::Warn,
            "caf\u{e9} at /Users/alice/.servo/bin \x1b[31m\nline",
            Some("run `/Users/alice/.servo/bin`"),
            json!({"path": "/Users/alice/project", "nested": {"x": "caf\u{e9}"}}),
        )],
    );
    let bundle = render_bundle(&report, &homes);
    assert!(bundle.is_ascii(), "{bundle}");
    assert!(!bundle.contains('\x1b'));
    assert!(bundle.contains("schema_version: 1\n"));
    assert!(bundle.contains("version: 0.9.0 (aarch64-apple-darwin)\n"));
    assert!(bundle.contains("status: warn\n"));
    assert!(bundle.contains("[install] warn\n"));
    assert!(bundle.contains("summary: caf\\u{e9} at ~/bin"));
    assert!(bundle.contains("hint: run `~/bin`\n"));
    assert!(bundle.contains("\"path\":\"~/project\""));
    assert!(bundle.contains("\"x\":\"caf\\u{e9}\""));
    assert!(bundle.contains("data: "));
    assert!(bundle.len() <= BUNDLE_LIMIT_BYTES);
}

#[test]
fn bundle_caps_output_and_marks_truncation() {
    let report = DoctorReport::new(
        "0.9.0 (x86_64-unknown-linux-gnu)".to_owned(),
        vec![CheckResult {
            id: "huge".to_owned(),
            status: Status::Pass,
            summary: "summary ".repeat(5_000),
            hint: Some("hint ".repeat(5_000)),
            data: json!({"details": ["detail ".repeat(1_000)]}),
        }],
    );
    let bundle = render_bundle(&report, &HomeNormalization::default());
    assert_eq!(bundle.len(), BUNDLE_LIMIT_BYTES);
    assert!(bundle.ends_with(BUNDLE_TRUNCATION_MARKER));
    assert!(bundle.is_ascii());
}
