//! Admin output over real pipes: a reader that goes away ends the output
//! quietly, while a genuine write failure is reported as an ordinary error.

#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::process::Stdio;

use serde_json::{Map, Value};
use servo_agent_e2e::common::agents::Terminal;
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply, ToolCall};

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

/// A `--json` stream starts on its schema header whether the run opens a new
/// session, resumes one, or resumes a fork.
#[test]
fn a_json_stream_starts_with_the_runs_schema_version_line() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let reply = |text: &str| Reply {
        assert: Assert::default(),
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        usage: None,
        ..Reply::default()
    };
    let mock = Mock::start(vec![reply("started"), reply("carried on"), reply("forked")]);

    let run = |args: &[&str]| {
        let out = harness::command(scratch.path(), &mock.base_url())
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("servo runs");
        assert_eq!(
            out.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let first: Value = serde_json::from_slice(
            out.stdout
                .split(|byte| *byte == b'\n')
                .next()
                .expect("one line"),
        )
        .expect("the first event is JSON");
        (first, out)
    };

    let (created, _) = run(&["run", "--json", "start"]);
    assert_eq!(created["type"], "session.created");
    assert_eq!(
        created["schema_version"],
        servo_agent_plugin_sdk::EVENT_SCHEMA_VERSION
    );

    let (resumed, _) = run(&["run", "--resume", "--json", "carry on"]);
    assert_eq!(resumed["type"], "session.resumed");
    assert_eq!(
        resumed["schema_version"],
        servo_agent_plugin_sdk::EVENT_SCHEMA_VERSION
    );

    let id = created["session_id"].as_str().expect("the session id");
    let forked = harness::command(scratch.path(), &mock.base_url())
        .args(["session", "fork", id])
        .stdin(Stdio::null())
        .output()
        .expect("session fork runs");
    assert_eq!(
        forked.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&forked.stderr)
    );
    let fork = String::from_utf8_lossy(&forked.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("Resume with: servo session resume "))
        .expect("the fork names how to resume it")
        .to_owned();
    let resume = format!("--resume={fork}");
    let (resumed_fork, _) = run(&["run", "--json", &resume, "forked"]);
    assert_eq!(resumed_fork["type"], "session.resumed");
    assert_eq!(
        resumed_fork["schema_version"],
        servo_agent_plugin_sdk::EVENT_SCHEMA_VERSION
    );
}

/// A person at a terminal sees a run as the terminal frontend shows its transcript, with
/// nothing left of what turned while it went on. A program that reads stdout gets the words of
/// the model alone.
#[test]
fn a_run_in_a_terminal_reads_as_the_transcript() {
    let call = |description: &str, command: &str| Reply {
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({ "description": description, "command": command }),
        }],
        ..Reply::default()
    };
    let replies = || {
        vec![
            call("Count to twelve", "seq 12; exit 3"),
            call("Greet", "echo hello"),
            Reply {
                text: Some("It is **done**.".to_owned()),
                ..Reply::default()
            },
        ]
    };
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(replies());
    let mut command = harness::command(scratch.path(), &mock.base_url());
    command.args(["run", "count and greet"]);
    let mut terminal = Terminal::start(&command);
    terminal.wait_for("Completed in");
    terminal.wait_to_end();
    let text = terminal.text();
    let rows: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|row| !row.is_empty())
        .collect();
    let count = rows
        .iter()
        .position(|row| row.starts_with("$  Count to twelve"));
    let count = count.unwrap_or_else(|| panic!("{text}"));
    assert!(rows[count].contains("✗ (exit 3)"), "{text}");
    assert_eq!(rows[count + 2], "… 2 more lines above", "{text}");
    assert_eq!(rows[count + 12], "12", "{text}");
    assert!(rows[count + 13].starts_with("$  Greet"), "{text}");
    assert_eq!(rows[count + 15], "●  It is done.", "{text}");
    assert!(rows[count + 16].starts_with("✓  Completed in"), "{text}");
    assert_eq!(rows.len(), count + 17, "{text}");

    let piped = harness::command(scratch.path(), &Mock::start(replies()).base_url())
        .args(["run", "count and greet"])
        .stdin(Stdio::null())
        .output();
    let piped = piped.expect("servo runs");
    assert_eq!(String::from_utf8_lossy(&piped.stdout), "It is **done**.\n");
}
