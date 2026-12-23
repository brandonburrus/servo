use super::*;
use crate::config::Resolved;
use crate::testing::capture::{self, Capture, Closed};
use crate::testing::{Fake, Step, entry};
use async_trait::async_trait;
use serde_json::{Value, json};
use servo_agent_sdk::{
    ChildSpec, CommandEffect, CommandIo, ConfigScope, ElicitationOutcome, ElicitationRequest,
    Error, EventStream, ModelInfo, SecretsHandle, SessionDriver, SessionId, SessionOps, SessionRef,
    SessionSnapshot, Spawned, TurnId, TurnOutcome,
};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

const CWD: &str = "/work";

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

fn connections(fake: &Arc<Fake>) -> Arc<Connections> {
    let fixture = entry(
        "fixture",
        ConfigScope::Project,
        "/project/.servo/config.json",
    );
    Arc::new(Connections::new(
        Resolved {
            servers: [("fixture".to_owned(), fixture)].into_iter().collect(),
            shadowed: Vec::new(),
            project_root: Some(PathBuf::from("/project")),
            lock_dir: None,
            pid_dir: None,
        },
        &SecretsHandle::new(),
        fake.clone(),
    ))
}

fn command_over(connections: &Arc<Connections>) -> McpCommand {
    let server = connections
        .get("fixture")
        .expect("the fixture server is configured");
    McpCommand::new(server, Arc::clone(connections))
}

fn command(fake: &Arc<Fake>) -> McpCommand {
    command_over(&connections(fake))
}

async fn run(command: &McpCommand, words: &[&str]) -> Outcome {
    command.run(&argv(words), None, Path::new(CWD)).await
}

fn invocation(words: &[&str]) -> Invocation {
    Invocation::new(argv(words), PathBuf::from(CWD))
}

/// A session handle that records the server's question and answers with one
/// fixed outcome, standing in for the live session's elicitation service.
struct Questioned {
    asked: Mutex<Vec<ElicitationRequest>>,
    outcome: ElicitationOutcome,
}

impl Questioned {
    fn new(outcome: ElicitationOutcome) -> Arc<Self> {
        Arc::new(Self {
            asked: Mutex::new(Vec::new()),
            outcome,
        })
    }

    fn asked(&self) -> Vec<ElicitationRequest> {
        self.asked.lock().expect("not poisoned").clone()
    }
}

#[async_trait]
impl SessionRef for Questioned {
    fn id(&self) -> SessionId {
        SessionId::new("questioned")
    }

    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Questioned {
    async fn spawn(&self, _: ChildSpec) -> servo_agent_sdk::Result<Spawned> {
        Err(Error::Other("this session starts no children".into()))
    }

    async fn elicit(&self, request: ElicitationRequest) -> ElicitationOutcome {
        self.asked.lock().expect("not poisoned").push(request);
        self.outcome.clone()
    }
}

#[async_trait]
impl SessionDriver for Questioned {
    async fn ask(&self, _: &str) -> servo_agent_sdk::Result<String> {
        Err(Error::Other("this session takes no tasks".into()))
    }

    async fn send(&self, _: servo_agent_sdk::Input) -> servo_agent_sdk::Result<TurnId> {
        Err(Error::Other("this session takes no input".into()))
    }

    async fn subscribe(&self, _: Option<u64>) -> servo_agent_sdk::Result<EventStream> {
        Err(Error::Other("this session streams nothing".into()))
    }

    async fn snapshot(&self) -> servo_agent_sdk::Result<SessionSnapshot> {
        Ok(SessionSnapshot::default())
    }

    async fn interrupt(&self) -> servo_agent_sdk::Result<()> {
        Ok(())
    }

    async fn wait_idle(&self) -> servo_agent_sdk::Result<TurnOutcome> {
        Err(Error::Other("this session runs no turns".into()))
    }

