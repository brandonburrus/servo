//! Read-only agents through the real binary: what the sandbox keeps one from
//! writing, that no approval gives it back, who else is held to it, and what a Servo
//! command or an MCP tool does for one.

#![cfg(unix)]

use std::path::Path;

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{
    Workspace, asks, listed, messages, offers, printed, runs, says, stderr, text, to, tool_result,
};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// Starts read-only where nothing enforces it too, which is everywhere but macOS. What
/// a test of a Servo command sees is the same either way.
fn allowing_unenforced() -> Value {
    json!({ "allow_unenforced_read_only": true })
}

/// A session that runs `command` and ends.
fn session(command: &str) -> Vec<Reply> {
    vec![
        to("the session", asks(command)),
        to("the session", says("done")),
    ]
}

/// The same without waiting in the command, for a mode in which waiting would need the
/// owner. How many turns the answers take depends on when they arrive.
fn started(command: &str) -> Vec<Reply> {
    let mut script = vec![to("the session", runs(command))];
    script.extend((0..3).map(|_| to("the session", says("noted"))));
    script
}

#[test]
fn a_read_only_agent_writes_to_its_temporary_directory_and_not_to_the_project() {
    if !harness::has_sandbox() {
        return;
    }
    let workspace = Workspace::repo();
    let command = "echo changed > README; echo \"changed $?\"
        echo new > planted; echo \"planted $?\"
        rm README; echo \"removed $?\"
        echo kept > \"$TMPDIR/note\"; echo \"noted $?\"; command cat \"$TMPDIR/note\" README";
    let mut script = session("ask --read-only 'look around'; agent list; agent list --json");
    script.extend([
        to("look around", runs(command)),
        to("look around", says("ok")),
    ]);
    let mock = Mock::start(script);
    workspace.succeeds(&mock, &["run", "the session"]);

    let result = printed(&mock, "look around");
    for line in ["changed 1", "planted 1", "removed 1", "noted 0"] {
        assert!(result.contains(&format!("{line}\n")), "{line}: {result}");
    }
    assert!(result.ends_with("kept\nhello\n"), "{result}");
    assert_eq!(workspace.git(&["status", "--porcelain"]), "");

    let prompt = text(&messages(&mock.requests_to("look around")[0])[0]);
    assert!(
        prompt.contains("You have no write access to the project."),
        "{prompt}"
    );
    let list = printed(&mock, "the session");
    assert!(list.contains("\tread-only\n"), "{list}");
    let agent = &listed(&list)[0];
    assert_eq!(agent["read_only"], true);
    assert_eq!(agent["enforced"], true);
}

/// A linked worktree keeps its history in the main checkout, outside the directory the
/// agent works in, so that has to be closed as well.
#[test]
fn a_read_only_agent_in_a_linked_worktree_cannot_write_the_history_it_shares() {
    if !harness::has_sandbox() {
        return;
    }
    for (option, writes) in [("", true), ("--read-only", false)] {
        let workspace = Workspace::repo();
        let linked = workspace.project.with_file_name("linked");
        workspace.git(&["worktree", "add", "--quiet", "--detach", "../linked"]);
        let mut script = session(&format!("ask {option} 'look around'"));
        script.extend([
            to(
                "look around",
                runs(
                    "echo new > planted && echo file written
                    git update-ref refs/heads/moved HEAD && echo ref moved
                    echo text | git hash-object -w --stdin && echo object written",
                ),
            ),
            to("look around", says("ok")),
        ]);
        let mock = Mock::start(script);
        let output = workspace
            .command(&mock)
            .current_dir(&linked)
            .args(["run", "the session"])
            .output()
            .expect("servo runs");
        assert_eq!(output.status.code(), Some(0), "{output:?}");

        let result = printed(&mock, "look around");
        for done in ["file written", "ref moved", "object written"] {
            assert_eq!(result.contains(done), writes, "{done}: {result}");
        }
        let branches = workspace.git(&["branch", "--list", "moved"]);
        assert_eq!(!branches.is_empty(), writes, "{branches}");
    }
}

