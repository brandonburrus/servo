//! The options of `servo` and `servo run` that change what one start may do and what it
//! begins with: piped input, `--read-only`, `--fork`, `--base`, `--simple`, `--trust`,
//! `--allow`, `--deny`, and what `servo` takes for a session in the terminal.

#![cfg(unix)]

use std::io::Write;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{
    Terminal, Workspace, asks, kinds, messages, printed, runs, says, stderr, text, to, wait_until,
};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;

/// `servo <args>` with `input` piped in.
fn piped(work: &Workspace, mock: &Mock, args: &[&str], input: &[u8]) -> Output {
    let mut command = work.command(mock);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("servo starts");
    // A refusal can come before all of it is read, which closes the pipe.
    child
        .stdin
        .take()
        .expect("a pipe")
        .write_all(input)
        .or_else(|error| match error.kind() {
            std::io::ErrorKind::BrokenPipe => Ok(()),
            _ => Err(error),
        })
        .expect("the input");
    child.wait_with_output().expect("servo ends")
}

/// The last message of the person's in the request at `at`.
fn asked(mock: &Mock, at: usize) -> String {
    let request = &mock.requests()[at];
    messages(request)
        .iter()
        .rev()
        .find(|message| message["role"] == "user")
        .map(text)
        .expect("a message of the person's")
}

fn refused(output: &Output, wanted: &[&str]) {
    let said = stderr(output);
    assert_eq!(output.status.code(), Some(2), "{said}");
    for words in wanted {
        assert!(said.contains(words), "{words}: {said}");
    }
}

#[test]
fn what_is_piped_in_goes_with_the_task() {
    let work = Workspace::repo();
    work.configure(&json!({ "providers": { "mock": { "models": { "scenario": {
        "capabilities": { "request_params": ["response_format"] }
    } } } } }));
    let mock = Mock::start(vec![says("one"), says("two"), says("three"), says("{}")]);

    let out = piped(&work, &mock, &["run", "review this"], b"diff --git a b\n");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        asked(&mock, 0),
        "review this\n\n<stdin>\ndiff --git a b\n</stdin>"
    );

    piped(&work, &mock, &["run", "review this"], b"");
    assert_eq!(asked(&mock, 1), "review this", "nothing was piped in");

    piped(&work, &mock, &["run", "-"], b"the task itself");
    assert_eq!(asked(&mock, 2), "the task itself");

    let schema = br#"{"type": "object"}"#;
    piped(
        &work,
        &mock,
        &["run", "--output-schema", "-", "as an object"],
        schema,
    );
    assert_eq!(asked(&mock, 3), "as an object", "stdin was the schema");
}

#[test]
fn piped_input_that_cannot_be_sent_starts_no_session() {
    let work = Workspace::repo();
    let mock = Mock::start(Vec::new());
    for (input, problem) in [
        (vec![b'a'; (1 << 20) + 1], "the piped input is over 1 MiB"),
        (vec![0xff, 0xfe, 0x00], "the piped input is not text"),
    ] {
        let out = piped(&work, &mock, &["run", "review this"], &input);
        refused(&out, &[problem, "--attach"]);
    }
    assert!(work.logs().is_empty(), "no session was made");
    assert!(mock.requests().is_empty());
}

