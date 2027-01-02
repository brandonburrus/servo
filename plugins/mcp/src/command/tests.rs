use std::path::Path;

use super::*;
use crate::config::Resolved;
use crate::testing::capture::{self, Capture, Closed};
use crate::testing::{Fake, Step, entry};
use async_trait::async_trait;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    ChildSpec, CommandEffect, CommandGlob, CommandIo, ConfigScope, ElicitationOutcome,
    ElicitationRequest, Error, EventStream, ModelInfo, SecretsHandle, SessionDriver, SessionId,
    SessionOps, SessionRef, SessionSnapshot, Spawned, TurnId, TurnOutcome,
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
            given: Default::default(),
            servers: [("fixture".to_owned(), fixture)].into_iter().collect(),
            shadowed: Vec::new(),
            left_out: Vec::new(),
            project_file: Default::default(),
            project_root: Some(PathBuf::from("/project")),
            lock_dir: None,
            pid_dir: None,
            cache_dir: None,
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
    command.run(&argv(words), None, None).await.printed(&[])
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
    async fn spawn(&self, _: ChildSpec) -> servo_agent_plugin_sdk::Result<Spawned> {
        Err(Error::Other("this session starts no children".into()))
    }

    async fn elicit(&self, request: ElicitationRequest) -> ElicitationOutcome {
        self.asked.lock().expect("not poisoned").push(request);
        self.outcome.clone()
    }
}

#[async_trait]
impl SessionDriver for Questioned {
    async fn ask(&self, _: &str) -> servo_agent_plugin_sdk::Result<String> {
        Err(Error::Other("this session takes no tasks".into()))
    }

    async fn send(
        &self,
        _: servo_agent_plugin_sdk::Input,
    ) -> servo_agent_plugin_sdk::Result<TurnId> {
        Err(Error::Other("this session takes no input".into()))
    }

    async fn subscribe(&self, _: Option<u64>) -> servo_agent_plugin_sdk::Result<EventStream> {
        Err(Error::Other("this session streams nothing".into()))
    }

    async fn snapshot(&self) -> servo_agent_plugin_sdk::Result<SessionSnapshot> {
        Ok(SessionSnapshot::default())
    }

    async fn interrupt(&self) -> servo_agent_plugin_sdk::Result<()> {
        Ok(())
    }

    async fn wait_idle(&self) -> servo_agent_plugin_sdk::Result<TurnOutcome> {
        Err(Error::Other("this session runs no turns".into()))
    }

    async fn set_model(&self, _: &str) -> servo_agent_plugin_sdk::Result<ModelInfo> {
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
    assert!(extra.stderr.contains("one --grep pattern"));
}

#[tokio::test]
async fn all_is_taken_alone_and_on_either_side_of_grep() {
    let fake = Arc::new(Fake::serving());
    let command = command(&fake);

    for line in [
        &["--all"][..],
        &["--all", "--grep", "return"],
        &["--grep", "return", "--all"],
    ] {
        let outcome = run(&command, line).await;
        assert_eq!(outcome.exit_code, 0, "{line:?}: {}", outcome.stderr);
        assert!(outcome.stdout.contains("echo"), "{line:?}");
    }
    let extra = run(&command, &["--all", "echo"]).await;
    assert_eq!(extra.exit_code, 2);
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
            None,
        )
        .await
        .printed(&[]);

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
            "data": "<67 bytes elided>"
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
        "mcp-fixture                              list the server's tools",
        "mcp-fixture --all",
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
        vec!["--all"],
        vec!["--all", "--grep", "echo"],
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
    fake.tag("env", Some(true), None);
    fake.tag("pid", Some(true), Some(false));
    fake.tag("fail", Some(true), Some(true));
    fake.tag("die", None, Some(true));
    fake.tag("grow", Some(false), None);
    let command = command_in_session(&fake);