    async fn set_model(&self, _: &str) -> servo_agent_sdk::Result<ModelInfo> {
        Err(Error::Other("this session has one model".into()))
    }
}

#[tokio::test]
async fn a_bare_command_lists_the_tools_sorted_one_line_each() {
    let fake = Arc::new(Fake::serving());

    let outcome = run(&command(&fake), &[]).await;

    assert_eq!(outcome.exit_code, 0);
    assert_eq!(outcome.stderr, "");
    let lines: Vec<&str> = outcome.stdout.lines().collect();
    let count = lines.len() - 2;
    assert_eq!(lines[0], format!("fixture: stdio server, {count} tools"));
    assert_eq!(lines[1], "");
    let names: Vec<&str> = lines[2..]
        .iter()
        .map(|line| line.split_whitespace().next().expect("a name"))
        .collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "the tools are sorted by name");
    let echo = lines
        .iter()
        .find(|line| line.starts_with("echo"))
        .expect("echo is listed");
    assert!(echo.ends_with("  Return the text it is given."), "{echo}");
    assert!(
        !outcome.stdout.contains("A second line"),
        "only a description's first line is listed"
    );
    assert!(
        !outcome.stdout.contains("Usage:"),
        "a bare listing carries no usage block"
    );
}

#[tokio::test]
async fn grep_narrows_the_listing_and_a_missing_pattern_is_a_usage_error() {
    let fake = Arc::new(Fake::serving());
    let command = command(&fake);

    let grep = run(&command, &["--grep", "return"]).await;
    assert_eq!(grep.exit_code, 0, "{}", grep.stderr);
    assert!(grep.stdout.contains("echo"), "{}", grep.stdout);
    assert!(grep.stdout.contains("structured"), "{}", grep.stdout);
    assert!(!grep.stdout.contains("add "), "{}", grep.stdout);

    let missing = run(&command, &["--grep"]).await;
    assert_eq!(missing.exit_code, 2);
    assert!(missing.stderr.contains("--grep needs a pattern"));
    let extra = run(&command, &["--grep", "one", "two"]).await;
    assert_eq!(extra.exit_code, 2);
    assert!(extra.stderr.contains("takes one pattern"));
}

#[tokio::test]
async fn a_tools_help_gives_its_description_and_flags_without_a_schema_when_flags_cover_it() {
    let fake = Arc::new(Fake::serving());
    let command = command(&fake);

    for flag in ["--help", "-h"] {
        let outcome = run(&command, &["echo", flag]).await;

        assert_eq!(outcome.exit_code, 0, "{flag}");
        assert!(
            outcome.stdout.starts_with("mcp-fixture echo\n"),
            "{}",
            outcome.stdout
        );
        assert!(
            outcome
                .stdout
                .contains("A second line the listing does not show.")
        );
        assert!(
            outcome
                .stdout
                .contains("--text <string>  (required)  What to return.")
        );
        assert!(
            !outcome.stdout.contains("Input schema:"),
            "{}",
            outcome.stdout
        );
    }
}

#[tokio::test]
async fn a_tool_with_a_title_shows_it_in_its_help() {
    let fake = Arc::new(Fake::serving());

    let outcome = run(&command(&fake), &["add", "--help"]).await;

    assert!(
        outcome.stdout.contains("\nInteger addition\n"),
        "{}",
        outcome.stdout
    );
}

#[tokio::test]
async fn asking_for_help_does_not_call_the_tool() {
    let fake = Arc::new(Fake::serving());

    let outcome = run(&command(&fake), &["die", "--help"]).await;

    assert_eq!(outcome.exit_code, 0);
    assert_eq!(fake.dies(), 0);
}

#[tokio::test]
async fn a_property_flag_after_the_tool_sets_that_property() {
    let fake = Arc::new(Fake::serving());
    let command = command(&fake);

    let spaced = run(&command, &["echo", "--text", "hi there"]).await;
    let joined = run(&command, &["echo", "--text=hi again"]).await;

    assert_eq!(spaced, Outcome::ok("hi there\n".to_owned()));
    assert_eq!(joined, Outcome::ok("hi again\n".to_owned()));
}

#[tokio::test]
async fn integer_flags_are_converted_before_the_call() {
    let fake = Arc::new(Fake::serving());

    let outcome = run(&command(&fake), &["add", "--a", "2", "--b", "40"]).await;

    assert_eq!(outcome, Outcome::ok("42\n".to_owned()));
}

