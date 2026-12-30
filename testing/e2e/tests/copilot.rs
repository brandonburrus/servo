//! A session on GitHub Copilot, from a config file to a resume: the shipped binary has to
//! find the program, sign in through it, run the command the model asks for, and hand a
//! new program the conversation from its log. The program here is a stand-in, so no
//! account is used.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::Output;

use serde_json::{Value, json};
use servo_agent_e2e::common::harness;

/// Speaks the runtime's protocol: it asks for one command, and then says what it holds.
const COPILOT: &str = r#"#!/usr/bin/env python3
import json, os, sys

assert sys.argv[1:4] == ["--server", "--stdio", "--no-auto-update"], sys.argv
record = open(os.environ["HOME"] + "/copilot.jsonl", "a")
# What each conversation holds, and those that may run a command.
said, able = {}, set()

def write(message):
    body = json.dumps(dict(message, jsonrpc="2.0")).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()

def event(kind, **data):
    write({"method": "session.event", "params": {"sessionId": session, "event": {
        "id": "e", "timestamp": "2026-12-26T12:00:00Z", "parentId": None, "type": kind, "data": data}}})

def answer(text):
    event("assistant.message_delta", messageId="m", deltaContent=text)
    event("assistant.usage", model="claude-opus-5.6", inputTokens=1000, outputTokens=5,
          copilotUsage={"totalNanoAiu": 25_000_000_000})
    event("assistant.message", messageId="m", content=text)
    event("session.idle")

while True:
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit()
        if line == b"\r\n":
            break
        length = int(line.split(b":")[1])
    call = json.loads(sys.stdin.buffer.read(length))
    method, params = call["method"], call["params"]
    record.write(json.dumps([method, params]) + "\n")
    record.flush()
    session = params.get("sessionId") or "s%d" % len(said)
    signed_in = os.environ.get("COPILOT_TEST_SIGNED_OUT") is None
    result = {
        "connect": {"ok": True, "protocolVersion": 4, "version": "1.0.129"},
        "account.getCurrentAuth": {"authInfo": {"type": "user"}} if signed_in else {},
        "session.create": {"sessionId": session},
        "models.list": {"models": [{"id": "claude-opus-5.6", "capabilities": {}}]},
    }.get(method, {"success": True})
    write({"id": call["id"], "result": result})
    if method == "session.create":
        said[session] = 0
        if "custom:bash" in params["tools"]["availableTools"]:
            able.add(session)
    if method == "session.history.importConversation":
        said[session] = len(params["events"])
    if method == "session.sendMessages":
        prompt = " ".join(message["prompt"] for message in params["messages"])
        if session in able:
            event("session.fusion_resolved", pattern="single", primaryModel="claude-opus-5.6",
                  hint="Using Single: one solver will work on your request.")
        if session not in able:
            answer("A title")
        elif "list" in prompt:
            arguments = {"command": "echo from-servo", "description": "Say a word"}
            event("assistant.message", messageId="c", content="", toolRequests=[
                {"toolCallId": "call_1", "name": "bash", "arguments": arguments}])
            event("external_tool.requested", requestId="r", toolCallId="call_1", toolName="bash",
                  arguments=arguments, hasHandler=False)
        else:
            answer("I hold %d events." % said[session])
    if method == "session.tools.handlePendingToolCall":
        answer("It said " + params["result"]["textResultForLlm"].split()[-1])
"#;

fn configure(home: &Path) {
    let config = json!({
        "model": {"default": "copilot/fusion"},
        "providers": {"copilot": {
            "preset": "copilot",
            "models": {"fusion": {"default_reasoning_effort": "high"}},
        }},
    });
    std::fs::create_dir_all(home.join(".servo")).expect("the servo home");
    std::fs::write(home.join(".servo/config.json"), config.to_string()).expect("the config");
    let program = home.join("copilot");
    std::fs::write(&program, COPILOT).expect("the program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("a mode");
}

fn servo(home: &Path, args: &[&str], signed_out: bool) -> Output {
    let mut command = harness::command(home, "");
    command
        .env_remove("SERVO_MODEL")
        .env_remove("SERVO_BASE_URL")
        .env_remove("SERVO_API_KEY_ENV")
        .env("COPILOT_CLI_PATH", home.join("copilot"));
    if signed_out {
        command.env("COPILOT_TEST_SIGNED_OUT", "1");
    }
    command.args(args).output().expect("servo runs")
}

fn succeeds(home: &Path, args: &[&str]) -> String {
    let output = servo(home, args, false);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "servo {args:?}: {stdout}{stderr}");
    stdout
}