    for (words, effect) in [
        (vec!["env", "--name", "HOME"], CommandEffect::Session),
        (vec!["pid"], CommandEffect::Session),
        (vec!["fail"], CommandEffect::Writes),
        (vec!["die"], CommandEffect::Writes),
        (vec!["grow"], CommandEffect::Writes),
        // Says nothing.
        (vec!["echo", "--text", "hi"], CommandEffect::Writes),
        (vec!["nope"], CommandEffect::Acts),
        // `--help` with company is an argument of the call.
        (vec!["echo", "--help", "--text"], CommandEffect::Writes),
    ] {
        assert_eq!(command.effect(&argv(&words)).await, effect, "{words:?}");
        assert_eq!(command.starts(&argv(&words)), None, "{words:?}");
    }
    assert_eq!(fake.attempts(), 1, "one connection answers for every tool");
    assert_eq!(fake.dies(), 0, "judging a tool never calls it");
}

/// The server announces nothing, so only asking it again finds the change.
#[tokio::test]
async fn a_tag_that_changes_decides_the_next_check() {
    let fake = Arc::new(Fake::serving());
    let command = command_in_session(&fake);

    for (destructive, effect) in [
        (Some(false), CommandEffect::Session),
        (Some(true), CommandEffect::Writes),
        (None, CommandEffect::Session),
    ] {
        fake.tag("pid", Some(true), destructive);
        assert_eq!(command.effect(&argv(&["pid"])).await, effect);
    }
}

#[tokio::test(start_paused = true)]
async fn a_tool_whose_tags_cannot_be_read_is_not_vouched_for() {
    let fake = Arc::new(Fake::serving());
    fake.tag("pid", Some(true), None);
    let command = command_in_session(&fake);
    assert_eq!(
        command.effect(&argv(&["pid"])).await,
        CommandEffect::Session
    );
    fake.stall_listing(true);

    assert_eq!(
        command.effect(&argv(&["pid"])).await,
        CommandEffect::Acts,
        "the tags it had before are not used"
    );
}

