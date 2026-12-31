//! Claude Code and Codex as agents: a real `servo` with a stand-in for each, which speaks the
//! protocol of the one that it is named after.

#![cfg(unix)]

use std::path::PathBuf;
use std::process::Command;

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{
    COMMIT, Terminal, UNTIL_DONE, Workspace, kinds, printed, runs, says, stderr, told, tool_result,
    wait_until,
};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

const CLAUDE: &str = "claude-code";
const CODEX: &str = "codex";

/// A repository whose user has both programs installed.
struct Desk {
    work: Workspace,
    bin: PathBuf,
}

impl Desk {
    fn new() -> Self {
        let work = Workspace::repo();
        let bin = work.home.parent().expect("a scratch").join("bin");
        std::fs::create_dir(&bin).expect("a folder");
        for name in ["claude", "codex"] {
            std::os::unix::fs::symlink(harness::binary(harness::STAND_IN), bin.join(name))
                .expect("a link");
        }
        let desk = Self { work, bin };
        let trusted = desk
            .command(&Mock::start(Vec::new()), &["trust", "grant"])
            .output();
        let trusted = trusted.expect("servo runs");
        assert!(trusted.status.success(), "{trusted:?}");
        desk
    }

    /// One whose user already let both work in the project, in a worktree or in its folder.
    fn allowed(place: &str) -> Self {
        let desk = Self::new();
        let programs: Vec<Value> = [CLAUDE, CODEX]
            .iter()
            .map(|name| json!({ "name": name, "place": place }))
            .collect();
        let projects = json!({ desk.work.project.display().to_string(): { "programs": programs } });
        let grants = json!({ "version": 1, "projects": projects });
        std::fs::write(desk.work.home.join("grants.json"), grants.to_string()).expect("grants");
        desk
    }

    /// What both say when they are asked who they are.
    fn setup(&self, setup: &Value) {
        std::fs::write(self.bin.join("stand-in.json"), setup.to_string()).expect("the setup");
    }

    fn command(&self, mock: &Mock, args: &[&str]) -> Command {
        let mut command = self.work.command(mock);
        let path = command.get_envs().find(|(name, _)| *name == "PATH");
        let path = path.and_then(|(_, path)| path).expect("a path").to_owned();
        let folders = std::iter::once(self.bin.clone()).chain(std::env::split_paths(&path));
        command
            .env("PATH", std::env::join_paths(folders).expect("a path"))
            .env("ANTHROPIC_API_KEY", "not-for-a-plan")
            .args(args);
        command
    }

    fn terminal(&self, mock: &Mock, args: &[&str]) -> Terminal {
        let terminal = Terminal::start(&self.command(mock, args));
        terminal.wait_for("Shift+Enter Newline");
        terminal
    }

    /// `servo run <args>`, which has to end well.
    fn run(&self, mock: &Mock, args: &[&str]) -> String {
        let mut command = self.command(mock, &["run"]);
        let output = command.args(args).output().expect("servo runs");
        assert!(mock.failures().is_empty(), "{:?}", mock.failures());
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned() + &stderr(&output)
    }

    /// What the programs were started with, without the times that they said who they are.
    fn calls(&self) -> Vec<Value> {
        let calls = std::fs::read_to_string(self.bin.join("calls.jsonl")).unwrap_or_default();
        let calls = calls
            .lines()
            .map(|call| serde_json::from_str(call).expect("a call"));
        let works = |call: &Value| {
            let first = call["args"][0].as_str();
            !matches!(first, Some("--version" | "auth" | "login"))
        };
        calls.filter(works).collect()
    }

    /// What `made` holds in each worktree that has it.
    fn made(&self) -> Vec<String> {
        let trees = std::fs::read_dir(self.work.home.join("worktrees/project/agents"));
        let trees = trees.into_iter().flatten();
        let made = trees.map(|tree| tree.expect("a worktree").path().join("made"));
        let mut made: Vec<String> = made
            .filter_map(|made| std::fs::read_to_string(made).ok())
            .collect();
        made.sort();
        made
    }