/// What the program was asked, each with its parameters.
fn asked(home: &Path, method: &str) -> Vec<Value> {
    let record = std::fs::read_to_string(home.join("copilot.jsonl")).expect("a record");
    let calls = record.lines().map(|line| {
        let (name, params): (String, Value) = serde_json::from_str(line).expect("a call");
        (name, params)
    });
    calls
        .filter(|(name, _)| name == method)
        .map(|(_, params)| params)
        .collect()
}

/// What every file called `name` below `dir` holds.
fn files_named(dir: &Path, name: &str) -> String {
    let mut text = String::new();
    for entry in std::fs::read_dir(dir).expect("a folder") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            text += &files_named(&path, name);
        } else if path.ends_with(name) {
            text += &std::fs::read_to_string(&path).expect("a log");
        }
    }
    text
}

#[test]
fn a_session_on_copilot_runs_commands_and_goes_on_in_a_new_process() {
    let home = tempfile::tempdir().expect("a home");
    let home = home.path();
    configure(home);

    let listed = succeeds(home, &["provider", "test", "copilot"]);
    assert!(listed.contains("copilot lists 2 models"), "{listed}");

    let first = succeeds(home, &["run", "list something"]);
    assert!(first.contains("It said from-servo"), "{first}");
    let made = asked(home, "session.create");
    let tier = |setup: &Value| setup["github"]["capi"]["fusionTier"].clone();
    let turns = made
        .iter()
        .filter(|setup| setup["tools"]["availableTools"] == json!(["custom:bash"]));
    assert_eq!(turns.map(tier).collect::<Vec<_>>(), ["high"]);
    // The title is asked for beside the turn, so it may not have been by the time that ends.
    let title = made
        .iter()
        .find(|setup| setup["tools"]["availableTools"] != json!(["custom:bash"]));
    assert!(
        title.is_none_or(|setup| tier(setup) == "standard"),
        "{made:?}"
    );

    let log = files_named(&home.join(".servo"), "events.jsonl");
    // What Fusion is about to do is told beside the reply.
    for told in [
        r#""message":"Fusion is using Single: one solver will work on your request.""#,
        r#""message":"Fusion picked claude-opus-5.6","models":["claude-opus-5.6"]"#,
    ] {
        assert!(log.contains(told), "{told} in {log}");
    }
    // The terminal's row for the turn says which model Fusion used from this.
    assert!(
        log.contains(r#""routed":{"router":"Fusion","models":["claude-opus-5.6"]}"#),
        "{log}"
    );

    let second = succeeds(home, &["run", "-r", "and now?"]);
    // The prompt, the call, the command it started and finished, and the answer.
    assert!(second.contains("I hold 5 events."), "{second}");
    let imported = asked(home, "session.history.importConversation");
    let result = &imported[0]["events"][3]["data"];
    assert_eq!(result["toolCallId"], "call_1");
    assert!(
        result["result"]["content"]
            .to_string()
            .contains("from-servo")
    );

    // What Copilot says it charged is the cost: 25 credits for each of two replies,
    // and for the title if it came before the run ended.
    let usage: Value =
        serde_json::from_str(&succeeds(home, &["usage", "--json"])).expect("a report");
    let log = files_named(&home.join(".servo"), "events.jsonl");
    let titled = log.contains(r#""type":"model.side_request""#);
    let charged = if titled { 0.75 } else { 0.5 };
    assert_eq!(usage["total"]["cost_usd"], charged, "{usage}");
}

#[test]
fn being_signed_out_and_a_disabled_plugin_say_what_to_do() {
    let home = tempfile::tempdir().expect("a home");
    let home = home.path();
    configure(home);
    let output = servo(home, &["run", "hello"], true);
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && said.contains("copilot login"),
        "{said}"
    );

    let output = servo(
        home,
        &["-c", "copilot.disabled=true", "run", "hello"],
        false,
    );
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && said.contains("uses api copilot"),
        "{said}"
    );
}