#[tokio::test]
async fn a_line_that_names_no_tool_is_not_vouched_for() {
    let fake = Arc::new(Fake::serving());
    let command = command_in_session(&fake);

    for words in [
        vec!["--grep"],
        vec!["--grep", "a", "b"],
        vec!["--all", "a"],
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
        fake.tag("pid", Some(true), None);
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
    fake.tag("pid", Some(true), None);
    let command = command(&fake);

    assert_eq!(
        command.effect(&argv(&["pid"])).await,
        CommandEffect::Acts,
        "nothing vouched for it"
    );
    assert_eq!(fake.attempts(), 0);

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
    fake.tag("pid", Some(true), None);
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

/// Run the command in a read-only session that vouches for nothing.
async fn run_read_only(command: &McpCommand, words: &[&str]) -> Outcome {
    let hold = Hold {
        command: "mcp-fixture".to_owned(),
        session: None,
    };
    command
        .run(&argv(words), None, Some(&hold))
        .await
        .printed(&[])
}

#[tokio::test]
async fn a_read_only_session_calls_a_tool_only_when_its_tags_say_it_changes_nothing() {
    let refused = |tag: &str| {
        format!(
            "error: echo is refused in this read-only session: it {tag}\n\
             hint: run mcp-fixture to see which tools can be called\n"
        )
    };
    let allow_it = "error: echo is refused in this read-only session: it has no readOnlyHint tag, \
                    so it may change things\n\
                    hint: the user can allow it with \"mcp-fixture echo\": \"allow\" in \
                    permissions.commands\n";
    let destructive = || Some(refused("is tagged destructiveHint: true"));
    let writes = || Some(refused("is tagged readOnlyHint: false"));
    let untagged = || Some(allow_it.to_owned());
    for (read_only, destroys, refusal) in [
        (Some(true), None, None),
        (Some(true), Some(false), None),
        (Some(true), Some(true), destructive()),
        (Some(false), None, writes()),
        (Some(false), Some(false), writes()),
        (Some(false), Some(true), destructive()),
        (None, Some(true), destructive()),
        (None, Some(false), untagged()),
        (None, None, untagged()),
    ] {
        let fake = Arc::new(Fake::serving());
        fake.tag("echo", read_only, destroys);

        let outcome = run_read_only(&command(&fake), &["echo", "--text", "hi"]).await;

        let expected = match refusal {
            None => Outcome::ok("hi\n".to_owned()),
            Some(stderr) => Outcome {
                stdout: String::new(),
                stderr,
                exit_code: 2,
            },
        };
        assert_eq!(outcome, expected, "{read_only:?} {destroys:?}");
    }
}

#[tokio::test]
async fn a_tool_with_no_annotations_at_all_is_refused_in_a_read_only_session() {
    let fake = Arc::new(Fake::serving());

    let outcome = run_read_only(&command(&fake), &["echo", "--text", "hi"]).await;

    assert_eq!(outcome.exit_code, 2);
    assert!(
        outcome.stderr.contains("echo") && outcome.stderr.contains("has no readOnlyHint tag"),
        "{}",
        outcome.stderr
    );
}

/// `die` counts its calls, so this sees that the server was never asked, and the bad
/// flag that the tags are read before the arguments are.
#[tokio::test]
async fn a_refused_tool_is_never_called() {
    let fake = Arc::new(Fake::serving());
    fake.tag("die", Some(false), None);
    let command = command(&fake);

    for words in [&["die"][..], &["die", "--nonsense", "1"]] {
        let outcome = run_read_only(&command, words).await;
        assert_eq!(outcome.exit_code, 2);
        assert!(
            outcome.stderr.contains("readOnlyHint: false"),
            "{}",
            outcome.stderr
        );
    }
    assert_eq!(fake.dies(), 0);
}

/// The server announces nothing, so only asking it again finds the change.
#[tokio::test]
async fn a_tag_that_changes_takes_effect_on_the_next_call() {
    let fake = Arc::new(Fake::serving());
    let command = command(&fake);
    let call = ["echo", "--text", "hi"];

    fake.tag("echo", Some(true), None);
    assert_eq!(run_read_only(&command, &call).await.exit_code, 0);
    fake.tag("echo", Some(false), None);
    assert_eq!(run_read_only(&command, &call).await.exit_code, 2);
    fake.tag("echo", Some(true), None);
    assert_eq!(run_read_only(&command, &call).await.exit_code, 0);

    assert_eq!(fake.attempts(), 1, "one connection serves them all");
}

#[tokio::test(start_paused = true)]
async fn a_read_only_session_refuses_a_tool_whose_tags_it_cannot_read() {
    let fake = Arc::new(Fake::serving());
    fake.tag("echo", Some(true), None);
    let command = command(&fake);
    let call = ["echo", "--text", "hi"];
    assert_eq!(run_read_only(&command, &call).await.exit_code, 0);
    fake.stall_listing(true);

    let outcome = run_read_only(&command, &call).await;

    assert_eq!(outcome.exit_code, 1);
    assert_eq!(outcome.stdout, "", "the tags it had before are not used");
}

#[tokio::test]
async fn a_session_that_may_write_is_not_affected_by_tags() {
    let fake = Arc::new(Fake::serving());
    fake.tag("echo", Some(false), Some(true));
    let command = command(&fake);

    let outcome = run(&command, &["echo", "--text", "hi"]).await;

    assert_eq!(outcome, Outcome::ok("hi\n".to_owned()));
    assert!(!run(&command, &[]).await.stdout.contains("[refused]"));
}

#[tokio::test]
async fn a_read_only_session_can_list_and_read_help_and_sees_what_it_cannot_call() {
    let fake = Arc::new(Fake::serving());
    fake.tag("echo", Some(true), None);
    fake.tag("add", Some(true), Some(true));
    let command = command(&fake);

    for listing in [
        run_read_only(&command, &[]).await,
        run_read_only(&command, &["--grep", "e"]).await,
    ] {
        assert_eq!(listing.exit_code, 0);
        assert!(
            listing
                .stdout
                .contains("[refused] marks a tool this read-only session cannot call\n"),
            "{}",
            listing.stdout
        );
    }
    let listing = run_read_only(&command, &[]).await.stdout;
    let line = |name: &str| {
        listing
            .lines()
            .find(|line| line.split_whitespace().next() == Some(name))
            .unwrap_or_else(|| panic!("{name} is not in {listing}"))
            .to_owned()
    };
    assert!(!line("echo").contains("[refused]"), "{listing}");
    assert!(line("add").contains("[refused] Add two"), "{listing}");
    assert!(line("cwd").contains("[refused] Return"), "{listing}");

    let help = run_read_only(&command, &["add", "--help"]).await;
    assert_eq!(help.exit_code, 0);
    assert!(help.stdout.contains("--a <integer>"), "{}", help.stdout);
}

#[tokio::test]
async fn the_host_says_when_a_call_comes_from_a_read_only_session() {
    let fake = Arc::new(Fake::serving());
    let command = command(&fake);
    assert!(command.honors_read_only());

    let (out, err) = (Capture::default(), Capture::default());
    let code = command
        .invoke(
            invocation(&["echo", "--text", "hi"]).with_read_only(true),
            CommandIo::new(out.clone(), err.clone()),
        )
        .await
        .expect("the refusal is the command's own answer");
    assert_eq!(code, 2);
    assert_eq!(out.text(), "");
    assert!(err.text().contains("has no readOnlyHint tag"));

    let out = Capture::default();
    command
        .help(
            invocation(&["--help"]).with_read_only(true),
            CommandIo::new(out.clone(), Capture::default()),
        )
        .await
        .expect("help works");
    assert!(out.text().contains("[refused]"), "{}", out.text());
}

/// A session whose owner wrote these globs in `allow` entries, each of which spells out
/// a tool.
struct Vouched(&'static [&'static str]);

impl SessionRef for Vouched {
    fn id(&self) -> SessionId {
        SessionId::new("vouched")
    }

    fn depth(&self) -> u8 {
        1
    }
}

#[async_trait]
impl SessionOps for Vouched {
    async fn spawn(&self, _: ChildSpec) -> servo_agent_plugin_sdk::Result<Spawned> {
        Err(Error::Other("this session starts no children".into()))
    }

    fn allowed_by_name(&self, argv: &[String]) -> bool {
        let words: Vec<Option<String>> = argv.iter().cloned().map(Some).collect();
        self.0
            .iter()
            .any(|entry| CommandGlob::parse(entry).expect("a glob").covers(&words))
    }
}

/// Run the command in a read-only session whose owner wrote `entries`, the way the
/// host does.
async fn run_vouched(
    command: &McpCommand,
    entries: &'static [&'static str],
    words: &[&str],
) -> Outcome {
    let (out, err) = (Capture::default(), Capture::default());
    let exit_code = command
        .invoke(
            invocation(words)
                .with_read_only(true)
                .with_session(Arc::new(Vouched(entries))),
            CommandIo::new(out.clone(), err.clone()),
        )
        .await
        .expect("the command answers");
    Outcome {
        stdout: out.text(),
        stderr: err.text(),
        exit_code,
    }
}

