//! `servo run --detach`: a run that goes on once the command that started it has returned.

use std::io::{BufRead as _, BufReader, Read as _};

use serde_json::{Value, json};
use servo_agent_core::host::HostState;

use super::keychain::keychain_of_another;
use super::*;

/// Runs until the file `gate` is there.
const AT_THE_GATE: &str = "until [ -e gate ]; do sleep 0.05; done; echo through";

/// The records of the kind `named` in the log of the session `id`.
fn records(home: &Home, id: &str, named: &str) -> Vec<Value> {
    let log = home.servo().join("sessions").join(id).join("events.jsonl");
    let log = std::fs::read_to_string(log).expect("a log");
    let records = log
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok());
    records
        .filter(|record: &Value| record["type"] == named)
        .collect()
}

/// What `servo session wait --json` says of `id`, with its exit code.
fn waited(home: &Home, mock: &Mock, id: &str) -> (Option<i32>, Value) {
    let waited = home.servo_at(home.path(), mock, &["session", "wait", id, "--json"]);
    let said = serde_json::from_slice(&waited.stdout);
    (waited.status.code(), said.expect("one object"))
}

#[test]
fn a_detached_run_goes_on_and_its_log_says_how_it_went() {
    let home = Home::new();
    let mock = Mock::start(vec![calls(AT_THE_GATE), says("{\"done\": true}")]);
    let provider = json!({"api": "chat_completions", "base_url": mock.base_url(),
        "capabilities": {"request_params": ["response_format"]}});
    let config = json!({"providers": {"mock": provider}});
    std::fs::write(home.servo().join("config.json"), config.to_string()).expect("a config");
    let schema = json!({"type": "object", "required": ["done"]});
    std::fs::write(home.path().join("schema.json"), schema.to_string()).expect("a schema");
    let args = [
        &["run", "-d", "--name", "Update dependencies"][..],
        &["--max-requests", "9", "--output-schema", "schema.json"],
        &["--approve", "always"],
        &["update them all"],
    ];
    let id = printed(&home.servo_at(home.path(), &mock, &args.concat()));
    let id = id.trim_end();

    eventually("it works", || home.host().state == HostState::Working);
    assert_eq!(home.host().session.as_str(), id);
    let listed = home.servo_at(home.path(), &mock, &["session", "ls", "--json"]);
    let listed: Value = serde_json::from_str(printed(&listed).trim_end()).expect("one session");
    assert_eq!(listed["title"], "Update dependencies");
    assert_eq!(records(&home, id, "user.message").len(), 1);
    assert_eq!(records(&home, id, "run.ended").len(), 0);

    let again = home.servo_at(home.path(), &mock, &["run", "-d", "-r", id, "and this"]);
    assert_eq!(again.status.code(), Some(2), "{again:?}");
    let why = String::from_utf8_lossy(&again.stderr).into_owned();
    assert!(
        why.contains("is running, so servo run cannot resume it"),
        "{why}"
    );

    std::fs::write(home.path().join("gate"), "").expect("the gate opens");
    let expected = json!({
        "session_id": id, "reason": "completed", "exit_code": 0, "answer": "{\"done\": true}",
        "result": {"valid": true, "value": {"done": true}}
    });
    assert_eq!(waited(&home, &mock, id), (Some(0), expected.clone()));
    let started = &records(&home, id, "run.started")[0];
    assert_eq!(started["limits"], json!({"requests": 9}));
    assert_eq!(started["output_schema"], schema);
    assert_eq!(started["approve"], "always");
    assert_eq!(
        records(&home, id, "run.ended")[0]["result"],
        expected["result"]
    );
    assert_eq!(mock.titles(), Vec::<Value>::new(), "it has a name");

    // The log alone says it as well.
    home.stop_all();
    assert_eq!(waited(&home, &mock, id), (Some(0), expected));
    assert!(home.hosts().is_empty());
}

