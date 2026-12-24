//! `--output-schema`: what reaches the model, what is printed, and the exit codes.

use std::io::{Read as _, Write as _};
use std::process::{Output, Stdio};

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{Workspace, after, kinds, runs, says, stderr, to};
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// A workspace whose model is declared to take a schema, with one in `schema.json`.
fn workspace() -> Workspace {
    let workspace = Workspace::new();
    workspace.configure(&declaring(&json!(["response_format"])));
    workspace.write("schema.json", &schema().to_string());
    workspace
}

fn declaring(params: &Value) -> Value {
    json!({
        "session": {"auto_title": false},
        "providers": {"mock": {"models": {"scenario": {
            "capabilities": {"request_params": params}
        }}}},
    })
}

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {"severity": {"enum": ["low", "high"]}},
        "required": ["severity"],
        "additionalProperties": false,
    })
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("UTF-8")
}

const RUN: [&str; 4] = ["run", "--output-schema", "schema.json", "rate it"];

#[test]
fn a_fitting_answer_is_all_that_is_printed() {
    let answer = "{ \"severity\": \"low\" }";
    let mock = Mock::start(vec![says(&format!("\n{answer}\n"))]);
    let workspace = workspace();
    let output = workspace.succeeds(&mock, &RUN);
    assert_eq!(
        stdout(&output),
        format!("{answer}\n"),
        "as the model wrote it"
    );
    assert_eq!(
        mock.requests()[0]["response_format"],
        json!({
            "type": "json_schema",
            "json_schema": {"name": "answer", "schema": schema(), "strict": true},
        })
    );
    let log = workspace.log_of("rate it");
    assert_eq!(kinds(&log).last(), Some(&"run.result"));
    assert_eq!(
        log.last().expect("a record")["value"],
        json!({"severity": "low"})
    );
}

#[test]
fn what_is_said_before_the_answer_is_not_printed() {
    let mut first = runs("true");
    first.text = Some("Let me look.".to_owned());
    let mock = Mock::start(vec![first, says("{\"severity\":\"high\"}")]);
    let output = workspace().succeeds(&mock, &RUN);
    assert_eq!(stdout(&output), "{\"severity\":\"high\"}\n");
}

/// An agent that answers after the first turn starts a second one.
#[test]
fn the_answer_of_the_last_turn_is_the_one_checked_and_printed() {
    for (last, code) in [("high", 0), ("dire", 6)] {
        let workspace = workspace();
        let mut late = after(3, says("It looks bad."));
        late.delay_ms = 500;
        let mock = Mock::start(vec![
            to("rate it", runs("agent start 'look closely'")),
            to("rate it", says("{\"severity\":\"low\"}")),
            to("look closely", late),
            to("rate it", says(&format!("{{\"severity\":\"{last}\"}}"))),
        ]);
        let output = workspace.servo(&mock, &RUN);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        let printed = if code == 0 {
            "{\"severity\":\"high\"}\n"
        } else {
            ""
        };
        assert_eq!(stdout(&output), printed);
        let log = workspace.log_of("rate it");
        let kinds = kinds(&log);
        let turns = kinds.iter().filter(|kind| **kind == "turn.finished");
        assert_eq!(turns.count(), 2, "{kinds:?}");
        let results = kinds.iter().filter(|kind| **kind == "run.result");
        assert_eq!(results.count(), 1, "{kinds:?}");
    }
}

/// A models.dev that lists the model as one that takes a schema and has a price.
fn models_dev() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}/", listener.local_addr().expect("an address"));
    let body = json!({"mock": {"models": {"scenario": {
        "limit": {"context": 100_000},
        "structured_output": true,
        "cost": {"input": 1, "output": 1},
    }}}})
    .to_string();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("a request");
            let _ = stream.read(&mut [0; 4096]).expect("a request");
            write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .expect("a reply");
        }
    });
    url
}