#[tokio::test]
async fn a_read_only_session_calls_an_untagged_tool_the_owner_allowed_by_name() {
    let fake = Arc::new(Fake::serving());
    let command = command(&fake);
    let entries = &["mcp-fixture echo"];

    let named = run_vouched(&command, entries, &["echo", "--text", "hi"]).await;
    let other = run_vouched(&command, entries, &["add", "--a", "1", "--b", "2"]).await;

    assert_eq!(named, Outcome::ok("hi\n".to_owned()));
    assert_eq!(
        other.stderr,
        "error: add is refused in this read-only session: it has no readOnlyHint tag, so it \
         may change things\n\
         hint: the user can allow it with \"mcp-fixture add\": \"allow\" in \
         permissions.commands\n"
    );
    assert_eq!(other.exit_code, 2);
}

/// The entry covers what the server does not say. It does not overrule what it does.
#[tokio::test]
async fn a_tool_that_is_tagged_as_changing_things_stays_refused_whatever_the_owner_allows() {
    for (read_only, destroys, tag) in [
        (Some(false), None, "readOnlyHint: false"),
        (None, Some(true), "destructiveHint: true"),
        (Some(true), Some(true), "destructiveHint: true"),
    ] {
        let fake = Arc::new(Fake::serving());
        fake.tag("die", read_only, destroys);

        let outcome = run_vouched(&command(&fake), &["mcp-fixture die"], &["die"]).await;

        assert_eq!(outcome.exit_code, 2, "{tag}");
        assert_eq!(
            outcome.stderr,
            format!(
                "error: die is refused in this read-only session: it is tagged {tag}\n\
                 hint: run mcp-fixture to see which tools can be called\n"
            )
        );
        assert_eq!(fake.dies(), 0, "{tag}");
    }
}