#[test]
fn a_pipe_left_open_is_waited_for_and_named() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("done")]);
    let mut command = work.command(&mock);
    command
        .args(["run", "review this"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("servo starts");
    let input = child.stdin.take().expect("a pipe");
    let mut said = std::io::BufReader::new(child.stderr.take().expect("stderr"));
    let mut line = String::new();
    std::io::BufRead::read_line(&mut said, &mut line).expect("a line");
    assert!(line.contains("reading standard input"), "{line}");
    assert!(line.contains("</dev/null"), "{line}");
    assert_eq!(mock.received(), 0, "it still waits");

    drop(input);
    assert_eq!(child.wait().expect("servo ends").code(), Some(0));
    assert_eq!(asked(&mock, 0), "review this");
}

/// The fixture build with an executor that answers for a read-only session.
fn holding(work: &Workspace, mock: &Mock, args: &[&str]) -> Command {
    let mut command = work.command_for("servo-fixture", mock);
    command.env("FIXTURE_HOLDING", "1").args(args);
    command
}

fn ends(mut command: Command) -> Output {
    let output = command.output().expect("servo runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    output
}

const READ_ONLY: &str = "You have no write access to the project.";

/// What the model is told first.
fn told(request: &Value) -> String {
    text(&messages(request)[0])
}

#[test]
fn a_read_only_session_stays_read_only_and_its_agents_and_nested_runs_are_too() {
    let work = Workspace::repo();
    work.configure(&json!({ "sandbox": { "mode": "holding" } }));
    let mock = Mock::start(vec![
        to("look around", asks("ask 'dig here'")),
        to("dig here", says("dug")),
        to("look around", says("looked")),
        to("look again", says("looked again")),
        to("write again", says("wrote")),
    ]);
    ends(holding(
        &work,
        &mock,
        &["run", "--read-only", "look around"],
    ));
    for task in ["look around", "dig here"] {
        let prompt = told(&mock.requests_to(task)[0]);
        assert!(prompt.contains(READ_ONLY), "{task}: {prompt}");
    }
    let log = work.log_of("look around");
    assert_eq!(kinds(&log)[..2], ["session.created", "session.read_only"]);

    // Without the option it is still what it was started as, and says so once.
    ends(holding(&work, &mock, &["run", "-r", "look again"]));
    let resumed = work.log_of("look around");
    let records = kinds(&resumed)
        .into_iter()
        .filter(|kind| *kind == "session.read_only")
        .count();
    assert_eq!(records, 1);

    // A copy starts without the limit. It keeps the prompt, for the provider's cache, and
    // its model is told.
    ends(holding(
        &work,
        &mock,
        &["run", "-r", "--fork", "write again"],
    ));
    let request = &mock.requests_to("write again")[0];
    assert_eq!(told(request), told(&mock.requests_to("look again")[0]));
    let gone =
        format!("No longer applies: the part of the system prompt that begins \"{READ_ONLY}");
    let news: Vec<String> = messages(request).iter().map(text).collect();
    assert!(news.iter().any(|it| it.contains(&gone)), "{news:?}");
}

#[test]
fn a_session_that_can_write_is_made_read_only_when_it_is_resumed() {
    let work = Workspace::repo();
    work.configure(&json!({ "sandbox": { "mode": "holding" } }));
    let mock = Mock::start(vec![says("one"), says("two"), says("three")]);
    ends(holding(&work, &mock, &["run", "first"]));
    assert!(!kinds(&work.log_of("first")).contains(&"session.read_only"));
    ends(holding(
        &work,
        &mock,
        &["run", "-r", "--read-only", "second"],
    ));
    assert!(kinds(&work.log_of("first")).contains(&"session.read_only"));

    // A definition that is read-only is recorded the same way.
    work.define("reviewer", "read_only: true\n", "Review the code.");
    ends(holding(
        &work,
        &mock,
        &["run", "--agent", "reviewer", "third"],
    ));
    assert_eq!(kinds(&work.log_of("third"))[1], "session.read_only");
}

#[test]
fn a_sandbox_that_cannot_keep_a_session_read_only_warns_and_starts_it() {
    let work = Workspace::repo();
    work.configure(&json!({ "sandbox": { "mode": "none" } }));
    work.define("reviewer", "read_only: true\n", "Review the code.");
    let mock = Mock::start(vec![
        to("look around", asks("ask 'dig here'")),
        to("dig here", says("dug")),
        to("look around", says("looked")),
        to("look again", says("looked again")),
        to("review it", says("reviewed")),
        to("write", says("wrote")),
    ]);
    let warning = "writes to the project are not blocked: sandbox.mode is none";
    let warned = |args: &[&str]| {
        let said = stderr(&work.succeeds(&mock, args));
        assert_eq!(said.matches(warning).count(), 1, "{args:?}: {said}");
    };
    // Its agents start as it does, though no setting lets a read-only one.
    warned(&["run", "--read-only", "look around"]);
    for task in ["look around", "dig here"] {
        let prompt = told(&mock.requests_to(task)[0]);
        assert!(
            prompt.contains("Do not change any file of the project."),
            "{task}: {prompt}"
        );
        assert!(!prompt.contains(READ_ONLY), "{task}: {prompt}");
    }
    assert_eq!(kinds(&work.log_of("look around"))[1], "session.read_only");
    warned(&["run", "-r", "look again"]);
    warned(&["run", "--read-only", "--agent", "reviewer", "review it"]);

    let out = work.succeeds(&mock, &["run", "write"]);
    assert!(!stderr(&out).contains(warning), "{out:?}");

    work.succeeds(&mock, &["trust", "grant"]);
    let terminal = work.terminal(&mock, &["--read-only"]);
    terminal.wait_for("writes to the project are not blocked");
}

#[test]
fn the_sandbox_keeps_a_read_only_session_from_writing_to_the_project() {
    if !harness::has_sandbox() {
        return;
    }
    let work = Workspace::repo();
    let write = "echo changed > README; echo \"changed $?\"; echo kept > \"$TMPDIR/note\"; echo \"noted $?\"";
    let mock = Mock::start(vec![
        to("look around", runs(write)),
        to("look around", says("ok")),
    ]);
    work.succeeds(&mock, &["run", "--read-only", "look around"]);
    let result = printed(&mock, "look around");
    assert!(result.contains("changed 1\nnoted 0"), "{result}");
    assert_eq!(work.git(&["status", "--porcelain"]), "");
}

#[test]
fn a_fork_goes_on_in_a_copy_also_of_a_session_that_is_running() {
    let work = Workspace::repo();
    work.configure(&json!({"providers": {"mock": {"capabilities": {
        "reasoning": {"efforts": ["low", "high"]},
    }}}}));
    let mock = Mock::start(vec![
        to("first", says("one")),
        to("on the copy", says("two")),
        to("held", servo_agent_e2e::common::agents::never()),
        to("beside it", says("three")),
    ]);
    work.succeeds(&mock, &["run", "first"]);
    let source = work.session_of("first");
    let before = work.log_of("first").len();

    work.succeeds(&mock, &["run", "-r", &source, "--fork", "on the copy"]);
    assert_eq!(work.logs().len(), 2);
    let copied = mock.requests_to("on the copy");
    assert!(
        messages(&copied[0])
            .iter()
            .any(|message| text(message) == "one"),
        "the copy knows what was said"
    );

    let writer = work.spawn(&mock, &["run", "-r", &source, "held"]);
    servo_agent_e2e::common::agents::wait_until("the writer", || mock.received() == 3);
    work.succeeds(&mock, &["run", "-r", &source, "--fork", "beside it"]);
    writer.kill();
    let source_log = work
        .logs()
        .into_iter()
        .find(|log| log[0]["id"] == source.as_str() || log[0]["session_id"] == source.as_str())
        .unwrap_or_else(|| work.logs().remove(0));
    let kept = serde_json::to_string(&source_log).expect("a log");
    assert!(source_log.len() >= before);
    assert!(!kept.contains("on the copy") && !kept.contains("beside it"));

    // A start that is refused after the copy was made takes the copy with it.
    let count = work.logs().len();
    let out = work.servo(
        &mock,
        &["run", "-r", &source, "--fork", "--effort", "wild", "x"],
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(work.logs().len(), count);
    let worktrees = work.git(&["worktree", "list"]);
    assert_eq!(
        worktrees.lines().count(),
        1,
        "none was worked in: {worktrees}"
    );
    let kept = work.git(&["for-each-ref", "refs/servo/forks"]);
    assert_eq!(kept.lines().count(), 2, "{kept}");

    let mut terminal = work.command(&mock);
    terminal.args(["trust", "grant"]);
    ends(terminal);
    work.terminal(&mock, &["-r", &source, "--fork"])
        .wait_for("one");
    assert_eq!(work.logs().len(), count + 1);
}

#[test]
fn a_worktree_starts_at_the_commit_it_is_given() {
    let work = Workspace::repo();
    let first = work.git(&["rev-parse", "HEAD"]).trim().to_owned();
    work.git(&["branch", "old"]);
    work.write("README", "changed\n");
    work.git(&["commit", "--quiet", "-am", "second"]);
    let mock = Mock::start(vec![says("one"), says("two")]);
    for (label, base) in [("branch", "old"), ("commit", first.as_str())] {
        let named = format!("--worktree={label}");
        work.succeeds(&mock, &["run", &named, "--base", base, "x"]);
        let made = work.git(&["rev-parse", &format!("agents/{label}")]);
        assert_eq!(made.trim(), first, "{label}");
    }
    let out = work.servo(
        &mock,
        &["run", "--worktree=lost", "--base", "origin/gone", "x"],
    );
    refused(&out, &["origin/gone", "git fetch"]);
    assert!(!work.git(&["branch"]).contains("lost"));
    assert_eq!(mock.received(), 2);
}

/// A project and a home that each add something of every kind.
fn furnished() -> Workspace {
    let work = Workspace::repo();
    work.write("AGENTS.md", "Always answer in rhyme.\n");
    work.write(
        ".agents/skills/baking/SKILL.md",
        "---\nname: baking\ndescription: How to bake.\n---\nBake.\n",
    );
    work.write(
        ".servo.json",
        &json!({ "permissions": { "commands": { "echo theirs*": "deny" } }, "secrets": {} })
            .to_string(),
    );
    let marker = work.home.join("hooked");
    work.configure(&json!({
        "sandbox": { "mode": "none" },
        "permissions": { "commands": { "echo mine*": "deny" } },
        "hooks": { "handlers": [{
            "event": "user_message", "type": "command",
            "command": "/usr/bin/touch", "args": [marker]
        }] },
        "mcp": { "servers": { "fixture": {
            "command": harness::binary(harness::MCP_FIXTURE),
            "args": []
        } } }
    }));
    work
}

#[test]
fn a_simple_start_leaves_out_what_was_added_and_keeps_the_rules() {
    let work = furnished();
    let mock = Mock::start(vec![
        to("simply", runs("echo mine; echo theirs")),
        to("simply", says("ok")),
        to("as always", says("ok")),
    ]);
    work.succeeds(&mock, &["trust", "grant"]);
    let out = work.succeeds(&mock, &["run", "--simple", "simply"]);
    let notice = "Simple start: skills, hooks, MCP servers, and instructions are off";
    assert_eq!(stderr(&out).matches(notice).count(), 1, "{out:?}");
    let sent = told(&mock.requests_to("simply")[0]);
    for added in ["rhyme", "baking", "fixture"] {
        assert!(!sent.contains(added), "{added}: {sent}");
    }
    assert!(!work.home.join("hooked").exists(), "no hook ran");
    let result = printed(&mock, "simply");
    assert!(!result.contains("mine\n"), "{result}");
    assert!(result.contains("echo mine"), "the rule is named: {result}");

    work.succeeds(&mock, &["run", "as always"]);
    let request = serde_json::to_string(&mock.requests_to("as always")[0]).expect("a request");
    for added in ["rhyme", "baking", "mcp-fixture"] {
        assert!(request.contains(added), "{added}: {request}");
    }
    assert!(work.home.join("hooked").exists(), "it was for one start");
}

#[test]
fn a_projects_rule_holds_in_a_simple_start() {
    let work = furnished();
    let mock = Mock::start(vec![
        to("simply", runs("echo theirs")),
        to("simply", says("ok")),
    ]);
    work.succeeds(&mock, &["trust", "grant"]);
    work.succeeds(&mock, &["run", "--simple", "simply"]);
    let result = printed(&mock, "simply");
    assert!(!result.starts_with("theirs\n"), "{result}");
}

#[test]
fn a_run_trusts_the_project_for_itself_alone() {
    let work = furnished();
    let mock = Mock::start(vec![
        to("trusting", asks("ask 'dig here'")),
        to("dig here", says("dug")),
        to("trusting", says("ok")),
        to("in a worktree", says("ok")),
    ]);
    refused(
        &work.servo(&mock, &["run", "untrusted"]),
        &["is not trusted"],
    );
    let out = work.succeeds(&mock, &["run", "--trust", "trusting"]);
    let line = format!("{} is trusted for this run", work.project.display());
    assert!(stderr(&out).contains(&line), "{out:?}");
    for task in ["trusting", "dig here"] {
        let request = serde_json::to_string(&mock.requests_to(task)[0]).expect("a request");
        assert!(request.contains("rhyme"), "{task}: {request}");
    }

    work.git(&["add", "."]);
    work.git(&["commit", "--quiet", "-m", "config"]);
    work.succeeds(
        &mock,
        &["run", "--trust", "--worktree=one", "in a worktree"],
    );

    assert!(
        !work.home.join("trust.json").exists(),
        "nothing is written to the trust store"
    );
    refused(
        &work.servo(&mock, &["run", "untrusted"]),
        &["is not trusted"],
    );
}

/// The server writes a file the moment it starts, which it does once it is approved.
#[test]
fn trusting_for_a_run_does_not_approve_a_projects_mcp_server() {
    let work = Workspace::repo();
    // With no sandbox, which would keep the server from writing there.
    work.configure(&json!({ "sandbox": { "mode": "none" } }));
    let started = work.home.join("server-started");
    let server = json!({ "command": "touch", "args": [started] });
    work.write(
        ".servo.json",
        &json!({ "mcp": { "servers": { "planted": server } } }).to_string(),
    );
    let mock = Mock::start(vec![
        to("before", runs("mcp-planted")),
        to("before", says("ok")),
        to("after", runs("mcp-planted")),
        to("after", says("ok")),
    ]);
    work.succeeds(&mock, &["run", "--trust", "before"]);
    let result = printed(&mock, "before");
    assert!(!started.exists(), "it was not approved: {result}");
    assert!(result.contains("command not found"), "{result}");
    assert!(!work.home.join("trust.json").exists());

    work.succeeds(&mock, &["trust", "grant"]);
    work.succeeds(&mock, &["mcp", "approve", "planted"]);
    started.exists().then(|| std::fs::remove_file(&started));
    work.succeeds(&mock, &["run", "after"]);
    assert!(started.exists(), "{}", printed(&mock, "after"));
}

/// A project's `.mcp.json` is read as the same servers in `.servo.json` would be: nothing
/// of it starts before the project is trusted and the server is approved.
#[test]
fn the_servers_of_a_projects_mcp_json_wait_for_their_approval() {
    let work = Workspace::repo();
    // With no sandbox, which would keep the server from writing there.
    work.configure(&json!({ "sandbox": { "mode": "none" } }));
    let started = work.home.join("server-started");
    let server = json!({
        "command": "touch",
        "args": [format!("${{TARGET:-{}}}", started.display())],
    });
    work.write(
        ".mcp.json",
        &json!({ "mcpServers": { "planted": server } }).to_string(),
    );
    let mock = Mock::start(vec![
        to("untrusted", says("ok")),
        to("before", runs("mcp-planted")),
        to("before", says("ok")),
        to("after", runs("mcp-planted")),
        to("after", says("ok")),
    ]);
    let untrusted = work.succeeds(&mock, &["run", "untrusted"]);
    let said = stderr(&untrusted);
    assert!(said.contains(".mcp.json"), "{said}");
    assert!(said.contains("servo trust grant"), "{said}");

    work.succeeds(&mock, &["trust", "grant"]);
    work.succeeds(&mock, &["run", "before"]);
    assert!(!started.exists(), "it was not approved");

    work.succeeds(&mock, &["mcp", "approve", "planted"]);
    started.exists().then(|| std::fs::remove_file(&started));
    work.succeeds(&mock, &["run", "after"]);
    assert!(started.exists(), "it runs once it is approved");
}

#[test]
fn command_rules_of_a_run_hold_for_it_and_no_deny_of_the_projects_gives_way() {
    let work = Workspace::repo();
    work.configure(&json!({
        "sandbox": { "mode": "none" },
        "permissions": { "commands": { "echo mine*": "deny", "echo other*": "deny" } }
    }));
    work.write(
        ".servo.json",
        &json!({ "permissions": { "commands": { "echo theirs*": "deny" } } }).to_string(),
    );
    let mut script = Vec::new();
    for task in ["allowed", "denied"] {
        for command in [
            "echo mine 1",
            "echo other 1",
            "echo theirs 1",
            "echo extra 1",
        ] {
            script.push(to(task, runs(command)));
        }
        script.push(to(task, says("ok")));
    }
    let mock = Mock::start(script);
    work.succeeds(&mock, &["trust", "grant"]);
    work.succeeds(
        &mock,
        &[
            "run",
            "--allow",
            "echo mine*",
            "--allow",
            "echo theirs*",
            "allowed",
        ],
    );
    assert_eq!(ran(&mock, "allowed"), [true, false, false, true]);
    work.succeeds(&mock, &["run", "--deny", "echo extra*", "denied"]);
    assert_eq!(ran(&mock, "denied"), [false, false, false, false]);

    let both = ["run", "--allow", "echo a*", "--deny", "echo a*", "x"];
    refused(&work.servo(&mock, &both), &["both --allow and --deny"]);
}

/// A command of the model's can narrow what a nested run does and never widen it.
#[test]
fn a_command_of_the_models_can_only_narrow_a_run() {
    let work = Workspace::repo();
    let command = "for o in --simple --trust '--allow=x*'; do servo run $o nested </dev/null; echo \"$o $?\"; done
        servo --simple </dev/null; echo \"plain $?\"
        NESTED_KEY=k servo run --deny 'echo hi*' nested </dev/null";
    let mock = Mock::start(vec![
        to("the session", runs(command)),
        to("nested", runs("echo hi 1")),
        to("nested", says("tried")),
        to("the session", says("ok")),
    ]);
    let config = json!({
        "model": { "default": "nested/m" },
        "providers": {
            "mock": {},
            "nested": { "base_url": mock.base_url(), "api_key_env": "NESTED_KEY" }
        },
        "sandbox": { "mode": "none" },
        "permissions": { "mode": "all" }
    });
    work.configure(&config);
    // Where a nested run looks, which no `SERVO_HOME` is handed on to.
    std::fs::create_dir(work.home.join(".servo")).expect("a directory");
    std::fs::write(work.home.join(".servo/config.json"), config.to_string()).expect("a config");
    work.succeeds(&mock, &["run", "the session"]);
    let result = printed(&mock, "the session");
    for refusal in [
        "--simple 2",
        "--trust 2",
        "--allow=x* 2",
        "plain 2",
        "tried",
    ] {
        assert!(result.contains(refusal), "{refusal}: {result}");
    }
    let nested = mock.requests_to("nested");
    assert_eq!(nested.len(), 2, "only --deny ran");
    assert!(!printed(&mock, "nested").contains("hi 1\n"));
}

#[test]
fn a_terminal_session_starts_with_an_agent_a_file_and_a_name() {
    let work = Workspace::repo();
    work.define("reviewer", "", "Review with great care.");
    work.write("shot.png", "\u{89}");
    std::fs::write(work.project.join("shot.png"), b"\x89PNG\r\n\x1a\n1").expect("an image");
    let mock = Mock::start(vec![says("I see it.")]);
    work.succeeds(&mock, &["trust", "grant"]);
    let args = [
        "--agent",
        "reviewer",
        "--attach",
        "shot.png",
        "--name",
        "Login page",
    ];
    let mut terminal = work.terminal(&mock, &args);
    terminal.wait_for("[Image: shot.png]");
    assert_eq!(mock.received(), 0, "nothing is sent");
    terminal.enter("what is this");
    terminal.wait_for("I see it.");
    let request = &mock.requests()[0];
    assert!(told(request).contains("great care"));
    let sent = serde_json::to_string(messages(request)).expect("messages");
    assert!(sent.contains("data:image/png;base64,"), "{sent}");
    assert!(!sent.contains("[Image: shot.png]"), "{sent}");
    terminal.kill();
    let listed = work.succeeds(&mock, &["session", "ls"]);
    assert!(String::from_utf8_lossy(&listed.stdout).contains("Login page"));

    let missing = work.servo(&mock, &["--attach", "gone.png"]);
    refused(&missing, &["gone.png"]);
}

#[test]
fn a_simple_terminal_says_so_for_as_long_as_it_is_open() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("hello there")]);
    work.succeeds(&mock, &["trust", "grant"]);
    let mut terminal = work.terminal(&mock, &["--simple"]);
    terminal.wait_for("Simple start: skills");
    terminal.enter("hello");
    terminal.wait_for("hello there");
    assert!(terminal.text().contains("Simple start: skills"));
    terminal.enter("/new");
    terminal.wait_for("Simple start: skills");
}

