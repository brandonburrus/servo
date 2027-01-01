use servo_agent_plugin_sdk::ProgramWants;

use super::*;

fn start() -> Start<'static> {
    Start {
        cwd: Path::new("/repo"),
        project: vec!["/repo".into()],
        session: None,
        side: "/run/side.sock".into(),
        joins: vec!["/bin/servo".to_owned(), "__agent-side".to_owned()],
        env: vec![("PATH".to_owned(), "/bin".to_owned())],
    }
}

fn driver() -> Claude {
    Claude {
        cwd: "/repo".into(),
        ..Claude::default()
    }
}

fn read(driver: &mut Claude, line: &Value) -> Vec<ProgramNews> {
    driver.read(&line.to_string()).news
}

/// The name that the driver gave the message it wrote.
fn told(driver: &mut Claude, text: &str) -> String {
    let step = driver.tell(text);
    let line: Value = serde_json::from_str(&step.input[0]).unwrap();
    assert_eq!(line["message"]["content"], text);
    line["uuid"].as_str().unwrap().to_owned()
}

fn call(tool: &str, input: &Value) -> Value {
    json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": { "name": TOOL, "arguments": { "tool_name": tool, "input": input } },
    })
}

/// What the tool answers with.
fn decision(step: &ProgramStep) -> Value {
    let line: Value = serde_json::from_str(&step.side[0]).unwrap();
    assert_eq!(line["id"], 3);
    let text = line["result"]["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).unwrap()
}

#[test]
fn it_starts_without_the_settings_of_the_project_and_asks_through_servo() {
    let launch = launch(Path::new("/bin/claude"), start());
    let after = |name: &str| {
        let at = launch.args.iter().position(|arg| arg == name).unwrap();
        launch.args[at + 1].clone()
    };
    assert_eq!(after("--setting-sources"), "user");
    assert_eq!(after("--permission-prompt-tool"), "mcp__servo__ask");
    let servers: Value = serde_json::from_str(&after("--mcp-config")).unwrap();
    let server = &servers["mcpServers"]["servo"];
    assert_eq!(server["command"], "/bin/servo");
    assert_eq!(server["args"], json!(["__agent-side", "/run/side.sock"]));
    assert!(!launch.args.iter().any(|arg| arg.contains("dangerously")));
    assert!(!launch.args.contains(&"--resume".to_owned()));
    assert_eq!(launch.side.as_deref(), Some(Path::new("/run/side.sock")));

    let session = Some("abc");
    let again = super::launch(Path::new("/bin/claude"), Start { session, ..start() });
    assert!(
        again
            .args
            .ends_with(&["--resume".to_owned(), "abc".to_owned()])
    );
}

#[test]
fn what_it_does_and_says_is_told_with_its_session_once() {
    let mut driver = driver();
    let init = json!({ "type": "system", "subtype": "init", "session_id": "s1" });
    assert_eq!(
        read(&mut driver, &init),
        [ProgramNews::Session("s1".to_owned())]
    );
    let said = json!({
        "type": "assistant", "session_id": "s1",
        "message": { "content": [
            { "type": "thinking", "thinking": "hm" },
            { "type": "text", "text": "I look." },
            { "type": "tool_use", "id": "t1", "name": "Read",
              "input": { "file_path": "/repo/src/a.rs" } },
            { "type": "tool_use", "id": "t2", "name": "Bash",
              "input": { "command": "ls", "description": "List files" } },
        ] },
    });
    let began = |id: &str, what: &str, about: &str| ProgramNews::Began {
        id: id.to_owned(),
        what: what.to_owned(),
        about: about.to_owned(),
    };
    assert_eq!(
        read(&mut driver, &said),
        [
            ProgramNews::Said("I look.".to_owned()),
            began("t1", "Read src/a.rs", "Reading src/a.rs"),
            began("t2", "ls", "List files"),
        ]
    );
    let results = json!({
        "type": "user", "session_id": "s1",
        "message": { "content": [
            { "type": "tool_result", "tool_use_id": "t2", "content": "a", "is_error": true },
            { "type": "tool_result", "tool_use_id": "t1",
              "content": [{ "type": "text", "text": "b" }, { "type": "text", "text": "c" }] },
        ] },
    });
    let ended = |id: &str, output: &str, failed| ProgramNews::Ended {
        id: id.to_owned(),
        output: output.to_owned(),
        failed,
    };
    assert_eq!(
        read(&mut driver, &results),
        [ended("t2", "a", true), ended("t1", "b\nc", false)]
    );
    // What an agent of its own does belongs to that one.
    let below = json!({
        "type": "assistant", "session_id": "s1", "parent_tool_use_id": "t3",
        "message": { "content": [{ "type": "text", "text": "no" }] },
    });
    assert_eq!(read(&mut driver, &below), []);
}

#[test]
fn each_tool_is_put_in_a_few_words() {
    let driver = driver();
    for (tool, input, about) in [
        ("Edit", json!({ "file_path": "/repo/a" }), "Editing a"),
        (
            "NotebookEdit",
            json!({ "notebook_path": "/b" }),
            "Editing /b",
        ),
        ("Grep", json!({ "pattern": "x" }), "Looking for x"),
        (
            "WebFetch",
            json!({ "url": "https://a.dev" }),
            "Reading https://a.dev",
        ),
        ("WebSearch", json!({ "query": "q" }), "Searching for q"),
        (
            "Task",
            json!({ "description": "d" }),
            "Waiting for an agent: d",
        ),
        ("TodoWrite", json!({}), "Using TodoWrite"),
    ] {
        assert_eq!(driver.spelled(tool, &input).1, about);
    }
}

#[test]
fn it_is_done_once_every_message_was_answered() {
    let mut driver = driver();
    let first = told(&mut driver, "one");
    let second = told(&mut driver, "two");
    assert_ne!(first, second);
    let result = |answered: &str| {
        json!({
            "type": "result", "is_error": false, "session_id": "s", "result": "ok",
            "user_message_uuids": [answered],
            "usage": { "input_tokens": 1, "cache_read_input_tokens": 5, "output_tokens": 2 },
        })
    };
    let used = ProgramNews::Used {
        input: 6,
        output: 2,
    };
    let news = read(&mut driver, &result(&first));
    assert_eq!(news[1..], std::slice::from_ref(&used)[..]);
    let news = read(&mut driver, &result(&second));
    assert_eq!(news, [used, ProgramNews::Done(Some("ok".to_owned()))]);
}

#[test]
fn how_it_fails_is_said_in_its_words() {
    let failed = |line: &Value| driver().read(&line.to_string()).news.pop().unwrap();
    assert_eq!(
        failed(&json!({ "type": "result", "is_error": true, "errors": ["a", "b"] })),
        ProgramNews::Failed("a; b".to_owned())
    );
    assert_eq!(
        failed(&json!({ "type": "result", "is_error": true })),
        ProgramNews::Failed("Claude Code could not go on".to_owned())
    );
    let news = driver().read("oh no").news;
    assert!(matches!(&news[0], ProgramNews::Failed(why) if why.ends_with("oh no")));

    let mut driver = driver();
    let limit = json!({
        "type": "rate_limit_event",
        "rate_limit_info": { "status": "rejected", "resetsAt": 99 },
    });
    assert_eq!(read(&mut driver, &limit), []);
    let said = json!({
        "type": "assistant", "error": "rate_limit",
        "message": { "content": [{ "type": "text", "text": "limit" }] },
    });
    assert_eq!(read(&mut driver, &said), []);
    let over = json!({ "type": "result", "is_error": true, "result": "limit reached" });
    assert_eq!(
        read(&mut driver, &over),
        [ProgramNews::Limited {
            why: "limit reached".to_owned(),
            until: Some(99),
        }]
    );
}

#[test]
fn its_side_speaks_mcp() {
    let mut driver = driver();
    let mut ask = |method: &str| {
        let line = json!({ "id": 1, "method": method, "params": { "protocolVersion": "v" } });
        let step = driver.read_side(&line.to_string());
        serde_json::from_str::<Value>(&step.side[0]).unwrap()
    };
    assert_eq!(ask("initialize")["result"]["protocolVersion"], "v");
    assert_eq!(ask("tools/list")["result"]["tools"][0]["name"], TOOL);
    assert_eq!(ask("ping")["result"], json!({}));
    assert_eq!(ask("prompts/list")["error"]["code"], -32601);
    for quiet in ["{}", "no", r#"{"method": "notifications/initialized"}"#] {
        assert_eq!(driver.read_side(quiet), ProgramStep::default());
    }
}

#[test]
fn a_question_is_answered_once_with_yes_or_no() {
    let mut driver = driver();
    let input = json!({ "command": "rm a", "description": "Tidy" });
    let step = driver.read_side(&call("Bash", &input).to_string());
    let [ProgramNews::Asks(question)] = step.news.as_slice() else {
        panic!("{step:?}");
    };
    assert_eq!(question.wants, ProgramWants::Run("rm a".to_owned()));
    assert_eq!(question.reason.as_deref(), Some("Tidy"));
    let yes = driver.answer(&question.id, Ok(()));
    assert_eq!(
        decision(&yes),
        json!({ "behavior": "allow", "updatedInput": input })
    );
    assert_eq!(driver.answer(&question.id, Ok(())), ProgramStep::default());

    driver.read_side(&call("Bash", &input).to_string());
    let no = driver.answer(&question.id, Err("use pnpm".to_owned()));
    assert_eq!(
        decision(&no),
        json!({ "behavior": "deny", "message": "use pnpm" })
    );
}

#[test]
fn what_it_wants_beside_a_command_is_named() {
    let wants = |tool: &str, input: Value| {
        let step = driver().read_side(&call(tool, &input).to_string());
        match step.news.into_iter().next() {
            Some(ProgramNews::Asks(question)) => question.wants,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(
        wants("Write", json!({ "file_path": "/repo/a" })),
        ProgramWants::Edit(vec!["a".to_owned()])
    );
    assert_eq!(
        wants("mcp__db__query", json!({ "q": 1 })),
        ProgramWants::Use {
            tool: "mcp__db__query".to_owned(),
            input: r#"{"q":1}"#.to_owned(),
        }
    );
}

#[test]
fn it_cannot_ask_for_a_decision_and_can_take_a_question_back() {
    let mut driver = driver();
    let step = driver.read_side(&call("AskUserQuestion", &json!({})).to_string());
    assert_eq!(decision(&step)["behavior"], "deny");
    assert!(step.news.is_empty());

    driver.read_side(&call("Bash", &json!({ "command": "ls" })).to_string());
    let gone = json!({ "method": "notifications/cancelled", "params": { "requestId": 3 } });
    let step = driver.read_side(&gone.to_string());
    assert_eq!(step.news, [ProgramNews::Withdrew("3".to_owned())]);
    let step = driver.read_side(&gone.to_string());
    assert!(step.news.is_empty());
}