#[tokio::test]
async fn a_json_object_is_the_whole_argument_set() {
    let fake = Arc::new(Fake::serving());

    let outcome = run(
        &command(&fake),
        &["echo", "--json", r#"{"text":"from json"}"#],
    )
    .await;

    assert_eq!(outcome, Outcome::ok("from json\n".to_owned()));
}

#[tokio::test]
async fn json_dash_reads_the_object_from_stdin() {
    let fake = Arc::new(Fake::serving());

    let outcome = command(&fake)
        .run(
            &argv(&["echo", "--json", "-"]),
            Some(br#"{"text":"from stdin"}"#),
            Path::new(CWD),
        )
        .await;

    assert_eq!(outcome, Outcome::ok("from stdin\n".to_owned()));
}

#[tokio::test]
async fn json_dash_with_nothing_piped_is_a_usage_error() {
    let fake = Arc::new(Fake::serving());

    let outcome = run(&command(&fake), &["echo", "--json", "-"]).await;

    assert_eq!(outcome.exit_code, 2);
    assert!(
        outcome.stderr.contains("needs a JSON object on stdin"),
        "{}",
        outcome.stderr
    );
    assert_eq!(outcome.stdout, "");
}

#[tokio::test]
async fn bad_arguments_are_usage_errors_and_the_tool_is_not_called() {
    let fake = Arc::new(Fake::serving());
    let command = command(&fake);

    for (words, expected) in [
        (&["add", "--a", "two", "--b", "1"][..], "not two"),
        (
            &["echo", "--colour", "red"],
            "--colour is not a flag this tool takes",
        ),
        (
            &["echo", "--text", "a", "--text", "b"],
            "--text was given twice",
        ),
        (
            &["echo", "--json", "{}", "--text", "a"],
            "cannot be combined",
        ),
        (&["echo", "--json", "not json"], "is not valid JSON"),
        (&["echo", "--json", "[1]"], "must be a JSON object"),
        (&["echo", "--text"], "--text needs a value"),
        (&["echo", "stray"], "stray is not a flag"),
    ] {
        let outcome = run(&command, words).await;

        assert_eq!(outcome.exit_code, 2, "{words:?}");
        assert!(
            outcome.stderr.starts_with("error: "),
            "{words:?}: {}",
            outcome.stderr
        );
        assert!(
            outcome.stderr.contains(expected),
            "{words:?}: {}",
            outcome.stderr
        );
        assert!(
            outcome.stderr.contains("\nhint: "),
            "{words:?}: {}",
            outcome.stderr
        );
        assert_eq!(outcome.stdout, "");
    }
}

#[tokio::test]
async fn an_unknown_tool_exits_2_with_a_hint_to_list_the_tools() {
    let fake = Arc::new(Fake::serving());

    let outcome = run(&command(&fake), &["nope"]).await;

    assert_eq!(outcome.exit_code, 2);
    assert_eq!(
        outcome.stderr,
        "error: nope is not a tool of the fixture server\n\
             hint: run mcp-fixture to list its tools\n"
    );
    assert_eq!(outcome.stdout, "");
}

#[tokio::test]
async fn a_flag_where_the_tool_name_belongs_exits_2_without_connecting() {
    let fake = Arc::new(Fake::serving());

    let outcome = run(&command(&fake), &["--text", "hi"]).await;

    assert_eq!(outcome.exit_code, 2);
    assert!(
        outcome.stderr.contains("--text is not a tool name"),
        "{}",
        outcome.stderr
    );
    assert_eq!(fake.attempts(), 0, "a usage mistake needs no server");
}

#[tokio::test]
async fn a_json_rpc_error_from_the_server_exits_1_naming_the_server() {
    let fake = Arc::new(Fake::serving());

    let outcome = run(&command(&fake), &["echo"]).await;

    assert_eq!(outcome.exit_code, 1);
    assert!(
        outcome
            .stderr
            .starts_with("error: mcp server fixture: `text` is required"),
        "{}",
        outcome.stderr
    );
    assert!(outcome.stderr.contains("\nhint: "));
    assert_eq!(outcome.stdout, "");
}

#[tokio::test]
async fn a_tool_level_error_exits_1_with_its_content_on_stderr() {
    let fake = Arc::new(Fake::serving());

    let outcome = run(&command(&fake), &["fail"]).await;

    assert_eq!(
        outcome,
        Outcome {
            stdout: String::new(),
            stderr: "the fixture failed on purpose\n".to_owned(),
            exit_code: 1,
        }
    );
}

#[tokio::test]
async fn structured_content_alone_is_printed_as_pretty_json() {
    let fake = Arc::new(Fake::serving());

    let outcome = run(&command(&fake), &["structured"]).await;

    assert_eq!(outcome, Outcome::ok("{\n  \"answer\": 42\n}\n".to_owned()));
}

#[tokio::test]
async fn a_binary_block_is_printed_as_one_json_line_with_its_payload_elided() {
    let fake = Arc::new(Fake::serving());

    let outcome = run(&command(&fake), &["image"]).await;

    assert_eq!(outcome.exit_code, 0);
    let block: Value = serde_json::from_str(outcome.stdout.trim_end()).expect("one JSON line");
    assert_eq!(
        block,
        serde_json::json!({
            "type": "image",
            "mimeType": "image/png",
            "data": "<8 bytes elided>"
        })
    );
    assert_eq!(outcome.stdout.lines().count(), 1);
}

#[tokio::test]
async fn a_server_that_needs_a_login_exits_1_with_the_standard_message() {
    let fake = Arc::new(Fake::scripted([Step::NeedsLogin; 5]));

    let outcome = run(&command(&fake), &[]).await;

    assert_eq!(
        outcome,
        Outcome {
            stdout: String::new(),
            stderr: "error: mcp server fixture needs authorization\n\
                         hint: run servo mcp login fixture in a terminal, or /mcp login fixture\n"
                .to_owned(),
            exit_code: 1,
        }
    );
}

#[tokio::test]
async fn a_server_that_cannot_start_exits_1_whatever_was_asked() {
    let fake = Arc::new(Fake::serving().with_server("fixture", Step::Refuse { retry: false }));
    let command = command(&fake);

    for words in [
        &[][..],
        &["echo", "--text", "hi"],
        &["echo", "--help"],
        &["nope"],
    ] {
        let outcome = run(&command, words).await;

        assert_eq!(outcome.exit_code, 1, "{words:?}");
        assert!(
            outcome.stderr.contains("could not be reached"),
            "{words:?}: {}",
            outcome.stderr
        );
        assert_eq!(outcome.stdout, "");
    }
}

// The server drains the call it will never answer for two seconds before it hangs
// up, which a paused clock skips.
#[tokio::test(start_paused = true)]
async fn a_server_that_dies_mid_call_exits_1_and_the_next_run_reconnects() {
    let fake = Arc::new(Fake::serving());
    let command = command(&fake);

    let died = run(&command, &["die"]).await;
    let after = run(&command, &["echo", "--text", "back"]).await;

    assert_eq!(died.exit_code, 1);
    assert!(
        died.stderr.contains("run the command again to reconnect"),
        "{}",
        died.stderr
    );
    assert_eq!(after, Outcome::ok("back\n".to_owned()));
}

#[test]
fn the_spec_names_the_command_after_the_server_and_documents_its_forms() {
    let fake = Arc::new(Fake::serving());

    let spec = command(&fake).spec();

    assert_eq!(spec.name, "mcp-fixture");
    assert_eq!(
        spec.summary,
        "Call tools on the fixture MCP server; run mcp-fixture to list them."
    );
    for form in [
        "mcp-fixture                            list the server's tools",
        "mcp-fixture --grep <pattern>",
        "mcp-fixture <tool> --help",
        "mcp-fixture <tool> --json '<object>'",
        "mcp-fixture <tool> --json -",
        "mcp-fixture <tool> --<property> <value>",
    ] {
        assert!(
            spec.help.contains(form),
            "the help lacks `{form}`:\n{}",
            spec.help
        );
    }
}

#[tokio::test]
async fn invoking_writes_the_output_to_the_hosts_streams_and_returns_the_exit_code() {
    let fake = Arc::new(Fake::serving());
    let (io, stdout, stderr) = capture::io();

    let code = command(&fake)
        .invoke(invocation(&["add", "--a", "1", "--b", "2"]), io)
        .await
        .expect("runs");

    assert_eq!(code, 0);
    assert_eq!(stdout.text(), "3\n");
    assert_eq!(stderr.text(), "");
}

#[tokio::test]
async fn invoking_a_failing_call_returns_its_exit_code_rather_than_an_error() {
    let fake = Arc::new(Fake::serving());
    let (io, stdout, stderr) = capture::io();

    let code = command(&fake)
        .invoke(invocation(&["fail"]), io)
        .await
        .expect("runs");

    assert_eq!(code, 1);
    assert_eq!(stdout.text(), "");
    assert_eq!(stderr.text(), "the fixture failed on purpose\n");
}

#[tokio::test]
async fn invoking_passes_the_callers_stdin_to_json_dash() {
    let fake = Arc::new(Fake::serving());
    let (io, stdout, _) = capture::io();
    let invocation =
        invocation(&["echo", "--json", "-"]).with_stdin(br#"{"text":"piped"}"#.to_vec());

    let code = command(&fake).invoke(invocation, io).await.expect("runs");

    assert_eq!(code, 0);
    assert_eq!(stdout.text(), "piped\n");
}

#[tokio::test]
async fn the_server_starts_in_the_session_directory_not_the_callers() {
    let fake = Arc::new(Fake::serving());
    let connections = connections(&fake);
    connections.set_cwd(Path::new("/session"));
    let (io, _, _) = capture::io();
    let mut call = invocation(&["pid"]);
    call.cwd = PathBuf::from("/caller");

    command_over(&connections)
        .invoke(call, io)
        .await
        .expect("runs");

    assert_eq!(fake.cwds(), [PathBuf::from("/session")]);
}

#[tokio::test]
async fn with_no_session_the_server_starts_in_the_callers_directory() {
    let fake = Arc::new(Fake::serving());
    let (io, _, _) = capture::io();
    let mut call = invocation(&["pid"]);
    call.cwd = PathBuf::from("/caller");

    command(&fake).invoke(call, io).await.expect("runs");

    assert_eq!(fake.cwds(), [PathBuf::from("/caller")]);
}

#[tokio::test]
async fn a_session_supplies_the_answer_to_a_servers_form_question() {
    let fake = Arc::new(Fake::serving());
    let session = Questioned::new(ElicitationOutcome::accepted(
        "user",
        Some(json!({ "name": "Ada", "color": "red" })),
    ));
    let (io, stdout, stderr) = capture::io();
    let call = invocation(&["elicit", "--kind", "form"]).with_session(session.clone());

    let code = command(&fake).invoke(call, io).await.expect("runs");

    assert_eq!(code, 0, "{}", stderr.text());
    let answer: Value = serde_json::from_str(stdout.text().trim()).expect("JSON");
    assert_eq!(answer["action"], "accept");
    assert_eq!(answer["content"], json!({ "name": "Ada", "color": "red" }));
    let asked = session.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].server, "fixture");
    assert_eq!(asked[0].mode, "form");
    assert_eq!(asked[0].message, "Please answer");
    assert_eq!(asked[0].url, None);
    assert!(!asked[0].request_id.is_empty());
    let schema = asked[0].requested_schema.as_ref().expect("a schema");
    assert!(schema["properties"]["name"].is_object());
    assert_eq!(schema["required"], json!(["name"]));
}

#[tokio::test]
async fn a_server_question_with_no_session_is_declined() {
    let fake = Arc::new(Fake::serving());
    let (io, stdout, stderr) = capture::io();

    let code = command(&fake)
        .invoke(invocation(&["elicit", "--kind", "empty"]), io)
        .await
        .expect("runs");

    assert_eq!(code, 0, "{}", stderr.text());
    let answer: Value = serde_json::from_str(stdout.text().trim()).expect("JSON");
    assert_eq!(answer["action"], "decline");
    assert!(answer.get("content").is_none());
}

#[tokio::test]
async fn a_owners_decline_and_cancellation_reach_the_server_as_they_are() {
    for (outcome, expected) in [
        (ElicitationOutcome::declined("user", None), "decline"),
        (
            ElicitationOutcome::cancelled("cancel", Some("cancelled".into())),
            "cancel",
        ),
    ] {
        let fake = Arc::new(Fake::serving());
        let session = Questioned::new(outcome);
        let (io, stdout, _) = capture::io();
        let call = invocation(&["elicit", "--kind", "empty"]).with_session(session);

        let code = command(&fake).invoke(call, io).await.expect("runs");

        assert_eq!(code, 0);
        let answer: Value = serde_json::from_str(stdout.text().trim()).expect("JSON");
        assert_eq!(answer["action"], expected);
    }
}

#[tokio::test]
async fn a_url_question_reaches_the_session_with_its_url_and_no_schema() {
    let fake = Arc::new(Fake::serving());
    let session = Questioned::new(ElicitationOutcome::accepted("user", None));
    let (io, stdout, _) = capture::io();
    let call = invocation(&["elicit", "--kind", "url", "--message", "Sign in now"])
        .with_session(session.clone());

    let code = command(&fake).invoke(call, io).await.expect("runs");

    assert_eq!(code, 0);
    let answer: Value = serde_json::from_str(stdout.text().trim()).expect("JSON");
    assert_eq!(answer["action"], "accept");
    assert!(answer.get("content").is_none());
    let asked = session.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].mode, "url");
    assert_eq!(asked[0].message, "Sign in now");
    assert_eq!(asked[0].url.as_deref(), Some("https://example.com/login"));
    assert_eq!(asked[0].requested_schema, None);
}

