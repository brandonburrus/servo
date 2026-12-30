//! A new session is titled by the summarizer from its first message.
//!
//! The title request is a second request to the model endpoint, made beside the
//! turn, so what is proved here is process behavior: that it is made, when it is
//! not, and that it lands in the log and the listing without the turn waiting for
//! it. The mock answers it off the script, so a scenario's replies stay the turns'.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply};

/// How long a test waits for something a process does beside its turn.
const PATIENCE: Duration = Duration::from_secs(20);

/// A reply held back long enough for the title, which is answered at once, to
/// land before the process exits.
fn reply(text: &str) -> Reply {
    Reply {
        assert: Assert::default(),
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 600,
        ..Reply::default()
    }
}

fn run(cwd: &Path, mock: &Mock, args: &[&str]) -> std::process::Output {
    let output = harness::command(cwd, &mock.base_url())
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    output
}

fn only_session(cwd: &Path) -> PathBuf {
    let [session] = std::fs::read_dir(cwd.join(".servo/sessions"))
        .expect("the store")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.join("meta.json").is_file())
        .collect::<Vec<_>>()
        .try_into()
        .expect("one session");
    session
}

fn log(session: &Path) -> String {
    std::fs::read_to_string(session.join("events.jsonl")).expect("the log")
}

/// The summarizer is asked once, with the first message and no tools, and what
/// it says is the title in the log, in `meta.json` and in the listing.
#[test]
fn the_first_message_is_titled_beside_its_turn() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![reply("the answer")]).answering_titles("Parser rewrite");

    run(
        scratch.path(),
        &mock,
        &["run", "please rewrite the parser to be lazy"],
    );

    assert_eq!(
        mock.received(),
        1,
        "the turn is the only request on the script"
    );
    let titles = mock.titles();
    assert_eq!(titles.len(), 1, "one title request: {titles:?}");
    let body = titles[0].to_string();
    assert!(
        body.contains("please rewrite the parser to be lazy"),
        "{body}"
    );
    assert!(
        titles[0]
            .get("tools")
            .is_none_or(|tools| tools.as_array().is_some_and(Vec::is_empty)),
        "the summarizer is offered no tool: {body}"
    );

    let session = only_session(scratch.path());
    assert!(
        log(&session)
            .contains(r#""type":"session.renamed","title":"Parser rewrite","generated":true"#),
        "{}",
        log(&session)
    );
    let meta = std::fs::read_to_string(session.join("meta.json")).expect("the index");
    assert!(meta.contains(r#""title": "Parser rewrite""#), "{meta}");
    let listing = run(scratch.path(), &mock, &["session", "ls"]);
    let listing = String::from_utf8_lossy(&listing.stdout);
    assert!(listing.contains("Parser rewrite"), "{listing}");
    assert!(!listing.contains("please rewrite"), "{listing}");
}

/// A session that is resumed already has its title: its next message is a turn
/// and nothing else.
#[test]
fn a_resumed_session_is_not_titled_again() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![reply("one"), reply("two")]).answering_titles("First title");

    run(scratch.path(), &mock, &["run", "first question"]);
    run(scratch.path(), &mock, &["run", "-r", "second question"]);

    assert_eq!(mock.received(), 2);
    assert_eq!(mock.titles().len(), 1, "only the first message is titled");
}

/// `session.auto_title: false` is no title request at all, and the listing keeps
/// the first line of the first message.
#[test]
fn a_config_that_turns_titles_off_sends_no_request() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let config = scratch.path().join(".servo/config.json");
    std::fs::create_dir_all(config.parent().expect("a directory")).expect("the servo home");
    std::fs::write(&config, r#"{"session": {"auto_title": false}}"#).expect("the config");
    let mock = Mock::start(vec![reply("the answer")]).answering_titles("Never used");

    run(scratch.path(), &mock, &["run", "first question"]);

    assert!(mock.titles().is_empty(), "{:?}", mock.titles());
    let session = only_session(scratch.path());
    assert!(
        !log(&session).contains("session.renamed"),
        "{}",
        log(&session)
    );
    let listing = run(scratch.path(), &mock, &["session", "ls"]);
    assert!(String::from_utf8_lossy(&listing.stdout).contains("first question"));
}