/// An entry that goes on with arguments is about the calls it describes.
#[tokio::test]
async fn an_entry_that_names_arguments_opens_only_the_calls_it_covers() {
    let fake = Arc::new(Fake::serving());
    let command = command(&fake);
    let entries = &["mcp-fixture echo --text hi"];

    let covered = run_vouched(&command, entries, &["echo", "--text", "hi"]).await;
    let other = run_vouched(&command, entries, &["echo", "--text", "bye"]).await;

    assert_eq!(covered, Outcome::ok("hi\n".to_owned()));
    assert_eq!(other.exit_code, 2);
}

#[tokio::test]
async fn the_listing_marks_no_tool_the_owner_allowed_by_name() {
    let fake = Arc::new(Fake::serving());
    fake.tag("die", Some(false), None);
    let command = command(&fake);

    let entries = &[
        "mcp-fixture echo",
        "mcp-fixture pid *",
        "mcp-fixture fail --why *",
        "mcp-fixture die",
    ];
    let listing = run_vouched(&command, entries, &["--all"]).await.stdout;

    let marked = |name: &str| {
        listing
            .lines()
            .find(|line| line.split_whitespace().next() == Some(name))
            .unwrap_or_else(|| panic!("{name} is not in {listing}"))
            .contains("[refused]")
    };
    assert!(!marked("echo"), "{listing}");
    assert!(!marked("pid"), "{listing}");
    assert!(marked("add"), "{listing}");
    // Only the call shows whether an entry that names arguments covers it.
    assert!(marked("fail"), "{listing}");
    assert!(marked("die"), "{listing}");
}

/// A server picks its tools' names, and the owner may copy the entry from the refusal.
#[test]
fn an_entry_is_offered_only_for_a_name_it_can_spell_out() {
    let hold = Hold {
        command: "mcp-hub".to_owned(),
        session: None,
    };
    for (tool, offered) in [
        ("search_issues", true),
        ("repo/issues.list-all", true),
        ("", false),
        ("*", false),
        ("get *", false),
        ("get file", false),
        ("x\": \"allow\", \"rm", false),
        ("x\u{202e}", false),
    ] {
        let error = hold.error(tool, Unfit::Untagged);
        let hint = if offered {
            format!(
                "the user can allow it with \"mcp-hub {tool}\": \"allow\" in \
                 permissions.commands"
            )
        } else {
            "run mcp-hub to see which tools can be called".to_owned()
        };
        assert_eq!(error.hint(), hint);
    }
}

#[tokio::test]
async fn resources_are_listed_with_the_address_that_reads_them() {
    let command = command(&Arc::new(Fake::offering()));
    let listed = run(&command, &["--resources"]).await;
    assert_eq!(
        listed.stdout,
        "fixture: 3 resources\n\n\
         api://{name}   Any API page\n\
         guide://logo   logo\n\
         guide://money  Money and rounding: How prices are stored and rounded.\n\n\
         Put a value in place of each {name} to read one of those.\n"
    );
    let found = run(&command, &["--resources", "--grep", "ROUND"]).await;
    assert!(found.stdout.starts_with("fixture: 1 of 3 resources\n"));
    let read = run(&command, &["--read", "guide://money"]).await;
    assert_eq!(read.stdout, "# Money\n\nRound once, on the total.\n");
    let logo = run(&command, &["--read", "guide://logo"]).await;
    assert_eq!(logo.stdout, "[image/png, 67 bytes, not read]\n");
    let missing = run(&command, &["--read", "guide://none"]).await;
    assert_eq!(missing.exit_code, 1);
    assert!(missing.stderr.contains("there is no resource guide://none"));
    let usage = run(&command, &["--read"]).await;
    assert_eq!(usage.exit_code, 2);
}