#[tokio::test]
async fn help_writes_the_live_listing_with_usage_and_exits_0() {
    let fake = Arc::new(Fake::serving());
    let (io, stdout, stderr) = capture::io();

    let answer = command(&fake)
        .help(invocation(&["--help"]), io)
        .await
        .expect("answers");

    assert_eq!(answer, Some(0));
    assert!(
        stdout.text().starts_with("fixture: stdio server, "),
        "{}",
        stdout.text()
    );
    assert!(stdout.text().contains("\necho  "), "{}", stdout.text());
    assert!(stdout.text().contains("\nUsage:\n"), "{}", stdout.text());
    assert!(stdout.text().contains("mcp-fixture <tool> --json -"));
    assert_eq!(stderr.text(), "");
}

#[tokio::test]
async fn help_for_a_server_that_cannot_start_says_why_and_exits_1() {
    let fake = Arc::new(Fake::serving().with_server("fixture", Step::Refuse { retry: false }));
    let (io, stdout, stderr) = capture::io();

    let answer = command(&fake)
        .help(invocation(&["--help"]), io)
        .await
        .expect("answers");

    assert_eq!(answer, Some(1));
    assert_eq!(stdout.text(), "");
    assert!(
        stderr
            .text()
            .starts_with("error: mcp server fixture could not be reached")
    );
    assert!(stderr.text().contains("\nhint: "));
}