/// The policy does allow what it is asked about outside the project, so a refusal
/// inside it is the agent's own.
#[test]
fn no_approval_gives_a_read_only_agent_the_project_back() {
    if !harness::has_sandbox() {
        return;
    }
    let roots: [fn(&Workspace) -> Vec<String>; 2] = [
        |workspace| {
            ["project", "outside"]
                .map(|name| path(workspace, name))
                .to_vec()
        },
        |_| vec!["/".to_owned()],
    ];
    for roots in roots {
        let workspace = Workspace::repo_in(Path::new(env!("CARGO_TARGET_TMPDIR")));
        let outside = path(&workspace, "outside");
        std::fs::create_dir(&outside).expect("a directory");
        workspace.configure(&json!({
            "permissions": { "approval": { "headless": "always", "roots": roots(&workspace) } }
        }));
        let mut script = session("ask --read-only 'look around'");
        script.extend([
            to("look around", runs("echo new > planted && echo planted")),
            to(
                "look around",
                runs(&format!("echo new > {outside}/note && echo noted")),
            ),
            to("look around", says("ok")),
        ]);
        let mock = Mock::start(script);
        workspace.succeeds(&mock, &["run", "the session"]);

        let requests = mock.requests_to("look around");
        let refused = tool_result(&requests[1]);
        assert!(
            refused.contains("Not rerun: refused by policy."),
            "{refused}"
        );
        assert!(!workspace.project.join("planted").exists(), "{refused}");
        let granted = tool_result(&requests[2]);
        assert!(
            granted.contains("a second time with write access to"),
            "{granted}"
        );
        assert!(granted.ends_with("noted\n"), "{granted}");
    }
}

/// `name` beside the project.
fn path(workspace: &Workspace, name: &str) -> String {
    let base = workspace.project.parent().expect("the scratch directory");
    base.join(name).display().to_string()
}

#[test]
fn what_a_read_only_agent_starts_cannot_write_either() {
    if !harness::has_sandbox() {
        return;
    }
    let workspace = Workspace::repo();
    workspace.define("isolated", "worktree: true\n", "Work apart.");
    let mut script = session("ask --read-only 'look around'; agent list --all --json");
    script.extend([
        to(
            "look around",
            asks(
                "ask 'dig deeper'
                agent start --worktree 'dig apart'; echo \"option $?\"
                agent start --agent isolated 'dig apart'; echo \"definition $?\"",
            ),
        ),
        to("look around", says("ok")),
        to(
            "dig deeper",
            runs("echo new > planted; echo \"planted $?\""),
        ),
        to("dig deeper", says("dug")),
    ]);
    let mock = Mock::start(script);
    workspace.succeeds(&mock, &["run", "the session"]);

    let deeper = printed(&mock, "dig deeper");
    assert!(deeper.contains("planted 1\n"), "{deeper}");
    assert!(!workspace.project.join("planted").exists());

    let result = printed(&mock, "look around");
    let refusal = "agent: a read-only agent cannot have a worktree\n";
    for asked in ["option", "definition"] {
        assert!(
            result.contains(&format!("{refusal}{asked} 2\n")),
            "{asked}: {result}"
        );
    }
    assert!(mock.requests_to("dig apart").is_empty());
    assert_eq!(
        workspace.git(&["branch", "--format=%(refname:short)"]),
        "main\n"
    );

    let list = printed(&mock, "the session");
    let held: Vec<(Value, Value, Value)> = listed(&list)
        .into_iter()
        .map(|agent| {
            (
                agent["id"].clone(),
                agent["read_only"].clone(),
                agent["enforced"].clone(),
            )
        })
        .collect();
    assert_eq!(
        held,
        ["1", "1.1"].map(|id| (json!(id), json!(true), json!(true))),
        "{list}"
    );
}

/// `job` runs outside the sandbox, and what it starts must not.
#[test]
fn a_job_of_a_read_only_agent_cannot_write_to_the_project() {
    if !harness::has_sandbox() {
        return;
    }
    let workspace = Workspace::repo();
    let mut script = session("ask --read-only 'look around'");
    script.extend([
        to(
            "look around",
            runs(
                "job start -- sh -c 'echo new > planted; echo \"planted $?\"'
                until job list | grep -q exited; do sleep 0.05; done
                job logs 1",
            ),
        ),
        to("look around", says("ok")),
    ]);
    let mock = Mock::start(script);
    workspace.succeeds(&mock, &["run", "the session"]);

    let result = printed(&mock, "look around");
    // A shell may end with any code but this one.
    assert!(
        result.contains("planted ") && !result.contains("planted 0"),
        "{result}"
    );
    assert!(!workspace.project.join("planted").exists(), "{result}");
}