#[test]
fn the_first_run_on_a_machine_waits_for_what_the_catalog_says() {
    let url = models_dev();
    for flags in [["--output-schema", "schema.json"], ["--max-cost", "5"]] {
        let workspace = workspace();
        workspace.configure(&json!({"session": {"auto_title": false}}));
        let answer = "{\"severity\":\"low\"}";
        let mock = Mock::start(vec![says(answer)]);
        let mut command = workspace.command(&mock);
        command.env("SERVO_MODELS_DEV_URL", &url);
        command.arg("run").args(flags).arg("rate it");
        let output = command.output().expect("servo runs");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(stdout(&output), format!("{answer}\n"));
    }
}

#[test]
fn the_schema_takes_the_place_of_a_configured_format() {
    let workspace = workspace();
    let mut config = declaring(&json!(["response_format"]));
    config["providers"]["mock"]["models"]["scenario"]["request"] =
        json!({"response_format": "json_object"});
    workspace.configure(&config);
    let mock = Mock::start(vec![says("{\"severity\":\"low\"}")]);
    workspace.succeeds(&mock, &RUN);
    let format = &mock.requests()[0]["response_format"];
    assert_eq!(format["json_schema"]["name"], "answer", "{format}");
}

#[test]
fn an_answer_that_does_not_fit_is_said_on_stderr_alone() {
    let mock = Mock::start(vec![says("{\"severity\":\"dire\"}")]);
    let workspace = workspace();
    let output = workspace.servo(&mock, &RUN);
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    assert_eq!(stdout(&output), "");
    let said = stderr(&output);
    let (reason, answer) = (
        said.find("at /severity: "),
        said.find("{\"severity\":\"dire\"}"),
    );
    assert!(reason.is_some() && reason < answer, "{said}");
    let log = workspace.log_of("rate it");
    assert_eq!(log.last().expect("a record")["valid"], json!(false));
}

#[test]
fn a_refusal_a_cut_off_and_silence_are_not_answers() {
    let refusal = Reply {
        refusal: Some("I cannot help with that.".to_owned()),
        ..Reply::default()
    };
    let cut_off = Reply {
        finish_reason: Some("length".to_owned()),
        ..says("{\"severity\":\"low\"}")
    };
    for (reply, why) in [
        (refusal, "the model refused to answer"),
        (cut_off, "the answer was cut off at the output token limit"),
        (says(""), "the model gave no answer"),
        (says("It is low."), "not JSON"),
    ] {
        let output = workspace().servo(&Mock::start(vec![reply]), &RUN);
        assert_eq!(output.status.code(), Some(6), "{why}: {output:?}");
        assert_eq!(stdout(&output), "", "{why}");
        assert!(stderr(&output).contains(why), "{why}: {}", stderr(&output));
    }
}

#[test]
fn the_json_stream_ends_with_the_result() {
    for (answer, code, result) in [
        (
            "{\"severity\":\"low\"}",
            0,
            json!({"valid": true, "value": {"severity": "low"}}),
        ),
        (
            "nope",
            6,
            json!({
                "valid": false,
                "errors": [{"path": "", "message": "not JSON: expected ident at line 1 column 2"}],
                "answer": "nope",
            }),
        ),
    ] {
        let mock = Mock::start(vec![says(answer)]);
        let output = workspace().servo(
            &mock,
            &["run", "--json", "--output-schema", "schema.json", "rate it"],
        );
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        let lines = stdout(&output);
        let last: Value =
            serde_json::from_str(lines.lines().last().expect("a line")).expect("JSON");
        assert_eq!(last["type"], "run.result");
        assert!(last["seq"].is_u64() && last["ts"].is_string(), "{last}");
        for (key, value) in result.as_object().expect("an object") {
            assert_eq!(&last[key], value, "{last}");
        }
    }
}

/// A token Servo knows by its pattern, put together here so that no scanner takes this
/// file for one that has it.
fn token() -> String {
    format!("ghp_{}", "a1B2".repeat(9))
}