#[tokio::test]
async fn help_is_answered_from_the_session_directory_too() {
    let fake = Arc::new(Fake::serving());
    let connections = connections(&fake);
    connections.set_cwd(Path::new("/session"));
    let (io, _, _) = capture::io();

    command_over(&connections)
        .help(invocation(&["--help"]), io)
        .await
        .expect("answers");

    assert_eq!(fake.cwds(), [PathBuf::from("/session")]);
}

#[tokio::test]
async fn a_host_that_stopped_reading_stdout_is_a_harness_error() {
    let fake = Arc::new(Fake::serving());
    let io = CommandIo::new(Closed, Capture::default());

    let error = command(&fake)
        .invoke(invocation(&[]), io)
        .await
        .expect_err("the listing cannot be written");

    assert!(error.to_string().contains("write to the host"), "{error}");
}

#[tokio::test]
async fn a_host_that_stopped_reading_stderr_is_a_harness_error() {
    let fake = Arc::new(Fake::serving());
    let io = CommandIo::new(Capture::default(), Closed);

    let error = command(&fake)
        .invoke(invocation(&["fail"]), io)
        .await
        .expect_err("the failure cannot be written");

    assert!(error.to_string().contains("write to the host"), "{error}");
}

#[tokio::test]
async fn a_host_that_stopped_reading_stdout_also_fails_help() {
    let fake = Arc::new(Fake::serving());
    let io = CommandIo::new(Closed, Capture::default());

    let error = command(&fake)
        .help(invocation(&["--help"]), io)
        .await
        .expect_err("the listing cannot be written");

    assert!(error.to_string().contains("write to the host"), "{error}");
}