/// `--name` is the title of a new session, for which no model is asked then, and the new
/// one of a session that is resumed.
#[test]
fn a_run_calls_its_session_what_it_is_told_to() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![reply("one"), reply("two")]).answering_titles("Never used");
    let listed = |mock: &Mock| {
        let listing = run(scratch.path(), mock, &["session", "ls"]);
        String::from_utf8_lossy(&listing.stdout).into_owned()
    };
    let long = format!("Update {}", "dependencies ".repeat(9));
    let first = ["run", "--name", &long, "first question"];
    run(scratch.path(), &mock, &first);
    let named = listed(&mock);
    assert!(named.contains("Update dependencies"), "{named}");
    assert!(!named.contains(long.trim_end()), "it is cut: {named}");

    let second = ["run", "-r", "--name", "Lockfiles", "second question"];
    run(scratch.path(), &mock, &second);
    let named = listed(&mock);
    assert!(named.contains("Lockfiles"), "{named}");
    assert!(!named.contains("Update dependencies"), "{named}");
    assert!(mock.titles().is_empty(), "{:?}", mock.titles());
}

/// An endpoint that cannot give a title is not a failed run: the turn is
/// answered, nothing is said about the title, and the first message is the title.
#[test]
fn a_summarizer_that_answers_with_nothing_leaves_the_first_message_as_the_title() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![reply("the answer")]);

    let output = run(scratch.path(), &mock, &["run", "first question"]);

    assert!(String::from_utf8_lossy(&output.stdout).contains("the answer"));
    // More than one tool installs an `agent`, and where one did, the run says that
    // servo's own command shadows it. Without a sandbox it says that too.
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr
            .lines()
            .all(|line| line.starts_with("servo: the agent command shadows ")
                || line.starts_with("warning: no sandbox: ")),
        "{output:?}"
    );
    let deadline = Instant::now() + PATIENCE;
    while mock.titles().is_empty() {
        assert!(Instant::now() < deadline, "the title was never asked for");
        std::thread::sleep(Duration::from_millis(25));
    }
    let session = only_session(scratch.path());
    assert!(
        !log(&session).contains("session.renamed"),
        "{}",
        log(&session)
    );
    let listing = run(scratch.path(), &mock, &["session", "ls"]);
    assert!(String::from_utf8_lossy(&listing.stdout).contains("first question"));
}

/// A title and a reply are a model's words. Nothing in them reorders the
/// terminal on any surface that prints them, and the log keeps what was said.
#[test]
fn bidi_controls_in_a_stored_session_reach_no_cli_surface() {
    const OVERRIDE: char = '\u{202e}';
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock =
        Mock::start(vec![reply("the \u{202e}answer")]).answering_titles("Parser \u{202e}pass");

    let printed = |args: &[&str]| {
        let output = run(scratch.path(), &mock, args);
        String::from_utf8(output.stdout).expect("stdout is text")
    };
    let streamed = printed(&["run", "--json", "please rewrite the parser"]);
    assert!(streamed.contains("session.renamed"), "{streamed}");
    assert!(!streamed.contains(OVERRIDE), "{streamed:?}");

    let session = only_session(scratch.path());
    let recorded = log(&session);
    assert!(recorded.contains(OVERRIDE), "the log keeps the record");
    let id = session.file_name().expect("an id").to_string_lossy();
    let seq = recorded
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("a record"))
        .find(|record| record["type"] == "model.response")
        .expect("a stored reply")["seq"]
        .to_string();

    for (args, shown) in [
        (&["session", "ls"][..], "Parser pass"),
        (&["session", "ls", "--json"], "Parser pass"),
        (
            &["session", "inspect", "response", &id, &seq],
            "the \\u{202e}answer",
        ),
        (
            &["session", "inspect", "response", &id, &seq, "--json"],
            "the \\u202eanswer",
        ),
    ] {
        let text = printed(args);
        assert!(text.contains(shown), "{args:?}: {text:?}");
        assert!(!text.contains(OVERRIDE), "{args:?}: {text:?}");
    }
}

/// The title's tokens are the session's, and its request is not: a run allowed one
/// request still answers.
#[test]
fn a_title_is_paid_for_and_takes_no_request_from_a_limit() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![reply("the answer")]).answering_titles("Parser rewrite");

    run(
        scratch.path(),
        &mock,
        &["run", "--max-requests", "1", "rewrite the parser"],
    );
    assert_eq!(mock.titles().len(), 1);

    let report = run(scratch.path(), &mock, &["usage", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&report.stdout).expect("a report");
    assert_eq!(report["total"]["requests"], 1, "{report}");
    assert_eq!(report["total"]["input_tokens"], 2, "{report}");
    assert_eq!(report["total"]["output_tokens"], 2, "{report}");
}