#[test]
fn a_crash_in_a_detached_run_keeps_its_limits() {
    let home = Home::new();
    let mock = Mock::start(vec![
        calls(AT_THE_GATE),
        calls("true"),
        says("Never asked."),
    ]);
    let args = [
        "run",
        "-d",
        "--json",
        "--max-requests",
        "2",
        "take your time",
    ];
    let begun: Value = serde_json::from_str(&printed(&home.servo_at(home.path(), &mock, &args)))
        .expect("one object");
    let id = begun["session_id"].as_str().expect("an ID");
    eventually("it is at the gate", || {
        !records(&home, id, "tool.started").is_empty()
    });
    let host = home.host();
    signal(host.pid, "KILL");
    eventually("the host ended", || !runs(host.pid));
    let (code, said) = waited(&home, &mock, id);
    assert_eq!((code, &said["reason"]), (Some(1), &json!("error")));

    let sent = home.servo_at(home.path(), &mock, &["session", "send", id, "go on"]);
    assert!(sent.status.success(), "{sent:?}");
    let (code, said) = waited(&home, &mock, id);
    assert_eq!((code, &said["reason"]), (Some(4), &json!("stopped")));
    assert_eq!(mock.received(), 2);
    assert_eq!(records(&home, id, "run.started").len(), 1);
    assert_eq!(records(&home, id, "run.ended")[0]["reason"], "stopped");
    home.stop_all();
}

#[test]
fn a_run_that_cannot_begin_fails_before_it_is_detached() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let detach = |set: &dyn Fn(&mut Command), args: &[&str]| {
        let mut servo = harness::command_for("servo-fixture", home.path(), &mock.base_url());
        set(&mut servo);
        let output = servo.args(["run", "-d"]).args(args).output();
        let output = output.expect("it runs");
        assert_eq!(output.stdout, b"", "{output:?}");
        assert!(home.hosts().is_empty(), "{output:?}");
        let why = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.code(), why)
    };
    let without_key = |servo: &mut Command| {
        servo.env("SERVO_API_KEY_ENV", "NOT_SET_HERE");
    };
    let (code, why) = detach(&without_key, &["do it"]);
    assert_eq!(code, Some(1), "as a run that fails by it: {why}");
    assert!(why.contains("NOT_SET_HERE is not set"), "{why}");
    let (code, why) = detach(&|_| (), &["--attach", "gone.png", "do it"]);
    assert_eq!(code, Some(2), "{why}");
    assert!(why.contains("gone.png could not be read"), "{why}");
    let from_bash = |servo: &mut Command| {
        servo.env("SERVO_BASH", "1");
    };
    let (code, why) = detach(&from_bash, &["do it"]);
    assert_eq!(code, Some(2), "{why}");
    assert!(why.contains("--detach is not available"), "{why}");

    assert_eq!(mock.received(), 0);
    let listed = home.servo_at(home.path(), &mock, &["session", "ls", "--json"]);
    assert_eq!(printed(&listed), "", "nothing is left of any of them");
}

/// Whoever started the run is there to unlock the keychain, or to give up on it.
#[test]
fn a_detached_run_begins_once_the_keychain_is_unlocked() {
    let home = Home::new();
    let mock = Mock::start(vec![says("my turn now")]);
    let lock = keychain_of_another(&home, &mock);
    let waiting = || {
        let mut run = harness::command_for("servo-fixture", home.path(), &mock.base_url())
            .env(
                "SERVO_SECRETS_TEST_BACKEND",
                home.path().join("secrets.json"),
            )
            .env_remove("SERVO_API_KEY_ENV")
            .args(["run", "-d", "hello"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("it runs");
        let mut told = String::new();
        BufReader::new(run.stderr.take().expect("a pipe"))
            .read_line(&mut told)
            .expect("text");
        assert_eq!(told, "servo: Waiting for you to unlock the keychain\n");
        run
    };
    let mut given_up = waiting();
    signal(given_up.id(), "INT");
    assert_eq!(given_up.wait().expect("it ends").code(), Some(3));
    eventually("its host ended", || home.nothing_runs());

    let mut run = waiting();
    drop(lock);
    assert!(run.wait().expect("it ends").success());
    let mut id = String::new();
    let mut said = run.stdout.take().expect("a pipe");
    said.read_to_string(&mut id).expect("an ID");
    let (code, said) = waited(&home, &mock, id.trim_end());
    assert_eq!((code, &said["answer"]), (Some(0), &json!("my turn now")));
    home.stop_all();
}