#[test]
fn a_run_that_follows_a_read_only_definition_is_held_to_it_whole() {
    if !harness::has_sandbox() {
        return;
    }
    let workspace = Workspace::repo();
    workspace.define("reader", "read_only: true\n", "Only read.");
    workspace.configure(&json!({
        "permissions": { "approval": { "roots": [path(&workspace, "")] } }
    }));
    let mut script = session(
        "echo new > planted; echo \"planted $?\"
        ask 'dig deeper'; agent list --json",
    );
    script.extend([
        to("dig deeper", runs("echo new > deeper; echo \"deeper $?\"")),
        to("dig deeper", says("dug")),
    ]);
    let mock = Mock::start(script);
    let args = [
        "run",
        "--approve",
        "always",
        "--agent",
        "reader",
        "the session",
    ];
    workspace.succeeds(&mock, &args);

    let result = printed(&mock, "the session");
    assert!(result.contains("planted 1\n"), "{result}");
    assert_eq!(listed(&result)[0]["read_only"], true, "{result}");
    let deeper = printed(&mock, "dig deeper");
    assert!(deeper.contains("deeper 1\n"), "{deeper}");
    assert_eq!(workspace.git(&["status", "--porcelain"]), "");
    let prompt = text(&messages(&mock.requests()[0])[0]);
    assert!(
        prompt.contains("You have no write access to the project."),
        "{prompt}"
    );
}

#[test]
fn a_run_that_follows_a_read_only_definition_cannot_be_given_a_worktree() {
    let workspace = Workspace::repo();
    workspace.define("reader", "read_only: true\n", "Only read.");
    workspace.configure(&json!({ "agents": allowing_unenforced() }));
    let mock = Mock::start(Vec::new());
    let args = [
        "run",
        "--agent",
        "reader",
        "--worktree=apart",
        "the session",
    ];
    let output = workspace.servo(&mock, &args);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        stderr(&output).contains("a read-only agent cannot have a worktree"),
        "{output:?}"
    );
    assert_eq!(
        workspace.git(&["branch", "--format=%(refname:short)"]),
        "main\n"
    );
    assert!(mock.requests().is_empty());
}

#[test]
fn a_read_only_agent_is_refused_where_nothing_can_enforce_it() {
    let workspace = Workspace::new();
    workspace.define("reader", "read_only: true\n", "Only read.");
    let mock = Mock::start(session(
        "agent start --read-only 'look around'; echo \"option $?\"
        ask --agent reader 'look around'; echo \"definition $?\"
        agent list",
    ));
    workspace.succeeds(&mock, &["-c", "sandbox.mode=none", "run", "the session"]);

    let result = printed(&mock, "the session");
    let refusal = "agent: sandbox.mode is none, which cannot keep an agent from writing to the \
                   project";
    for asked in ["option", "definition"] {
        let line = format!("{asked} 2\n");
        let before = result.split(&line).next().expect("what came before");
        assert!(result.contains(&line), "{asked}: {result}");
        assert!(before.contains(refusal), "{asked}: {result}");
    }
    assert!(result.ends_with("no agents\n"), "{result}");
    assert_eq!(mock.requests().len(), 2);
}