    fn ended(&self) -> Vec<Value> {
        let logs = self.work.logs().into_iter().flatten();
        logs.filter(|event| event["type"] == "agent.ended")
            .collect()
    }
}

/// Give a question the time that it stands before it takes an answer.
fn read_it() {
    std::thread::sleep(std::time::Duration::from_millis(600));
}

/// A reply that starts `program` with `task`.
fn starts(program: &str, task: &str) -> Reply {
    runs(&format!("agent start --agent {program} '{task}'"))
}

/// A session that has `program` do `task`, and hears its answer.
fn hands(program: &str, task: &str) -> Mock {
    Mock::start(vec![
        starts(program, task),
        says("It works."),
        says("Noted."),
    ])
}

/// All that the session of `mock` was told in the end, which has the answer of its agent.
fn answer(mock: &Mock) -> String {
    let requests = mock.requests();
    let request = requests.last().expect("a request");
    request["messages"].to_string()
}

#[test]
fn the_first_start_asks_the_user_and_so_does_what_the_program_asks() {
    for (program, title) in [(CLAUDE, "Claude Code"), (CODEX, "Codex")] {
        let desk = Desk::new();
        let task = format!("ask: touch made && {COMMIT} && echo touched");
        let mock = hands(program, &task);
        let mut screen = desk.terminal(&mock, &[]);

        screen.enter("Have it done");
        screen.wait_for(&format!("Use {title} as an agent?"));
        screen.wait_for("Servo's permissions and sandbox do not cover the rest.");
        assert!(desk.calls().is_empty(), "nothing works before the yes");
        read_it();
        screen.press("\r");
        screen.wait_for("touch made");
        screen.wait_for("Allow once");
        assert!(desk.made().is_empty(), "it waits for the user");
        read_it();
        screen.press("\u{19}\r");
        screen.wait_for("Noted.");

        assert!(answer(&mock).contains("ran: touched"), "{}", answer(&mock));
        assert_eq!(desk.made(), [""]);
        assert!(!desk.work.project.join("made").exists());
        let grants = std::fs::read_to_string(desk.work.home.join("grants.json"));
        assert!(grants.expect("the answer is kept").contains(program));
        let calls = desk.calls();
        let env = &calls[0]["env"];
        assert_eq!(env["SERVO_PROGRAM_AGENT"], program);
        assert!(env["ANTHROPIC_API_KEY"].is_null(), "{env}");
    }
}

#[test]
fn a_no_goes_back_with_its_reason() {
    for program in [CLAUDE, CODEX] {
        let desk = Desk::allowed("folder");
        let mock = hands(program, "ask: touch made");
        let mut screen = desk.terminal(&mock, &[]);

        screen.enter("Have it done");
        screen.wait_for("touch made");
        screen.wait_for("Allow once");
        // The second answer takes the reason.
        read_it();
        screen.press("\u{19}\u{1b}[B\r");
        screen.wait_for("Type a reason");
        screen.press("use pnpm");
        read_it();
        screen.press("\r");
        screen.wait_for("Noted.");

        let told = answer(&mock);
        assert!(
            told.contains("refused: ") && told.contains("use pnpm"),
            "{told}"
        );
        assert!(!desk.work.project.join("made").exists());
    }
}

#[test]
fn a_program_that_the_user_never_let_work_is_not_started_where_nobody_can_answer() {
    let desk = Desk::new();
    let mock = Mock::start(vec![starts(CLAUDE, "look"), says("It did not start.")]);

    desk.run(&mock, &["go"]);

    let refusal = tool_result(&mock.requests()[1]);
    assert!(refusal.contains("Claude Code"), "{refusal}");
    assert!(desk.calls().is_empty());
}