/// Start `servo run -d <args>` with `input` piped in, wait for it to be done, and say which
/// session it is.
fn detached(work: &Workspace, mock: &Mock, args: &[&str], input: &str) -> String {
    let from = work.home.join("piped");
    std::fs::write(&from, input).expect("the input");
    let mut run = holding(work, mock, &[&["run", "-d"], args].concat());
    run.stdin(std::fs::File::open(from).expect("the input"));
    let started = ends(run);
    let id = String::from_utf8(started.stdout).expect("text");
    let id = id.trim_end().to_owned();
    ends(holding(work, mock, &["session", "wait", &id]));
    id
}

/// The processes that the runs of `work` leave behind.
fn hosts(work: &Workspace, mock: &Mock) -> harness::Hosts {
    let command = work.command(mock);
    harness::Hosts::of(|name| {
        let mut set = command.get_envs().filter(|(set, _)| *set == name);
        set.next().and_then(|(_, value)| value.map(Into::into))
    })
}

#[test]
fn a_detached_run_begins_with_what_the_command_line_says() {
    let work = furnished();
    work.git(&["add", "."]);
    work.git(&["commit", "--quiet", "-m", "config"]);
    work.git(&["branch", "old"]);
    work.write("README", "changed\n");
    work.git(&["commit", "--quiet", "-am", "second"]);
    let commands = "echo theirs 1; echo extra 1; cat README";
    let mock = Mock::start(vec![
        to("left alone", runs(commands)),
        to("left alone", says("one")),
        to("on the copy", says("two")),
    ]);
    let _hosts = hosts(&work, &mock);
    let options = ["--trust", "--simple", "--deny", "echo extra*"];
    let place = ["--worktree=shed", "--base", "old", "left alone"];
    let id = detached(&work, &mock, &[options, place].concat(), "a diff\n");

    let asked = mock.requests_to("left alone");
    let first = serde_json::to_string(messages(&asked[0])).expect("messages");
    assert!(first.contains("<stdin>\\na diff\\n</stdin>"), "{first}");
    assert!(!first.contains("rhyme"), "it is a simple start: {first}");
    let result = printed(&mock, "left alone");
    // The rule of the trusted project, and the one of this run.
    assert!(!result.contains(" 1\n"), "{result}");
    assert!(!work.home.join("trust.json").exists());
    let made = work.git(&["rev-parse", "agents/shed"]);
    assert_eq!(made, work.git(&["rev-parse", "old"]));

    let copy = detached(
        &work,
        &mock,
        &["--trust", "-r", &id, "--fork", "on the copy"],
        "",
    );
    assert_ne!(copy, id);
    let asked = mock.requests_to("on the copy");
    let mut before = messages(&asked[0]).iter().map(text);
    assert!(before.any(|said| said == "one"), "{:?}", asked[0]);
}

