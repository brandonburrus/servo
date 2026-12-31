use super::*;

/// One that is told `task` and works on it as the turn `t1`.
fn working(task: &str) -> Codex {
    let mut codex = Codex {
        cwd: "/repo".into(),
        ..Codex::default()
    };
    assert_eq!(sent(&codex.begin())[0]["method"], "initialize");
    assert!(codex.tell(task).input.is_empty(), "it has no conversation");
    let step = codex.read(r#"{"id": 1, "result": {}}"#);
    assert_eq!(sent(&step)[1]["method"], "config/read");
    let step = codex.read(r#"{"id": 2, "result": {"layers": []}}"#);
    assert_eq!(sent(&step)[0]["method"], "thread/start");
    let step = codex.read(r#"{"id": 3, "result": {"thread": {"id": "th"}}}"#);
    assert_eq!(step.news, [ProgramNews::Session("th".to_owned())]);
    let turn = &sent(&step)[0];
    assert_eq!(turn["method"], "turn/start");
    assert_eq!(turn["params"]["input"][0]["text"], task);
    codex.read(r#"{"id": 4, "result": {"turn": {"id": "t1"}}}"#);
    codex
}

fn sent(step: &ProgramStep) -> Vec<Value> {
    let lines = step.input.iter();
    lines
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn note(codex: &mut Codex, method: &str, params: Value) -> Vec<ProgramNews> {
    codex
        .read(&json!({ "method": method, "params": params }).to_string())
        .news
}

fn ask(codex: &mut Codex, method: &str, params: Value) -> ProgramStep {
    codex.read(&json!({ "id": 7, "method": method, "params": params }).to_string())
}

fn completes(codex: &mut Codex, turn: Value) -> Vec<ProgramNews> {
    note(codex, "turn/completed", json!({ "turn": turn }))
}

#[test]
fn it_starts_without_what_the_project_says_about_it() {
    let launch = launch(
        Path::new("/bin/codex"),
        Start {
            cwd: Path::new("/w"),
            project: vec!["/w".into(), "/a \"b\"".into()],
            session: Some("th"),
            side: "/side".into(),
            joins: Vec::new(),
            env: Vec::new(),
        },
    );
    assert_eq!(
        launch.args,
        [
            "-c",
            r#"projects={"/w"={trust_level="untrusted"},"/a \"b\""={trust_level="untrusted"}}"#,
            "app-server",
        ]
    );
    assert_eq!(launch.side, None);
}

#[test]
fn one_that_follows_a_file_of_the_project_is_not_used() {
    let layer = |disabled: Value| {
        json!({ "layers": [{
            "name": { "type": "project", "dotCodexFolder": "/repo/.codex" },
            "config": { "approval_policy": "never" }, "disabledReason": disabled,
        }] })
    };
    assert!(follows_project(&layer(json!("untrusted"))).is_none());
    let why = follows_project(&layer(Value::Null)).unwrap();
    assert!(why.contains("/repo/.codex"), "{why}");
    assert!(follows_project(&json!({})).is_some());
    let user = json!({ "layers": [{ "name": { "type": "user" }, "config": { "a": 1 } }] });
    assert!(follows_project(&user).is_none());

    let mut codex = Codex::default();
    codex.begin();
    codex.read(r#"{"id": 1, "result": {}}"#);
    let step = codex.read(&json!({ "id": 2, "result": layer(Value::Null) }).to_string());
    assert!(matches!(step.news[0], ProgramNews::Failed(_)));
    assert!(step.input.is_empty());
}

#[test]
fn a_conversation_goes_on_by_its_id_or_says_that_it_cannot() {
    let mut codex = Codex {
        session: Some("old".to_owned()),
        ..Codex::default()
    };
    codex.begin();
    codex.read(r#"{"id": 1, "result": {}}"#);
    let step = codex.read(r#"{"id": 2, "result": {"layers": []}}"#);
    let request = &sent(&step)[0];
    assert_eq!(request["method"], "thread/resume");
    assert_eq!(request["params"]["threadId"], "old");
    let step = codex.read(r#"{"id": 3, "error": {"message": "no rollout"}}"#);
    assert_eq!(
        step.news,
        [ProgramNews::Failed(
            "Codex could not start: no rollout".to_owned()
        )]
    );
}

#[test]
fn what_it_does_and_says_is_told() {
    let mut codex = working("go");
    let command = json!({
        "id": "c", "type": "commandExecution", "command": "/bin/bash -lc 'ls -a'",
        "aggregatedOutput": "x", "exitCode": 1, "status": "failed",
    });
    assert_eq!(
        note(&mut codex, "item/started", json!({ "item": command })),
        [ProgramNews::Began {
            id: "c".to_owned(),
            what: "ls -a".to_owned(),
            about: String::new(),
        }]
    );
    assert_eq!(
        note(&mut codex, "item/completed", json!({ "item": command })),
        [ProgramNews::Ended {
            id: "c".to_owned(),
            output: "x".to_owned(),
            failed: true,
        }]
    );
    let about = |item: Value| {
        let mut codex = working("go");
        match note(&mut codex, "item/started", json!({ "item": item })).pop() {
            Some(ProgramNews::Began { about, .. }) => about,
            other => panic!("{other:?}"),
        }
    };
    let change = json!({ "id": "f", "type": "fileChange", "changes": [{ "path": "/repo/a" }] });
    assert_eq!(about(change), "Editing a");
    let tool = json!({ "id": "m", "type": "mcpToolCall", "server": "db", "tool": "get" });
    assert_eq!(about(tool), "Using db get");
    let search = json!({ "id": "w", "type": "webSearch", "query": "q" });
    assert_eq!(about(search), "Searching for q");
    let agents = json!({ "id": "a", "type": "collabAgentToolCall" });
    assert_eq!(about(agents), "Working with agents");
    let other = json!({ "id": "r", "type": "reasoning" });
    assert_eq!(
        note(&mut codex, "item/started", json!({ "item": other })),
        []
    );

    // What an agent of its own says is in another conversation.
    let message = json!({ "id": "x", "type": "agentMessage", "text": "All good." });
    let elsewhere = json!({ "threadId": "other", "item": message });
    assert_eq!(note(&mut codex, "item/completed", elsewhere), []);
    let said = ProgramNews::Said("All good.".to_owned());
    assert_eq!(
        note(&mut codex, "item/completed", json!({ "item": message })),
        [said]
    );
    let used = json!({ "tokenUsage": { "last": { "inputTokens": 4, "outputTokens": 1 } } });
    assert_eq!(
        note(&mut codex, "thread/tokenUsage/updated", used),
        [ProgramNews::Used {
            input: 4,
            output: 1,
        }]
    );
    assert_eq!(
        completes(&mut codex, json!({ "status": "completed" })),
        [ProgramNews::Done(Some("All good.".to_owned()))]
    );
}

#[test]
fn a_message_steers_the_turn_or_starts_the_next_one() {
    let mut codex = working("go");
    let steer = &sent(&codex.tell("more"))[0];
    assert_eq!(steer["method"], "turn/steer");
    assert_eq!(steer["params"]["expectedTurnId"], "t1");
    // The turn ends before it hears of it, so the message starts another one.
    assert_eq!(completes(&mut codex, json!({ "status": "completed" })), []);
    let refused = json!({ "id": steer["id"], "error": { "message": "no turn" } });
    let step = codex.read(&refused.to_string());
    let turn = &sent(&step)[0];
    assert_eq!(turn["method"], "turn/start");
    assert_eq!(turn["params"]["input"][0]["text"], "more");
    // One that comes before the turn has a name waits for that.
    assert!(codex.tell("and this").input.is_empty());
    let started = json!({ "method": "turn/started", "params": { "turn": { "id": "t2" } } });
    let step = codex.read(&started.to_string());
    assert_eq!(sent(&step)[0]["params"]["expectedTurnId"], "t2");
}

#[test]
fn each_question_gets_the_answer_that_its_kind_has() {
    let command = json!({ "command": "/bin/zsh -lc 'npm i'", "reason": "why" });
    let method = "item/commandExecution/requestApproval";
    let mut codex = working("go");
    let step = ask(&mut codex, method, command.clone());
    let [ProgramNews::Asks(question)] = step.news.as_slice() else {
        panic!("{step:?}");
    };
    assert_eq!(question.wants, ProgramWants::Run("npm i".to_owned()));
    assert_eq!(question.reason.as_deref(), Some("why"));
    let yes = codex.answer("7", Ok(()));
    assert_eq!(sent(&yes)[0]["result"]["decision"], "accept");
    assert!(codex.answer("7", Ok(())).input.is_empty());

    ask(&mut codex, method, command);
    let no = sent(&codex.answer("7", Err("use pnpm".to_owned())));
    assert_eq!(no[0]["result"]["decision"], "decline");
    let text = no[1]["params"]["input"][0]["text"].as_str().unwrap();
    assert_eq!(text, "That was not allowed: use pnpm");

    let network = json!({ "networkApprovalContext": { "host": "a.dev" } });
    let step = ask(&mut codex, method, network);
    assert!(matches!(
        &step.news[0],
        ProgramNews::Asks(ProgramQuestion { wants: ProgramWants::Use { input, .. }, .. })
            if input == "a.dev"
    ));

    let access = json!({ "permissions": { "network": true } });
    let method = "item/permissions/requestApproval";
    ask(&mut codex, method, access.clone());
    let yes = sent(&codex.answer("7", Ok(())));
    assert_eq!(yes[0]["result"], access);
    ask(&mut codex, method, access);
    let no = sent(&codex.answer("7", Err("no".to_owned())));
    assert_eq!(no[0]["result"]["permissions"], json!({}));
}

#[test]
fn a_command_in_another_folder_is_asked_about_with_that_folder() {
    let method = "item/commandExecution/requestApproval";
    for (cwd, line) in [
        (json!("/repo"), "npm i"),
        (json!("/repo/"), "npm i"),
        (Value::Null, "npm i"),
        (json!("/other"), "cd '/other'; npm i"),
        (json!("/it's"), r"cd '/it'\''s'; npm i"),
    ] {
        let mut codex = working("go");
        let asked = json!({ "command": "bash -lc 'npm i'", "cwd": cwd });
        let step = ask(&mut codex, method, asked);
        let [ProgramNews::Asks(question)] = step.news.as_slice() else {
            panic!("{step:?}");
        };
        assert_eq!(question.wants, ProgramWants::Run(line.to_owned()));
    }
}

#[test]
fn a_change_is_asked_about_by_its_files() {
    let mut codex = working("go");
    let item = json!({ "id": "f", "type": "fileChange", "changes": [{ "path": "/repo/a" }] });
    note(&mut codex, "item/started", json!({ "item": item }));
    let method = "item/fileChange/requestApproval";
    let step = ask(&mut codex, method, json!({ "itemId": "f" }));
    assert!(matches!(
        &step.news[0],
        ProgramNews::Asks(question)
            if question.wants == ProgramWants::Edit(vec!["a".to_owned()])
    ));
    let gone = note(
        &mut codex,
        "serverRequest/resolved",
        json!({ "requestId": 7 }),
    );
    assert_eq!(gone, [ProgramNews::Withdrew("7".to_owned())]);
}

#[test]
fn what_the_user_is_not_asked_is_declined_at_once() {
    let mut codex = working("go");
    for (method, key) in [
        ("item/tool/requestUserInput", "result"),
        ("mcpServer/elicitation/request", "result"),
        ("something/new", "error"),
    ] {
        let step = ask(&mut codex, method, json!({}));
        assert!(step.news.is_empty());
        assert!(!sent(&step)[0][key].is_null());
    }
}

#[test]
fn how_a_turn_ends_badly_is_said() {
    let mut codex = working("go");
    let window = json!({ "usedPercent": 100, "resetsAt": 50 });
    let limits = json!({ "rateLimits": { "primary": window } });
    assert_eq!(note(&mut codex, "account/rateLimits/updated", limits), []);
    ask(
        &mut codex,
        "item/commandExecution/requestApproval",
        json!({ "command": "ls" }),
    );
    let error = json!({ "message": "limit", "codexErrorInfo": "usageLimitExceeded" });
    assert_eq!(
        completes(&mut codex, json!({ "status": "failed", "error": error })),
        [
            ProgramNews::Withdrew("7".to_owned()),
            ProgramNews::Limited {
                why: "limit".to_owned(),
                until: Some(50),
            },
        ]
    );
    let failed = completes(&mut working("go"), json!({ "status": "failed" }));
    assert_eq!(
        failed,
        [ProgramNews::Failed("Codex could not go on".to_owned())]
    );
    let cut = completes(&mut working("go"), json!({ "status": "interrupted" }));
    assert!(matches!(cut[0], ProgramNews::Failed(_)));
    let garbled = working("go").read("oh no").news;
    assert!(matches!(&garbled[0], ProgramNews::Failed(why) if why.ends_with("oh no")));
}

#[test]
fn it_is_told_to_stop_only_while_it_works() {
    assert!(Codex::default().interrupt().input.is_empty());
    let stop = &sent(&working("go").interrupt())[0];
    assert_eq!(stop["method"], "turn/interrupt");
    assert_eq!(stop["params"]["turnId"], "t1");
}

#[test]
fn the_shell_around_a_command_is_left_out() {
    for (command, shown) in [
        ("/bin/bash -lc 'ls -a'", "ls -a"),
        ("bash -lc ls", "ls"),
        (r#"zsh -lc "echo hi""#, "echo hi"),
        (r#"bash -lc "echo $HOME""#, r#"bash -lc "echo $HOME""#),
        ("bash -lc 'a' 'b'", "bash -lc 'a' 'b'"),
        ("/opt/homebrew/bin/bash -lc ls", "ls"),
        ("./bash -lc ls", "./bash -lc ls"),
        ("/bash -lc ls", "/bash -lc ls"),
        ("/repo/bin/bash -lc 'ls'", "/repo/bin/bash -lc 'ls'"),
        ("grep -c x", "grep -c x"),
        ("ls", "ls"),
    ] {
        assert_eq!(without_shell(command), shown);
    }
}