#[test]
fn an_agent_nothing_holds_to_read_only_is_told_so_and_listed_so() {
    let workspace = Workspace::new();
    workspace.configure(&json!({ "agents": allowing_unenforced() }));
    let mut script = session(
        "ask --read-only 'look around'
        ask 'change things'
        agent list --all; job list; agent list --all --json",
    );
    script.extend([
        to("look around", asks("ask 'dig deeper'; agent list")),
        to("look around", says("ok")),
        to("dig deeper", says("dug")),
        to("change things", says("changed")),
    ]);
    let mock = Mock::start(script);
    workspace.succeeds(&mock, &["-c", "sandbox.mode=none", "run", "the session"]);

    for (task, asked) in [
        ("look around", true),
        ("dig deeper", true),
        ("change things", false),
    ] {
        let prompt = text(&messages(&mock.requests_to(task)[0])[0]);
        assert_eq!(
            prompt.contains("Do not change any file of the project."),
            asked,
            "{task}: {prompt}"
        );
        assert!(!prompt.contains("You have no write access"), "{prompt}");
    }
    let mark = "\tread-only (not enforced)";
    let inside = printed(&mock, "look around");
    assert_eq!(inside.matches(mark).count(), 1, "{inside}");
    let list = printed(&mock, "the session");
    let marked: Vec<&str> = list
        .lines()
        .filter(|line| line.contains(mark))
        .filter_map(|line| line.split('\t').next())
        .collect();
    assert_eq!(marked, ["1", "1.1", "1"], "in both lists: {list}");
    let enforced: Vec<(Value, Value)> = listed(&list)
        .into_iter()
        .map(|agent| (agent["read_only"].clone(), agent["enforced"].clone()))
        .collect();
    let (held, free) = ((json!(true), json!(false)), (json!(false), json!(true)));
    assert_eq!(enforced, [held.clone(), held, free], "{list}");
}

/// `hello` is a plugin's command that says nothing about read-only, and `fixture-ext`
/// is a program, which the session's own sandbox holds to it.
#[test]
fn a_command_that_does_not_honor_read_only_is_not_offered() {
    let workspace = Workspace::new();
    workspace.configure(&json!({ "agents": allowing_unenforced() }));
    let mut script = session("ask --read-only 'look around'; ask 'change things'");
    for task in ["look around", "change things"] {
        script.extend([
            to(task, runs("hello you; echo \"code $?\"")),
            to(task, says("ok")),
        ]);
    }
    let mock = Mock::start(script);
    let output = workspace
        .command_for("servo-fixture", &mock)
        .args(["run", "the session"])
        .output()
        .expect("servo-fixture runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");

    for (task, offered) in [("look around", false), ("change things", true)] {
        let request = &mock.requests_to(task)[0];
        assert_eq!(offers(request, "hello"), offered, "{task}");
        for name in ["agent", "context", "job", "fixture-ext"] {
            assert!(offers(request, name), "{task}: {name}");
        }
        let result = printed(&mock, task);
        assert_eq!(result.contains("hello, you\n"), offered, "{task}: {result}");
        assert_eq!(result.contains("code 0\n"), offered, "{task}: {result}");
    }
}

/// A copy keeps its parent's prompt byte for byte, so it still reads about a command it
/// may not use.
#[test]
fn a_read_only_copy_is_refused_the_commands_its_prompt_still_lists() {
    let workspace = Workspace::new();
    workspace.configure(&json!({ "agents": allowing_unenforced() }));
    // The copy was told what the session was, so its replies have to be found first.
    let mut script = vec![
        to("look around", runs("hello you; echo \"code $?\"")),
        to("look around", says("ok")),
    ];
    script.extend(session("ask --fork --read-only 'look around'"));
    let mock = Mock::start(script);
    let output = workspace
        .command_for("servo-fixture", &mock)
        .args(["run", "the session"])
        .output()
        .expect("servo-fixture runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");

    assert!(offers(&mock.requests_to("look around")[0], "hello"));
    let result = printed(&mock, "look around");
    let refusal =
        "hello: refused, because this session has no write access to the project\ncode 2\n";
    assert!(result.ends_with(refusal), "{result}");
}

/// The tools of the fixture server, what each is tagged with, and why a read-only agent
/// may not call it.
fn tagged() -> [(&'static str, Value, Option<&'static str>); 5] {
    [
        (
            "pid",
            json!(null),
            Some("has no readOnlyHint tag, so it may change things"),
        ),
        ("cwd", json!({ "readOnlyHint": true }), None),
        (
            "structured",
            json!({ "readOnlyHint": false }),
            Some("is tagged readOnlyHint: false"),
        ),
        (
            "image",
            json!({ "destructiveHint": true }),
            Some("is tagged destructiveHint: true"),
        ),
        (
            "grow",
            json!({ "readOnlyHint": true, "destructiveHint": true }),
            Some("is tagged destructiveHint: true"),
        ),
    ]
}

/// A workspace whose user has the fixture server, which tags its tools as `tags.json`
/// in the project says.
fn with_tools(tags: &Value) -> Workspace {
    with_tools_under(&json!({}), tags)
}

