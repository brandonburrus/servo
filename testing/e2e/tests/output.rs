//! Admin output over real pipes: a reader that goes away ends the output
//! quietly, while a genuine write failure is reported as an ordinary error.

#![cfg(unix)]

#[allow(unused_imports)]
mod common;

use std::io::{BufRead, BufReader};
use std::process::Stdio;

use common::harness;
use serde_json::{Map, Value};

/// Output larger than a pipe buffer, written to a reader that closes after one
/// line, exits successfully without a panic or a diagnostic.
#[test]
fn a_closed_pipe_ends_config_output_quietly() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    std::fs::create_dir_all(&home).expect("a home directory");
    let mut headers = Map::new();
    for index in 0..6_000 {
        headers.insert(
            format!("x-header-{index:04}"),
            Value::String(format!("value-{index:04}")),
        );
    }
    let config = serde_json::json!({ "providers": { "p": { "headers": headers } } });
    std::fs::write(
        home.join("config.json"),
        serde_json::to_vec(&config).expect("config json"),
    )
    .expect("a user config");

    let mut child = harness::command(&home, "http://127.0.0.1:9")
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["config", "list", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("servo starts");
    let stdout = child.stdout.take().expect("piped stdout");
    let mut reader = BufReader::new(stdout);
    let mut first = String::new();
    reader.read_line(&mut first).expect("the first row");
    let row: Value = serde_json::from_str(&first).expect("one JSON row");
    assert!(
        row["key"]
            .as_str()
            .is_some_and(|key| key.starts_with("providers.p.headers.")),
        "{first}"
    );
    drop(reader);

    let out = child.wait_with_output().expect("servo exits");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