/// JSON can spell a letter as an escape, and of two members with one name a parser keeps
/// only the last.
#[test]
fn a_secret_in_an_answer_is_nowhere_however_it_is_spelled() {
    let escaped = token().replacen('g', "\\u0067", 1);
    for said in [
        format!("{{\"severity\":\"{}\"}}", token()),
        format!("{{\"severity\":\"{escaped}\"}}"),
        format!("{{\"severity\":\"{escaped}\",\"severity\":\"low\"}}"),
    ] {
        for flags in [&[][..], &["--json"]] {
            let mock = Mock::start(vec![says(&said)]);
            let workspace = workspace();
            let args = [&["run"], flags, &RUN[1..]].concat();
            let output = workspace.servo(&mock, &args);
            assert_eq!(output.status.code(), Some(6), "{said}: {output:?}");
            assert!(stdout(&output).is_empty() == flags.is_empty());
            let log = format!("{:?}", workspace.log_of("rate it"));
            for text in [stdout(&output), stderr(&output), log] {
                assert!(!text.contains("a1B2a1B2"), "{said}: {text}");
            }
        }
    }
}

#[test]
fn a_schema_with_a_secret_is_not_sent() {
    let mock = Mock::start(Vec::new());
    let workspace = workspace();
    let mut schema = schema();
    schema["description"] = token().into();
    workspace.write("schema.json", &schema.to_string());
    let output = workspace.servo(&mock, &RUN);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(stderr(&output).contains("a secret"), "{}", stderr(&output));
    assert!(!stderr(&output).contains(&token()));
    assert!(mock.requests().is_empty());
}

/// What the model wrote is the answer, also where a terminal would act on it.
#[test]
fn an_answer_keeps_the_characters_a_terminal_would_act_on() {
    let mock = Mock::start(vec![says("{\"note\":\"a\u{202e}b\"}")]);
    let workspace = workspace();
    workspace.write("schema.json", "{\"type\":\"object\"}");
    let output = workspace.succeeds(&mock, &RUN);
    assert_eq!(stdout(&output), "{\"note\":\"a\\u202eb\"}\n");
}

/// Exit `0` says that the answer was printed.
#[test]
fn a_run_whose_answer_nobody_reads_does_not_end_clean() {
    for flags in [&[][..], &["--json"]] {
        let mock = Mock::start(vec![says("{\"severity\":\"low\"}")]);
        let workspace = workspace();
        let mut child = workspace
            .command(&mock)
            .args([&["run"], flags, &RUN[1..]].concat())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("servo starts");
        drop(child.stdout.take());
        let output = child.wait_with_output().expect("servo ends");
        assert_eq!(output.status.code(), Some(1), "{flags:?}: {output:?}");
        assert!(
            stderr(&output).contains("the answer could not be written"),
            "{}",
            stderr(&output)
        );
    }
}

/// The log on stdout has a reply once it is whole, so nothing of one is said before it
/// was looked through.
#[test]
fn the_json_stream_says_no_piece_of_an_answer() {
    let mock = Mock::start(vec![says("{\"severity\":\"low\"}")]);
    let output = workspace().succeeds(&mock, &[&["run", "--json"], &RUN[1..]].concat());
    let lines = stdout(&output);
    assert!(lines.contains("\"model.response\""), "{lines}");
    assert!(!lines.contains("\"model.delta\""), "{lines}");
}

#[test]
fn a_run_that_did_not_finish_is_not_checked() {
    let workspace = workspace();
    let mock = Mock::start(vec![runs("true"), says("never asked")]);
    let mut args = vec!["-c", "budgeting.limits.requests=1"];
    args.extend(RUN);
    let output = workspace.servo(&mock, &args);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert_eq!(stdout(&output), "");
    assert!(!kinds(&workspace.log_of("rate it")).contains(&"run.result"));
}

#[test]
fn a_run_that_ended_for_want_of_permission_is_not_checked() {
    let workspace = workspace();
    let mock = Mock::start(vec![runs("touch made"), says("never asked")]);
    let mut args = vec!["run", "--permissions", "manual", "--on-ask", "fail"];
    args.extend(&RUN[1..]);
    let output = workspace.servo(&mock, &args);
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert_eq!(stdout(&output), "");
    assert!(!kinds(&workspace.log_of("rate it")).contains(&"run.result"));
}