/// The fixture's command in a session that has started, so its directory is known.
fn command_in_session(fake: &Arc<Fake>) -> McpCommand {
    let connections = connections(fake);
    connections.set_cwd(Path::new("/session"));
    command_over(&connections)
}

#[tokio::test]
async fn asking_what_a_server_offers_only_touches_the_session() {
    let fake = Arc::new(Fake::serving());
    let command = command_in_session(&fake);

    for words in [
        vec![],
        vec!["--help"],
        vec!["-h"],
        vec!["--grep", "echo"],
        vec!["echo", "--help"],
        vec!["die", "-h"],
        vec!["nope", "--help"],
    ] {
        assert_eq!(
            command.effect(&argv(&words)).await,
            CommandEffect::Session,
            "{words:?}"
        );
    }
    assert_eq!(fake.attempts(), 0, "no tags are needed to know it");
}

#[tokio::test]
async fn a_tool_only_touches_the_session_when_its_tags_say_it_only_reads() {
    let fake = Arc::new(Fake::serving());
    let command = command_in_session(&fake);

    for (words, effect) in [
        (vec!["env", "--name", "HOME"], CommandEffect::Session),
        (vec!["cwd"], CommandEffect::Session),
        // Read-only, and tagged as not destructive as well.
        (vec!["pid"], CommandEffect::Session),
        // Tagged read-only and destructive at once.
        (vec!["fail"], CommandEffect::Acts),
        (vec!["die"], CommandEffect::Acts),
        (vec!["grow"], CommandEffect::Acts),
        // Says nothing.
        (vec!["echo", "--text", "hi"], CommandEffect::Acts),
        (vec!["nope"], CommandEffect::Acts),
        // `--help` with company is an argument of the call.
        (vec!["echo", "--help", "--text"], CommandEffect::Acts),
    ] {
        assert_eq!(command.effect(&argv(&words)).await, effect, "{words:?}");
        assert_eq!(command.starts(&argv(&words)), None, "{words:?}");
    }
    assert_eq!(fake.attempts(), 1, "one connection answers for every tool");
    assert_eq!(fake.dies(), 0, "judging a tool never calls it");
}