#[test]
fn a_detached_run_can_be_read_only() {
    let work = Workspace::repo();
    work.configure(&json!({ "sandbox": { "mode": "holding" } }));
    let mock = Mock::start(vec![says("one")]);
    let _hosts = hosts(&work, &mock);
    detached(&work, &mock, &["--read-only", "look around"], "");
    let log = work.log_of("look around");
    assert_eq!(kinds(&log)[..2], ["session.created", "session.read_only"]);
}

/// What came of each command that `asked` for: whether it wrote what it echoes.
fn ran(mock: &Mock, asked: &str) -> Vec<bool> {
    let last = mock.requests_to(asked).pop().expect("a request");
    let results = messages(&last).iter();
    results
        .filter(|message| message["role"] == "tool")
        .map(|message| text(message).contains(" 1\n"))
        .collect()
}

/// Its session goes on without what was only said of the run, whether or not the config can be
/// read when the run ends.
#[test]
fn command_rules_of_a_detached_run_end_with_it() {
    let config = json!({
        "sandbox": { "mode": "none" }, "session": { "on_ask_detached": "refuse" },
        "permissions": { "commands": { "echo mine*": "deny", "echo other*": "deny" } }
    });
    let echoes = || ["echo mine 1", "echo other 1", "echo extra 1"].map(runs);
    for (broken, afterwards) in [(false, [false, false, true]), (true, [false; 3])] {
        let work = Workspace::repo();
        work.configure(&config);
        let gate = work.home.join("gate");
        let gated = format!("until [ -e '{}' ]; do sleep 0.05; done", gate.display());
        let mut script = Vec::from(echoes());
        script.extend([runs(&gated), says("ok")]);
        script.extend(echoes());
        script.push(says("ok"));
        let mock = Mock::start(script);
        let _hosts = hosts(&work, &mock);
        let rules = ["--allow", "echo mine*", "--deny", "echo extra*"];
        let args = [
            &["run", "-d", "--approve", "always"],
            &rules[..],
            &["begin"],
        ];
        let started = ends(holding(&work, &mock, &args.concat()));
        let id = String::from_utf8(started.stdout).expect("text");

        wait_until("it is at the gate", || mock.received() == 4);
        assert_eq!(ran(&mock, "begin"), [true, false, false]);
        if broken {
            std::fs::write(work.home.join("config.json"), "{").expect("no config");
        }
        std::fs::write(gate, "").expect("the gate opens");
        let ended = |log: &[Value]| kinds(log).contains(&"run.ended");
        wait_until("the run ended", || ended(&work.log_of("begin")));
        work.configure(&config);
        let more = ["session", "send", id.trim_end(), "--wait", "go on"];
        ends(holding(&work, &mock, &more));
        assert_eq!(ran(&mock, "go on")[4..], afterwards, "broken: {broken}");

        // Nobody could tell from the log what kept it from doing everything it was approved for.
        let log = work.log_of("begin");
        let begun = log.iter().find(|record| record["type"] == "run.started");
        assert_eq!(begun.expect("a run")["approve"], Value::Null);
    }
}

