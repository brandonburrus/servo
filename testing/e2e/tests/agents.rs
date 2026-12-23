//! The `agent` command through a real `servo run`: the model starts an agent from
//! bash, the agent works in a session of its own, and its answer comes back.

#![cfg(unix)]

use std::process::{Output, Stdio};

use serde_json::{Value, json};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Reply, ToolCall};

/// A reply that ends its turn with `text`.
fn says(text: &str) -> Reply {
    Reply {
        text: Some(text.to_owned()),
        ..Reply::default()
    }
}

/// A reply that runs `command`.
fn runs(command: &str) -> Reply {
    Reply {
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: json!({"command": command, "description": "work with an agent"}),
        }],
        ..Reply::default()
    }
}

/// `servo <args>` in a scratch directory, whose home has one agent definition.
fn servo(mock: &Mock, args: &[&str]) -> Output {
    let output = servo_with(mock, "", args);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    output
}

/// The same with more `fields` in the definition, however it exits.
fn servo_with(mock: &Mock, fields: &str, args: &[&str]) -> Output {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    std::fs::create_dir_all(home.join("agents")).expect("an agents directory");
    std::fs::create_dir_all(&project).expect("a project");
    std::fs::write(
        home.join("agents/helper.md"),
        format!(
            "---\nname: helper\ndescription: Helps with greetings.\n{fields}---\nAlways be brief.\n"
        ),
    )
    .expect("a definition");
    let output = harness::command(&project, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    output
}

fn messages(request: &Value) -> &Vec<Value> {
    request["messages"].as_array().expect("messages")
}

/// The text of a message, whether it was sent as a string or in parts.
fn text(message: &Value) -> String {
    match &message["content"] {
        Value::String(text) => text.clone(),
        parts => parts
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect(),
    }
}

/// What the last `bash` call of a request printed.
fn tool_result(request: &Value) -> String {
    let results = messages(request).iter().rev();
    results
        .filter(|message| message["role"] == "tool")
        .map(text)
        .next()
        .expect("a tool result")
}

#[test]
fn run_prints_the_agents_answer_where_the_command_was_called() {
    let mock = Mock::start(vec![
        runs("agent run 'say hi'"),
        says("hi from the agent"),
        says("done"),
    ]);
    let output = servo(&mock, &["run", "greet me"]);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "done\n");

    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    let agent = messages(&requests[1]);
    assert_eq!(text(agent.last().expect("a task")), "say hi");
    assert!(
        !agent
            .iter()
            .any(|message| text(message).contains("greet me")),
        "a fresh agent knows only its task: {agent:?}"
    );
    let result = tool_result(&requests[2]);
    assert!(result.starts_with("exit=0 "), "{result}");
    assert!(result.ends_with("\nhi from the agent\n"), "{result}");
}

#[test]
fn a_started_agent_is_listed_and_its_answer_reaches_the_session() {
    // The loop only makes the order of the requests certain: the session asks again
    // once the agent has its answer.
    let command = "agent start --name greeter 'say hi'\n\
                   until agent list | grep -q finished; do sleep 0.05; done\n\
                   agent list --json\n\
                   agent transcript 1";
    let mock = Mock::start(vec![runs(command), says("hi from the agent"), says("done")]);
    servo(&mock, &["run", "greet me"]);

    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    let result = tool_result(&requests[2]);
    let mut lines = result.lines().skip(1);
    assert_eq!(lines.next(), Some("1"), "{result}");
    let listed: Value = serde_json::from_str(lines.next().expect("a list")).expect("an object");
    assert_eq!(listed["id"], "1");
    assert_eq!(listed["label"], "greeter");
    assert_eq!(listed["state"], "finished");
    assert_eq!(listed["requests"], 1);
    let transcript: Vec<&str> = lines.collect();
    assert_eq!(
        transcript,
        ["user: say hi", "", "agent: hi from the agent"],
        "{result}"
    );
    let delivered = messages(&requests[2])
        .iter()
        .any(|message| message["role"] == "user" && text(message).contains("hi from the agent"));
    assert!(delivered, "{:?}", requests[2]);
}

#[test]
fn a_definition_is_offered_by_name_and_an_unknown_one_is_refused() {
    let mock = Mock::start(vec![
        runs("agent start --agent nobody hi; echo code $?; agent run --agent helper hi"),
        says("hi"),
        says("done"),
    ]);
    servo(&mock, &["run", "greet me"]);

    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    let prompt = |request: &Value| text(&messages(request)[0]);
    assert!(
        prompt(&requests[0]).contains("- helper: Helps with greetings."),
        "{}",
        prompt(&requests[0])
    );
    assert!(!prompt(&requests[0]).contains("Always be brief."));
    assert!(prompt(&requests[1]).contains("Always be brief."));
    let result = tool_result(&requests[2]);
    assert!(
        result.contains("agent: no agent definition is called nobody; there is helper\ncode 2\n"),
        "{result}"
    );
    assert!(result.ends_with("\nhi\n"), "{result}");
}

/// The commands the system prompt of `request` lists.
fn offered(request: &Value) -> Vec<String> {
    let prompt = text(&messages(request)[0]);
    ["agent", "job", "context", "skill"]
        .into_iter()
        .filter(|name| prompt.contains(&format!("\n- {name}: ")))
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_whole_run_follows_a_definition() {
    let mock = Mock::start(vec![runs("job list; echo code $?"), says("done")]);
    let fields = "model: mock/other\ncommands: [job]\nlimits: { requests: 2 }\n";
    let output = servo_with(&mock, fields, &["run", "--agent", "helper", "greet me"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "done\n");

    let requests = mock.requests();
    let prompt = text(&messages(&requests[0])[0]);
    assert!(prompt.contains("Always be brief."), "{prompt}");
    assert!(!prompt.contains("You are an agent."), "{prompt}");
    assert_eq!(offered(&requests[0]), ["job"], "{prompt}");
    assert_eq!(requests[0]["model"], "other");
    let result = tool_result(&requests[1]);
    assert!(result.contains("code 0\n"), "{result}");
}

#[test]
fn the_limit_of_a_definition_ends_the_run_it_is_for() {
    let mock = Mock::start(vec![runs("true"), says("never sent")]);
    let fields = "limits: { requests: 1 }\n";
    let output = servo_with(&mock, fields, &["run", "--agent", "helper", "greet me"]);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert_eq!(mock.requests().len(), 1);
}

#[test]
fn a_definition_nobody_has_and_one_nothing_can_enforce_start_nothing() {
    for (fields, name, said) in [
        (
            "",
            "nobody",
            "no agent definition is called nobody; there is helper",
        ),
        (
            "read_only: true\n",
            "helper",
            "sandbox.mode is none, which cannot keep",
        ),
    ] {
        let mock = Mock::start(Vec::new());
        let args = [
            "-c",
            "sandbox.mode=none",
            "run",
            "--agent",
            name,
            "greet me",
        ];
        let output = servo_with(&mock, fields, &args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(said), "{stderr}");
        assert_eq!(mock.requests().len(), 0);
    }
}

#[test]
fn the_plugin_is_listed_with_what_it_adds() {
    let mock = Mock::start(Vec::new());
    let output = servo(&mock, &["plugin", "ls", "--json"]);
    let listed = String::from_utf8_lossy(&output.stdout);
    let agents: Value = listed
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("an object"))
        .find(|row| row["id"] == "agents")
        .expect("the agents plugin");
    assert_eq!(agents["enabled"], true);
    assert_eq!(agents["commands"], json!(["agent"]));
    assert_eq!(agents["slash_commands"], json!(["agents"]));
}