#[test]
fn agents_answer_in_words() {
    let mock = Mock::start(vec![
        to("rate it", runs("agent run 'look closely'")),
        to("look closely", says("It looks low.")),
        to("rate it", says("{\"severity\":\"low\"}")),
    ]);
    let output = workspace().succeeds(&mock, &RUN);
    assert_eq!(stdout(&output), "{\"severity\":\"low\"}\n");
    let format = |task| mock.requests_to(task)[0].get("response_format").cloned();
    assert!(format("rate it").is_some());
    assert_eq!(format("look closely"), None);
}

#[test]
fn a_resumed_session_answers_in_the_schema() {
    let workspace = workspace();
    let mock = Mock::start(vec![says("hello"), says("{\"severity\":\"low\"}")]);
    workspace.succeeds(&mock, &["run", "say hello"]);
    let mut args = RUN.to_vec();
    args.insert(1, "-r");
    let output = workspace.succeeds(&mock, &args);
    assert_eq!(stdout(&output), "{\"severity\":\"low\"}\n");
}

#[test]
fn a_model_not_known_to_take_a_schema_is_refused_before_anything_is_stored() {
    for (config, why) in [
        (
            declaring(&json!(["seed"])),
            "does not support structured output",
        ),
        (json!({}), "is not known to support structured output"),
    ] {
        let workspace = workspace();
        workspace.configure(&config);
        let mock = Mock::start(Vec::new());
        let output = workspace.servo(&mock, &RUN);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(stderr(&output).contains(why), "{}", stderr(&output));
        assert!(stderr(&output).contains("capabilities.request_params"));
        assert_eq!(mock.received(), 0);
        assert!(workspace.logs().is_empty());
    }
}

#[test]
fn a_schema_servo_cannot_use_is_refused_before_anything_is_sent() {
    let workspace = workspace();
    workspace.write("secret.json", "{\"type\": \"string\"}");
    let beside = workspace.project.join("secret.json");
    let mock = Mock::start(Vec::new());
    for (schema, why) in [
        (
            "{\"type\": \"objekt\"}".to_owned(),
            "is not a valid JSON Schema",
        ),
        ("{".to_owned(), "is not JSON"),
        (
            json!({"$ref": format!("file://{}", beside.display())}).to_string(),
            "which Servo does not load",
        ),
        (
            json!({"$ref": "https://example.com/s.json"}).to_string(),
            "which Servo does not load",
        ),
    ] {
        workspace.write("schema.json", &schema);
        let output = workspace.servo(&mock, &RUN);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(stderr(&output).contains(why), "{why}: {}", stderr(&output));
    }
    assert_eq!(mock.received(), 0);
    assert!(workspace.logs().is_empty());
}

#[test]
fn the_schema_can_come_from_stdin() {
    let mock = Mock::start(vec![says("{\"severity\":\"low\"}")]);
    let workspace = workspace();
    let mut child = workspace
        .command(&mock)
        .args(["run", "--output-schema", "-", "rate it"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("servo starts");
    let mut stdin = child.stdin.take().expect("stdin");
    stdin
        .write_all(schema().to_string().as_bytes())
        .expect("written");
    drop(stdin);
    let output = child.wait_with_output().expect("servo exits");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(stdout(&output), "{\"severity\":\"low\"}\n");
}

/// A first request the endpoint refuses over the schema is the command line's to fix. The
/// same refusal once the model has answered, or one about something else, is a failure.
#[test]
fn an_endpoint_that_refuses_the_schema_is_a_usage_problem() {
    let refuses = |message: &str| Reply {
        status: Some(400),
        error_body: Some(json!({"error": {"message": message}})),
        ..Reply::default()
    };
    let about = "Invalid schema for response_format 'answer'";
    for (replies, code) in [
        (vec![refuses(about)], 2),
        (vec![refuses("Unknown model")], 1),
        (vec![runs("true"), refuses(about)], 1),
    ] {
        let output = workspace().servo(&Mock::start(replies), &RUN);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert_eq!(stdout(&output), "");
    }
}
