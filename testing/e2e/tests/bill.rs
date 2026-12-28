//! `servo usage` against what a provider would bill for the same requests: the
//! mock says what each used, and the report has to add up to it.

#![cfg(unix)]

use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{Workspace, wait_until};
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// Input at $10 and output at $50 per million tokens, on an API that says what the
/// input came to as soon as a reply starts.
fn workspace(mock: &Mock, auto_title: bool) -> Workspace {
    let workspace = Workspace::new();
    workspace.configure(&json!({
        "session": {"auto_title": auto_title},
        "model": {"default": "anthropic/claude-opus-5-6"},
        "providers": {"anthropic": {
            "api": "messages",
            "base_url": mock.base_url(),
            "api_key_env": "MOCK_API_KEY",
            "caching": {"ttl": "1h"},
            "models": {"claude-opus-5-6": {
                "pricing": {"input_per_mtok": 10, "output_per_mtok": 50}
            }}
        }},
    }));
    workspace
}

fn servo(workspace: &Workspace, mock: &Mock, args: &[&str]) -> Command {
    let mut command = workspace.command(mock);
    command
        .env_remove("SERVO_MODEL")
        .env_remove("SERVO_BASE_URL")
        .env_remove("SERVO_API_KEY_ENV")
        .args(args)
        .stdin(Stdio::null());
    command
}

fn runs(workspace: &Workspace, mock: &Mock, args: &[&str]) -> String {
    let output = servo(workspace, mock, args).output().expect("servo runs");
    assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn report(workspace: &Workspace, mock: &Mock) -> Value {
    serde_json::from_str(&runs(workspace, mock, &["usage", "--json"])).expect("a report")
}

fn cost(report: &Value) -> f64 {
    report["total"]["cost_usd"].as_f64().expect("a cost")
}

fn says(text: &str, usage: Value) -> Reply {
    Reply {
        text: Some(text.to_owned()),
        usage: Some(usage),
        ..Reply::default()
    }
}

/// A reply so slow that it is still coming when its reader goes.
fn slow(input: u64) -> Reply {
    Reply {
        piece_ms: 200,
        ..says(
            &"one word after another ".repeat(200),
            json!({"input_tokens": input, "output_tokens": 1}),
        )
    }
}

/// Start a run, and send it `signal` once its reply is coming.
fn cut_off(workspace: &Workspace, mock: &Mock, signal: &str) {
    let before = mock.received();
    let mut child = servo(workspace, mock, &["run", "-r", "go on"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("servo starts");
    wait_until("the request", || mock.received() > before);
    std::thread::sleep(Duration::from_secs(1));
    let sent = Command::new("kill")
        .args([signal, &child.id().to_string()])
        .status();
    assert!(sent.expect("kill runs").success());
    child.wait().expect("servo ends");
}

#[test]
fn the_report_adds_up_to_what_the_provider_bills() {
    let mock = Mock::start(vec![
        Reply {
            // Long enough for the title to arrive before the run ends.
            delay_ms: 600,
            ..says(
                "first",
                json!({"input_tokens": 1_000, "output_tokens": 100,
                       "cache_creation_input_tokens": 10_000}),
            )
        },
        slow(2_000),
        slow(3_000),
        says("last", json!({"input_tokens": 4_000, "output_tokens": 200})),
    ])
    .answering_titles("Billing");
    let workspace = workspace(&mock, true);

    runs(&workspace, &mock, &["run", "add it up"]);
    assert_eq!(mock.titles().len(), 1);
    let finished = report(&workspace, &mock);
    // The title is one token each way. An hour in the cache costs twice the input.
    let billed = (1_001.0 * 10.0 + 10_000.0 * 20.0 + 101.0 * 50.0) / 1e6;
    assert!((cost(&finished) - billed).abs() < 1e-9, "{finished}");
    assert_eq!(finished["total"]["requests"], 1, "{finished}");
    assert_eq!(finished["estimated_requests"], 0, "{finished}");

    cut_off(&workspace, &mock, "-INT");
    let interrupted = report(&workspace, &mock);
    let stated = 2_000.0 * 10.0 / 1e6;
    let added = cost(&interrupted) - cost(&finished);
    assert!(
        added > stated && added < stated * 1.5,
        "the input as the provider said it, and the words that came: {interrupted}"
    );
    assert_eq!(interrupted["estimated_requests"], 1, "{interrupted}");
    assert_eq!(interrupted["total"]["requests"], 2, "{interrupted}");

    // Nothing is left to write what this one used, so the next run does.
    cut_off(&workspace, &mock, "-KILL");
    runs(&workspace, &mock, &["run", "-r", "and the rest"]);
    let whole = report(&workspace, &mock);
    let last = (4_000.0 * 10.0 + 200.0 * 50.0) / 1e6;
    assert!(cost(&whole) - cost(&interrupted) > last, "{whole}");
    assert_eq!(whole["estimated_requests"], 2, "{whole}");
    assert_eq!(whole["total"]["requests"], 4, "{whole}");
    let shown = runs(&workspace, &mock, &["usage"]);
    assert!(
        shown.contains("2 requests were cut off. Their $"),
        "{shown}"
    );
}

/// A provider that refuses a request does no work for it.
#[test]
fn a_refused_try_costs_nothing() {
    let mock = Mock::start(vec![
        Reply {
            status: Some(429),
            ..Reply::default()
        },
        says("done", json!({"input_tokens": 10, "output_tokens": 10})),
    ]);
    let workspace = workspace(&mock, false);
    runs(&workspace, &mock, &["run", "try"]);
    let report = report(&workspace, &mock);
    assert_eq!(
        report["estimated_requests"], 0,
        "a 429 is not billed: {report}"
    );
    assert_eq!(report["total"]["input_tokens"], 10, "{report}");
}

/// The bill does not fall when a session goes.
#[test]
fn a_deleted_session_and_a_run_that_was_not_saved_stay_in_the_report() {
    let used = json!({"input_tokens": 1_000, "output_tokens": 100});
    let mock = Mock::start(vec![says("one", used.clone()), says("two", used)]);
    let workspace = workspace(&mock, false);
    runs(&workspace, &mock, &["run", "a secret plan"]);
    runs(&workspace, &mock, &["run", "--no-session", "a secret plan"]);
    let both = 2.0 * (1_000.0 * 10.0 + 100.0 * 50.0) / 1e6;
    let before = report(&workspace, &mock);
    assert!((cost(&before) - both).abs() < 1e-9, "{before}");
    assert_eq!(before["scope"]["sessions"], 1, "{before}");
    assert_eq!(before["scope"]["deleted_sessions"], 1, "{before}");

    let sessions = std::fs::read_dir(workspace.home.join("sessions")).expect("the store");
    let id = sessions.flatten().next().expect("a session").file_name();
    let id = id.to_string_lossy();
    let gone = runs(&workspace, &mock, &["session", "rm", "--yes", &id]);
    assert!(!gone.contains("could not"), "{gone}");
    let after = report(&workspace, &mock);
    assert_eq!(after["total"], before["total"], "{after}");
    assert_eq!(after["scope"]["deleted_sessions"], 2, "{after}");
    let kept = std::fs::read_to_string(workspace.home.join("usage/kept.jsonl")).expect("kept");
    assert!(!kept.contains("secret"), "{kept}");
}