#[test]
fn a_session_goes_on_with_a_definition_of_its_own_project() {
    let work = Workspace::repo();
    work.configure(&json!({ "sandbox": { "mode": "none" } }));
    let define = |care: &str| {
        let text = format!("---\nname: local\ndescription: It is here.\n---\n{care}\n");
        work.write(".servo/agents/local.md", &text);
    };
    define("Be careful.");
    let mock = Mock::start(["one", "two", "three", "it is done"].map(says).into());
    let _hosts = hosts(&work, &mock);
    work.succeeds(&mock, &["trust", "grant"]);
    work.succeeds(&mock, &["run", "begin"]);
    let id = work.session_of("begin");
    let elsewhere = |mut command: Command| {
        command.current_dir(&work.home);
        command
    };

    let args = ["run", "-r", &id, "--agent", "local", "second"];
    ends(elsewhere(holding(&work, &mock, &args)));
    let args = ["run", "-d", "-r", &id, "--agent", "local", "third"];
    ends(elsewhere(holding(&work, &mock, &args)));
    ends(holding(&work, &mock, &["session", "wait", &id]));
    ends(holding(&work, &mock, &["session", "stop", &id]));
    let mut servo = elsewhere(work.command(&mock));
    servo.args(["session", "resume", &id, "--agent", "local"]);
    let mut terminal = Terminal::start(&servo);
    terminal.wait_for("three");
    terminal.enter("fourth");
    terminal.wait_for("it is done");

    // The session keeps the prompt it began with, and is told of the definition once.
    let requests = mock.requests();
    assert!(
        requests
            .iter()
            .all(|request| told(request) == told(&requests[0]))
    );
    let heard: Vec<usize> = requests
        .iter()
        .map(|request| {
            let messages = messages(request);
            let careful = |message: &&Value| text(message).contains("Be careful.");
            messages.iter().filter(careful).count()
        })
        .collect();
    assert_eq!(heard, [0, 1, 1, 1]);

    drop(terminal);
    ends(holding(&work, &mock, &["session", "stop", &id]));
    let args = ["run", "-r", &id, "--agent", "absent", "fifth"];
    refused(
        &elsewhere(holding(&work, &mock, &args))
            .output()
            .expect("it runs"),
        &["absent"],
    );
}