#[tokio::test]
async fn a_line_that_names_no_tool_is_not_vouched_for() {
    let fake = Arc::new(Fake::serving());
    let command = command_in_session(&fake);

    for words in [
        vec!["--grep"],
        vec!["--grep", "a", "b"],
        vec!["--text", "hi"],
        vec!["--help", "echo"],
        vec![""],
    ] {
        assert_eq!(
            command.effect(&argv(&words)).await,
            CommandEffect::Acts,
            "{words:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_server_that_cannot_be_reached_vouches_for_nothing() {
    for step in [
        Step::Refuse { retry: true },
        Step::Refuse { retry: false },
        Step::NeedsLogin,
    ] {
        let fake = Arc::new(Fake::serving().with_server("fixture", step));
        let command = command_in_session(&fake);

        assert_eq!(
            command.effect(&argv(&["pid"])).await,
            CommandEffect::Acts,
            "{step:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_failed_check_is_remembered_by_the_call_that_follows() {
    let fake = Arc::new(Fake::serving().with_server("fixture", Step::Refuse { retry: true }));
    let command = command_in_session(&fake);

    command.effect(&argv(&["pid"])).await;
    let tried = fake.attempts();
    let outcome = run(&command, &["pid"]).await;

    assert_eq!(outcome.exit_code, 1);
    assert_eq!(fake.attempts(), tried, "the retries are not paid for twice");
}

/// The check is not told where the call would run, and a project's server starts
/// there, so it must not start one in a directory it made up.
#[tokio::test]
async fn before_the_directory_is_known_no_server_is_started_to_read_tags() {
    let fake = Arc::new(Fake::serving());
    let command = command(&fake);

    assert_eq!(
        command.effect(&argv(&["pid"])).await,
        CommandEffect::Acts,
        "nothing vouched for it"
    );
    assert_eq!(fake.attempts(), 0);

    run(&command, &["pid"]).await;
    let (io, _, _) = capture::io();
    command
        .invoke(invocation(&["pid"]), io)
        .await
        .expect("runs");
    assert_eq!(fake.cwds(), [PathBuf::from(CWD)]);
    assert_eq!(
        command.effect(&argv(&["pid"])).await,
        CommandEffect::Session
    );
}

#[tokio::test(start_paused = true)]
async fn a_check_that_is_given_up_holds_nothing_back() {
    let fake = Arc::new(Fake::scripted([Step::Hang]));
    let command = command_in_session(&fake);

    let given_up =
        tokio::time::timeout(Duration::from_secs(1), command.effect(&argv(&["pid"]))).await;

    assert!(given_up.is_err(), "the server never came up");
    assert_eq!(
        run(&command, &["echo", "--text", "hi"]).await.stdout,
        "hi\n"
    );
}

#[tokio::test(start_paused = true)]
async fn a_check_does_not_wait_for_a_running_call() {
    let fake = Arc::new(Fake::serving());
    let command = command_in_session(&fake);
    run(&command, &[]).await;

    let call = run(&command, &["slow", "--ms", "60000"]);
    let started = tokio::time::Instant::now();
    let check = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let effect = command.effect(&argv(&["pid"])).await;
        (effect, started.elapsed())
    };
    let (outcome, (effect, took)) = tokio::join!(call, check);

    assert_eq!(outcome.stdout, "slept 60000ms\n");
    assert_eq!(effect, CommandEffect::Session);
    assert!(took < Duration::from_secs(60), "{took:?}");
}