/// The same, with the user's `permissions`.
fn with_tools_under(permissions: &Value, tags: &Value) -> Workspace {
    let workspace = Workspace::new();
    workspace.write("tags.json", &tags.to_string());
    workspace.configure(&json!({
        "agents": allowing_unenforced(),
        "permissions": permissions,
        "mcp": { "servers": { "fixture": {
            "command": harness::binary(harness::MCP_FIXTURE),
            "env": { "FIXTURE_TAGS": workspace.project.join("tags.json") }
        } } }
    }));
    workspace
}

#[test]
fn a_read_only_agent_may_call_only_the_tools_tagged_as_reading() {
    let tools = tagged();
    let tags: serde_json::Map<String, Value> = tools
        .iter()
        .filter(|(_, tags, _)| !tags.is_null())
        .map(|(tool, tags, _)| ((*tool).to_owned(), tags.clone()))
        .collect();
    let workspace = with_tools(&Value::Object(tags));
    let names = tools.each_ref().map(|(tool, ..)| *tool).join(" ");
    let command = format!(
        "for tool in {names}; do mcp-fixture $tool; echo \"$tool: $?\"; done
        mcp-fixture; echo \"list: $?\"
        mcp-fixture structured --help; echo \"help: $?\""
    );
    let mut script = session("ask --read-only 'look around'; ask 'change things'");
    for task in ["look around", "change things"] {
        script.extend([to(task, runs(&command)), to(task, says("ok"))]);
    }
    let mock = Mock::start(script);
    workspace.succeeds(&mock, &["run", "--permissions", "all", "the session"]);

    let held = printed(&mock, "look around");
    let free = printed(&mock, "change things");
    let line_of = |list: &str, tool: &str| {
        list.lines()
            .find(|line| line.starts_with(&format!("{tool} ")))
            .unwrap_or_else(|| panic!("{tool} is not listed: {list}"))
            .to_owned()
    };
    for (tool, _, refusal) in tools {
        let code = if refusal.is_some() { 2 } else { 0 };
        assert!(
            held.contains(&format!("{tool}: {code}\n")),
            "{tool}: {held}"
        );
        if let Some(why) = refusal {
            let said = format!("error: {tool} is refused in this read-only session: it {why}\n");
            assert!(held.contains(&said), "{tool}: {held}");
        }
        assert_eq!(
            line_of(&held, tool).contains("[refused]"),
            refusal.is_some(),
            "{tool}: {held}"
        );
        assert!(free.contains(&format!("{tool}: 0\n")), "{tool}: {free}");
    }
    assert!(!free.contains("refused"), "{free}");
    for result in [&held, &free] {
        assert!(result.contains("list: 0\n"), "{result}");
        assert!(result.contains("help: 0\n"), "{result}");
    }
}

/// The server says nothing when a tag changes, so what counts is what it answers when
/// the tool is called.
#[test]
fn a_tag_that_changes_while_a_read_only_agent_works_counts_from_then_on() {
    let reads = json!({ "readOnlyHint": true });
    let workspace = with_tools(&json!({ "cwd": reads }));
    let changed = json!({ "cwd": { "destructiveHint": true }, "pid": reads });
    let calls = |when: &str| {
        format!(
            "mcp-fixture cwd; echo \"{when} cwd $?\"
            mcp-fixture pid; echo \"{when} pid $?\""
        )
    };
    let mut script = session(&format!(
        "agent start --read-only 'look around'
        until agent transcript 1 | grep -q 'before pid [0-9]'; do sleep 0.05; done
        echo '{changed}' > tags.json; touch changed
        until agent list | grep -q finished; do sleep 0.05; done"
    ));
    script.extend([
        to("look around", runs(&calls("before"))),
        to(
            "look around",
            runs(&format!(
                "until [ -e changed ]; do sleep 0.05; done
                {}",
                calls("after")
            )),
        ),
        to("look around", says("ok")),
    ]);
    let mock = Mock::start(script);
    workspace.succeeds(&mock, &["run", "the session"]);

    let requests = mock.requests_to("look around");
    let (before, after) = (tool_result(&requests[1]), tool_result(&requests[2]));
    for line in ["before cwd 0", "before pid 2"] {
        assert!(before.contains(&format!("{line}\n")), "{line}: {before}");
    }
    for line in ["after cwd 2", "after pid 0"] {
        assert!(after.contains(&format!("{line}\n")), "{line}: {after}");
    }
}