#[test]
fn its_answer_its_version_and_its_tokens_are_kept() {
    for (program, opens) in [(CLAUDE, "claude --resume "), (CODEX, "codex resume ")] {
        let desk = Desk::allowed("folder");
        let mock = Mock::start(vec![
            starts(program, "run: echo hello"),
            runs(&format!(
                "{UNTIL_DONE}; agent transcript 1; agent list; agent list --json"
            )),
            says("Noted."),
        ]);

        desk.run(&mock, &["go"]);

        let requests = mock.requests();
        let shown = tool_result(requests.last().expect("a request"));
        assert!(
            shown.contains("$ echo hello\n  exit=0 0.0s\n  hello"),
            "{shown}"
        );
        assert!(shown.contains("agent: ran: hello"), "{shown}");
        assert!(shown.contains("1000 tokens in, 50 out"), "{shown}");
        assert!(shown.contains(opens), "{shown}");
        assert!(shown.contains("plan"), "{shown}");
        let system = told(&requests[0], "system").join("\n");
        // The user let it work here before, and still the model hears of it only from them.
        assert!(!system.contains(program), "{system}");
        assert_eq!(desk.work.logs().len(), 1, "it has no session of Servo's");
        let ended = desk.ended();
        assert_eq!(ended[0]["state"], "finished", "{ended:?}");
    }
}

#[test]
fn a_message_reaches_it_while_it_works_and_after_a_restart() {
    for program in [CLAUDE, CODEX] {
        let desk = Desk::allowed("folder");
        let mock = Mock::start(vec![
            starts(program, "wait"),
            runs("until agent transcript 1 | grep -q 'I wait'; do sleep 0.05; done"),
            runs("agent send 1 'use pnpm'"),
            says("Told."),
            says("Noted."),
        ]);
        desk.run(&mock, &["go"]);
        assert!(
            answer(&mock).contains("then: use pnpm"),
            "{}",
            answer(&mock)
        );

        let session = desk.work.session_of("go");
        let mock = Mock::start(vec![
            runs("agent send 1 'go on'"),
            says("Told."),
            says("Noted."),
        ]);
        desk.run(&mock, &[&format!("-r={session}"), "more"]);
        assert!(answer(&mock).contains("did: go on"), "{}", answer(&mock));
        let calls = desk.calls();
        assert_eq!(calls.len(), 2, "each start has a process of its own");
    }
}

#[test]
fn stopping_it_ends_what_it_runs() {
    for program in [CLAUDE, CODEX] {
        let desk = Desk::allowed("folder");
        let task = "run: echo $$ > pid; sleep 300; touch late";
        let mock = Mock::start(vec![
            starts(program, task),
            runs("until [ -s pid ]; do sleep 0.05; done; agent stop 1"),
            says("Stopped."),
        ]);

        desk.run(&mock, &["go"]);

        let stopped = tool_result(&mock.requests()[2]);
        assert!(stopped.contains("agent 1 is stopped"), "{stopped}");
        let pid = std::fs::read_to_string(desk.work.project.join("pid")).expect("a pid");
        wait_until("the command to end", || !is_alive(pid.trim()));
    }
}

#[test]
fn how_it_fails_is_said_in_its_own_words() {
    for (program, title) in [(CLAUDE, "Claude Code"), (CODEX, "Codex")] {
        for (task, state, wanted) in [
            ("limit", "limited", "limit"),
            ("die", "failed", "the stand-in fell over"),
            ("garble", "failed", "what is this"),
        ] {
            let desk = Desk::allowed("folder");
            let mock = hands(program, task);
            desk.run(&mock, &["go"]);
            let ended = desk.ended();
            assert_eq!(ended[0]["state"], state, "{title}: {ended:?}");
            assert!(answer(&mock).contains(wanted), "{}", answer(&mock));
        }
        for (setup, wanted) in [
            (json!({ "signed_in": false }), "is not signed in"),
            (json!({ "version": "0.1.0" }), "0.1.0 is too old"),
        ] {
            let desk = Desk::allowed("folder");
            desk.setup(&setup);
            let mock = Mock::start(vec![starts(program, "look"), says("It did not start.")]);
            desk.run(&mock, &["go"]);
            let refusal = printed(&mock, "go");
            assert!(refusal.contains(&format!("{title} ")), "{refusal}");
            assert!(refusal.contains(wanted), "{refusal}");
            assert!(desk.calls().is_empty());
        }
    }
}

