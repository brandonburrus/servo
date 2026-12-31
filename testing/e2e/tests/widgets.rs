//! Widgets through the real binary: a session that has nothing to do with them has no trace
//! of them.

#![cfg(unix)]

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{Workspace, runs, says, told};
use servo_agent_e2e::common::mock::Mock;

fn asked(widgets: &Value, prompt: &str) -> Vec<Value> {
    let work = Workspace::new();
    work.configure(&json!({
        "sandbox": {"mode": "none"},
        "session": {"auto_title": false},
        "widgets": widgets,
    }));
    let mock = Mock::start(vec![runs("widget guide"), says("no such thing")]);
    work.succeeds(&mock, &["run", prompt]);
    mock.requests()
}

/// `servo run` has no screen, so not even the word gets a session the command there.
#[test]
fn a_run_never_hears_of_widgets() {
    for widgets in [json!({}), json!({"disabled": true})] {
        let requests = asked(&widgets, "Rename the widget in src/a.rs");
        let first = requests[0].to_string();
        assert_eq!(first.matches("widget").count(), 1, "{first}");
        let ran = told(&requests[1], "tool").concat();
        assert!(ran.contains("not found"), "{ran}");
    }
}