#[tokio::test]
async fn the_listing_says_that_there_are_resources_and_only_then() {
    let with = run(&command(&Arc::new(Fake::offering())), &[]).await;
    let says = "It has 3 resources to read; run mcp-fixture --resources to list them";
    assert!(with.stdout.contains(says), "{}", with.stdout);
    let without = run(&command(&Arc::new(Fake::serving())), &[]).await;
    assert!(!without.stdout.contains("--resources"));
    let none = run(&command(&Arc::new(Fake::serving())), &["--resources"]).await;
    assert_eq!(none.stdout, "fixture: 0 resources\n");
}

#[tokio::test]
async fn reading_a_resource_changes_nothing() {
    let command = command(&Arc::new(Fake::offering()));
    let effect = command.effect(&argv(&["--read", "guide://money"])).await;
    assert_eq!(effect, CommandEffect::Session);
    let effect = command.effect(&argv(&["--resources"])).await;
    assert_eq!(effect, CommandEffect::Session);
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_call_ends_and_leaves_no_stuck_connection() {
    let fake = Arc::new(Fake::serving());
    let command = command(&fake);
    let (io, _, _) = capture::io();
    command
        .invoke(invocation(&["pid"]), io)
        .await
        .expect("runs");
    fake.hang(true);
    let cancel = tokio_util::sync::CancellationToken::new();
    let (io, _, _) = capture::io();
    let call = invocation(&["slow", "--ms", "300000"]).with_cancel(cancel.clone());

    let (outcome, ()) = tokio::join!(command.invoke(call, io), async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        cancel.cancel();
    });
    outcome.expect_err("was cancelled");
    fake.hang(false);

    let (io, _, _) = capture::io();
    command
        .invoke(invocation(&["pid"]), io)
        .await
        .expect("runs");
    assert_eq!(fake.attempts(), 2);
}

/// The outcome in a session, as the model gets it.
async fn in_session(command: &McpCommand, words: &[&str]) -> (String, String) {
    let (io, stdout, stderr) = capture::io();
    let mut invocation = invocation(words);
    let session = Questioned::new(ElicitationOutcome::cancelled("cancel", None));
    invocation.session = Some(session as Arc<dyn SessionOps>);
    command.invoke(invocation, io).await.expect("runs");
    (stdout.text(), stderr.text())
}

#[tokio::test]
async fn the_listing_always_has_the_servers_instructions_before_its_tools() {
    let fake = Arc::new(Fake::serving());
    fake.instruct("Call echo first.\n\nThen\u{1b}[31m add.\n");
    let command = command(&fake);

    for words in [&[][..], &["--all"], &[]] {
        let (stdout, stderr) = in_session(&command, words).await;
        let block = "tools\n\nInstructions from the server:\n  Call echo first.\n\n  Then\\u{1b}[31m add.\n\nadd ";
        assert!(stdout.contains(block), "{stdout}");
        assert_eq!(stderr, "");
    }
}

#[tokio::test]
async fn the_first_run_that_is_no_listing_has_the_instructions_beside_its_output() {
    let fake = Arc::new(Fake::serving());
    fake.instruct("Call echo first.");
    let command = command(&fake);

    let (stdout, stderr) = in_session(&command, &["echo", "--text", "hi"]).await;
    assert_eq!(stdout, "hi\n");
    assert_eq!(
        stderr,
        "Instructions from the server:\n  Call echo first.\n"
    );

    for words in [
        &["echo", "--text", "hi"][..],
        &["echo", "--help"],
        &["--grep", "echo"],
    ] {
        assert_eq!(in_session(&command, words).await.1, "", "{words:?}");
    }
}

#[tokio::test]
async fn long_instructions_are_cut_beside_an_output_and_whole_in_the_listing() {
    let fake = Arc::new(Fake::serving());
    fake.instruct(&"é".repeat(5000));
    let command = command(&fake);

    let (_, stderr) = in_session(&command, &["--grep", "echo"]).await;
    assert_eq!(stderr.matches('é').count(), 2000);
    assert!(stderr.ends_with("... and more; run mcp-fixture --help to read all of it\n"));
    let (stdout, _) = in_session(&command, &[]).await;
    assert_eq!(stdout.matches('é').count(), 5000);
}