#[test]
fn what_nothing_could_hold_it_to_is_refused() {
    let desk = Desk::allowed("folder");
    let refused = [
        "--read-only",
        "--model mock/other",
        "--effort high",
        "--max-tokens 100",
    ];
    let mut replies: Vec<Reply> = refused
        .iter()
        .map(|option| runs(&format!("agent start --agent codex {option} 'look'")))
        .collect();
    replies.push(runs("name=codex; agent start --agent \"$name\" 'look'"));
    // A script has no say in what a program does outside the sandbox.
    replies.push(runs(
        "printf \"agent start --agent codex look\" > s.sh; sh s.sh",
    ));
    replies.push(says("None did."));
    let mock = Mock::start(replies);

    desk.run(&mock, &["go"]);

    for request in &mock.requests()[1..] {
        let refusal = tool_result(request);
        assert!(!refusal.starts_with("exit=0"), "{refusal}");
    }
    assert!(desk.calls().is_empty());
    assert!(!kinds(&desk.work.log_of("go")).contains(&"agent.queued"));
}

#[test]
fn both_work_at_once() {
    let desk = Desk::allowed("worktree");
    let mock = Mock::start(vec![
        runs(
            "agent start --agent claude-code 'run: echo one > made'; \
             agent start --agent codex 'run: echo two > made'; \
             while agent list | grep -Eq 'queued|running'; do sleep 0.05; done; agent list",
        ),
        says("Both work."),
        says("Noted."),
    ]);

    desk.run(&mock, &["go"]);

    let logs = desk.ended();
    let printed = tool_result(&mock.requests()[1]);
    assert_eq!(logs.len(), 2, "{printed}\n{logs:?}");
    assert_eq!(desk.made(), ["one\n", "two\n"]);
}

/// It would run with none of the rules of the session that the agent works for.
#[test]
fn it_cannot_start_a_run_of_servo() {
    let desk = Desk::allowed("folder");
    let mock = hands(CLAUDE, "run: servo run hello 2>&1");
    desk.run(&mock, &["go"]);
    assert!(answer(&mock).contains("not available"), "{}", answer(&mock));
}

#[test]
fn the_terminal_names_it_and_who_pays() {
    for (program, plan, opens) in [
        (CLAUDE, "Claude plan", "claude --resume "),
        (CODEX, "ChatGPT plan", "codex resume "),
    ] {
        let desk = Desk::allowed("folder");
        let mock = Mock::start(vec![
            starts(program, "wait"),
            says("It works."),
            runs("agent send 1 'go on'"),
            says("Told."),
            says("Noted."),
        ]);
        let mut screen = desk.terminal(&mock, &[]);

        screen.enter("Have it done");
        screen.wait_for(&format!("Waiting for @{program}"));
        screen.enter("Go on");
        screen.wait_for("Noted.");
        screen.wait_for(plan);
        screen.enter("/agents");
        screen.wait_for("Finished");
        screen.wait_for(opens);
    }
}

/// `/handoff` writes the message, and a program gets it as its task.
#[test]
fn a_handoff_reaches_it_as_its_task() {
    for program in [CLAUDE, CODEX] {
        let desk = Desk::allowed("folder");
        let mock = Mock::start(vec![
            says("The plan has two pages."),
            says("Build the refund page"),
            says("Noted."),
        ]);
        let mut screen = desk.terminal(&mock, &[]);

        screen.enter("Plan the shop");
        screen.wait_for("The plan has two pages.");
        screen.enter(&format!("/handoff @{program} the refund page"));
        screen.wait_for("Build the refund page");
        screen.wait_for(&format!("@{program}"));
        read_it();
        screen.press("\r");
        screen.wait_for("Noted.");
        assert!(mock.failures().is_empty(), "{:?}", mock.failures());
        assert_eq!(desk.calls().len(), 1);
    }
}