/// Every call is a line of its own, because `manual` asks about a loop whose words are
/// only known when it runs.
fn each(tools: &[&str]) -> String {
    let calls = tools.iter().map(|tool| {
        let name = tool.split(' ').next().unwrap_or(tool);
        format!("mcp-fixture {tool}; echo \"{name}: $?\"\n")
    });
    calls.collect()
}

/// The owner makes up for a tag the server leaves out, and for none that it sets. An
/// entry written to stop questions about a whole server is not that.
#[test]
fn an_untagged_tool_is_opened_to_a_read_only_agent_by_an_entry_that_names_it() {
    let tags = json!({
        "cwd": { "readOnlyHint": true },
        "structured": { "readOnlyHint": false },
        "image": { "destructiveHint": true },
    });
    for mode in ["all", "manual"] {
        let permissions = json!({ "mode": mode, "commands": {
            "agent": "allow",
            "sh": "allow",
            "mcp-*": "allow",
            "mcp-fixture pid": "allow",
            "mcp-fixture structured": "allow",
            "mcp-fixture image": "allow",
        } });
        let workspace = with_tools_under(&permissions, &tags);
        workspace.write("calls.sh", &each(&["pid", "fail"]));
        let tools = ["pid", "cwd", "structured", "image", "echo --text hi"];
        let mut script = started("agent start --read-only 'look around'");
        script.extend([
            to("look around", runs(&each(&tools))),
            to("look around", runs("sh calls.sh; mcp-fixture")),
            to("look around", says("ok")),
        ]);
        let mock = Mock::start(script);
        workspace.succeeds(&mock, &["run", "the session"]);

        let requests = mock.requests_to("look around");
        let (called, scripted) = (tool_result(&requests[1]), tool_result(&requests[2]));
        for line in ["pid: 0", "cwd: 0", "structured: 2", "image: 2", "echo: 2"] {
            assert!(
                called.contains(&format!("{line}\n")),
                "{mode}, {line}: {called}"
            );
        }
        let hint = "hint: the user can allow it with \"mcp-fixture echo\": \"allow\" in \
                    permissions.commands\n";
        assert!(called.contains(hint), "{mode}: {called}");
        // A script is held to the same, where no line shows the call.
        for line in ["pid: 0", "fail: 2"] {
            assert!(
                scripted.contains(&format!("{line}\n")),
                "{mode}, {line}: {scripted}"
            );
        }
        for (tool, marked) in [
            ("pid", false),
            ("cwd", false),
            ("structured", true),
            ("echo", true),
        ] {
            let line = scripted
                .lines()
                .find(|line| line.starts_with(&format!("{tool} ")))
                .unwrap_or_else(|| panic!("{tool} is not listed: {scripted}"));
            assert_eq!(line.contains("[refused]"), marked, "{mode}: {line}");
        }
    }
}

/// Nobody is asked about a call that a yes would not let through, so what the agent
/// reads is the tool's own refusal and not that nobody could answer.
#[test]
fn an_untagged_tool_nobody_named_is_refused_in_manual_without_a_question() {
    let permissions = json!({ "mode": "manual", "commands": { "agent": "allow" } });
    let workspace = with_tools_under(&permissions, &json!({}));
    let mut script = started("agent start --read-only 'look around'\nagent start 'change things'");
    for task in ["look around", "change things"] {
        script.extend([to(task, runs(&each(&["pid"]))), to(task, says("ok"))]);
    }
    let mock = Mock::start(script);
    workspace.succeeds(&mock, &["run", "the session"]);

    let asked = |task: &str| {
        workspace
            .log_of(task)
            .iter()
            .filter(|event| event["type"] == "permission.requested")
            .count()
    };
    let held = printed(&mock, "look around");
    assert!(held.contains("pid: 2\n"), "{held}");
    assert!(held.contains("\"mcp-fixture pid\": \"allow\""), "{held}");
    assert_eq!(asked("look around"), 0);
    // An agent that may write is asked about it, as it was.
    let free = printed(&mock, "change things");
    assert!(free.contains("needs the user's permission"), "{free}");
    assert_eq!(asked("change things"), 1);
}