/// The real program of whoever runs this, with their settings and on their plan. It has to be
/// installed, signed in, and set to ask before it writes. `SERVO_REAL_ENV` names variables to
/// hand on, separated by commas.
fn real_program(program: &str, title: &str, replies: Vec<Reply>) -> (Workspace, Mock) {
    let work = Workspace::repo();
    let mock = Mock::start(replies);
    let names = std::env::var("SERVO_REAL_ENV").unwrap_or_default();
    let names: Vec<&str> = names.split(',').filter(|name| !name.is_empty()).collect();
    let mut trust = work.command(&mock);
    let trusted = trust.args(["trust", "grant"]).status().expect("servo runs");
    assert!(trusted.success());
    let mut command = work.command(&mock);
    for name in ["HOME", "PATH"].iter().chain(&names) {
        command.env(name, std::env::var_os(name).expect("it is set"));
    }
    let names = json!(names);
    command.args([
        "-c",
        &format!("experimental.agents.programs.{program}.env={names}"),
    ]);
    let mut screen = Terminal::start(&command);
    screen.wait_for("Shift+Enter Newline");

    screen.enter("Have it done");
    screen.wait_for(&format!("Use {title} as an agent?"));
    read_it();
    screen.press("\u{1b}[B\r");
    screen.wait_for("Allow once");
    assert!(!work.project.join("made").exists(), "it waits for the user");
    read_it();
    screen.press("\u{19}\r");
    screen.wait_for("Noted.");
    assert!(work.project.join("made").exists());
    (work, mock)
}

/// What a real program is told, which one that only pretends to have a model finds too.
fn only(command: &str) -> String {
    format!("Run this command and nothing else, then answer with its output alone: RUN<{command}>")
}

fn real_program_asks_and_answers(program: &str, title: &str) {
    let task = only("touch made && echo ready");
    let replies = vec![starts(program, &task), says("It works."), says("Noted.")];
    let (_, mock) = real_program(program, title, replies);
    assert!(answer(&mock).contains("ready"), "{}", answer(&mock));
}

fn stopping_a_real_program_ends_what_it_runs(program: &str, title: &str) {
    let task = only("touch made; echo $$ | tee pid; sleep 300; touch late");
    let replies = vec![
        starts(program, &task),
        runs("until [ -s pid ]; do sleep 0.05; done; agent stop 1"),
        says("Noted."),
    ];
    let (work, _mock) = real_program(program, title, replies);
    let pid = std::fs::read_to_string(work.project.join("pid")).expect("a pid");
    wait_until("the command to end", || !is_alive(pid.trim()));
}

fn is_alive(pid: &str) -> bool {
    let alive = Command::new("kill").args(["-0", pid]).output();
    alive.expect("kill runs").status.success()
}

#[test]
#[ignore = "runs the real Claude Code of whoever runs it, on their plan"]
fn the_real_claude_code_asks_and_answers() {
    real_program_asks_and_answers(CLAUDE, "Claude Code");
}

#[test]
#[ignore = "runs the real Codex of whoever runs it, on their plan"]
fn the_real_codex_asks_and_answers() {
    real_program_asks_and_answers(CODEX, "Codex");
}

#[test]
#[ignore = "runs the real Claude Code of whoever runs it, on their plan"]
fn stopping_the_real_claude_code_ends_what_it_runs() {
    stopping_a_real_program_ends_what_it_runs(CLAUDE, "Claude Code");
}

#[test]
#[ignore = "runs the real Codex of whoever runs it, on their plan"]
fn stopping_the_real_codex_ends_what_it_runs() {
    stopping_a_real_program_ends_what_it_runs(CODEX, "Codex");
}

// Temporary: finds out why the second start is refused on GitHub.
#[test]
fn both_work_at_once_0() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_1() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_2() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_3() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_4() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_5() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_6() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_7() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_8() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_9() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_10() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_11() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_12() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_13() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_14() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_15() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_16() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_17() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_18() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_19() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_20() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_21() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_22() {
    both_work_at_once();
}
#[test]
fn both_work_at_once_23() {
    both_work_at_once();
}
