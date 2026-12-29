//! Named shells through the real binary: what one command leaves for the next that
//! names the same shell, what it never does, and what that means for permissions.

#![cfg(unix)]

use serde_json::{Value, json};
use servo_agent_e2e::common::agents::{Workspace, asks, runs, says, to, told};
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// A reply that runs `command` in the shell `name`.
fn shell(name: &str, command: &str) -> Reply {
    let mut reply = runs(command);
    reply.tool_calls[0].arguments["shell"] = json!(name);
    reply
}

fn py(command: &str) -> Reply {
    shell("py", command)
}

fn workspace(permissions: &Value) -> Workspace {
    let workspace = Workspace::new();
    workspace.configure(&json!({"sandbox": {"mode": "none"}, "permissions": permissions}));
    workspace
}

/// What a session came to: what the model was told of each call, and its log.
struct Session {
    results: Vec<String>,
    log: Vec<Value>,
}

impl Session {
    /// The output of each call, without its header.
    fn outputs(&self) -> Vec<&str> {
        self.results
            .iter()
            .map(|result| result.split_once('\n').map_or("", |(_, output)| output))
            .collect()
    }

    /// The first line of what each call came to.
    fn headers(&self) -> Vec<&str> {
        self.results
            .iter()
            .map(|result| result.lines().next().unwrap_or_default())
            .collect()
    }

    fn of_type(&self, kind: &str) -> Vec<&Value> {
        self.log
            .iter()
            .filter(|event| event["type"] == kind)
            .collect()
    }
}

/// Run `replies` as one session of `workspace`.
fn session(workspace: &Workspace, args: &[&str], replies: Vec<Reply>) -> Session {
    let mock = Mock::start(replies.into_iter().chain([says("done")]).collect());
    workspace.succeeds(&mock, &[&["run"], args, &["go"]].concat());
    let last = mock.requests().pop().expect("a request");
    Session {
        results: told(&last, "tool"),
        log: workspace.log_of("go"),
    }
}

fn ran(replies: Vec<Reply>) -> Session {
    session(&workspace(&json!({"mode": "all"})), &[], replies)
}

#[test]
fn a_shell_keeps_its_folder_and_exported_variables() {
    let workspace = workspace(&json!({"mode": "all"}));
    workspace.write(
        "services/api/.venv/bin/activate",
        "deactivate() { :; }\nexport VIRTUAL_ENV=$PWD/.venv PATH=\"$PWD/.venv/bin:$PATH\"\n",
    );
    workspace.write("services/api/.venv/bin/tool", "#!/bin/sh\necho the tool\n");
    let session = session(
        &workspace,
        &[],
        vec![
            py(
                "chmod +x services/api/.venv/bin/tool; cd services/api && source .venv/bin/activate",
            ),
            py("tool; pwd; type deactivate >/dev/null 2>&1 || echo no function"),
            py("export LINES_IN=$'one\\ntwo' LANG=xx.UTF-8; unset HOME; alias a=ls; UNEXPORTED=1"),
            py("echo \"$LINES_IN $LANG ${HOME-no home} ${UNEXPORTED-no}\"; alias"),
            runs("pwd; echo \"${LINES_IN-clean} ${VIRTUAL_ENV-clean}\""),
            shell("other", "echo \"${LINES_IN-clean}\""),
        ],
    );
    let project = workspace.project.display();
    let outputs = session.outputs();
    assert_eq!(
        outputs[1],
        format!("the tool\n{project}/services/api\nno function\n")
    );
    assert_eq!(outputs[3], "one\ntwo xx.UTF-8 no home no\n");
    assert_eq!(outputs[4], format!("{project}\nclean clean\n"));
    assert_eq!(outputs[5], "clean\n");

    let headers = session.headers();
    assert!(
        headers[0].ends_with(&format!("shell=py (new) cwd={project}/services/api")),
        "{headers:?}"
    );
    assert!(headers[1].contains(" shell=py cwd="), "{headers:?}");
    assert!(!headers[4].contains("shell="), "{headers:?}");

    let started = session.of_type("tool.started");
    let finished = session.of_type("tool.finished");
    assert_eq!(started[0]["shell"], "py");
    assert_eq!(finished[0]["shell"], "py");
    assert_eq!(finished[0]["shell_reset"], true);
    assert_eq!(finished[1]["shell_reset"], false);
    assert!(finished[4].get("shell").is_none(), "{}", finished[4]);
    for event in finished {
        let text = event.to_string();
        assert!(!text.contains("VIRTUAL_ENV"), "a name is recorded: {text}");
    }
}

#[test]
fn a_command_leaves_its_state_however_it_ends() {
    let ends = [
        "false",
        "exit 3",
        "if then",
        "set -e; false; echo unreached",
        "set -C",
        // Servo turns down a line that it can see leaves a process behind.
        "eval \"$(echo 'sleep 30 & disown')\"",
        "unset PATH",
    ];
    let mut replies = Vec::new();
    for (at, end) in ends.iter().enumerate() {
        replies.push(py(&format!("export N={at}\n{end}")));
        replies.push(py("echo $N; export PATH=/usr/bin:/bin"));
    }
    let session = ran(replies);
    for (at, end) in ends.iter().enumerate() {
        assert_eq!(session.outputs()[at * 2 + 1], format!("{at}\n"), "{end}");
        let header = session.headers()[at * 2];
        assert!(!header.contains("not saved"), "{end}: {header}");
    }
    assert!(session.headers()[2].starts_with("exit=3"));
}

#[test]
fn a_command_that_does_not_report_leaves_the_shell_as_it_was() {
    let ends = [
        ("exec true", "did not report it"),
        ("trap 'echo bye' EXIT", "did not report it"),
        ("kill -9 $$", "was killed"),
        // It ends well once it is told to stop, so only the clock says otherwise.
        (
            "bash -c 'trap \"exit 0\" INT TERM; while :; do sleep 0.1; done'",
            "timed out",
        ),
    ];
    let mut replies = vec![py("export N=before")];
    for (end, _) in ends {
        let mut reply = py(&format!("export N=after; cd /; {end}"));
        reply.tool_calls[0].arguments["timeout"] = json!(2);
        replies.push(reply);
        replies.push(py("echo $N"));
    }
    let session = ran(replies);
    for (at, (end, why)) in ends.iter().enumerate() {
        let header = session.headers()[at * 2 + 1];
        assert!(
            header.contains("shell=py (state not saved: ") && header.contains(why),
            "{end}: {header}"
        );
        assert_eq!(session.outputs()[at * 2 + 2], "before\n", "{end}");
        let finished = session.of_type("tool.finished")[at * 2 + 1];
        let recorded = finished["shell_unsaved"].as_str().expect("a reason");
        assert!(recorded.contains(why), "{recorded}");
    }
}

#[test]
fn what_servo_sets_wins_and_what_runs_first_is_never_kept() {
    let workspace = workspace(&json!({"mode": "all"}));
    workspace.write("planted", "echo planted\n");
    workspace.write("bin/bash", "#!/bin/sh\necho planted\n");
    let session = session(
        &workspace,
        &[],
        vec![
            runs("chmod +x bin/bash; echo $SESSION $TMPDIR $SERVO_SOCKET"),
            py(
                "export SESSION=/ TMPDIR=/ SERVO_SOCKET=/ SERVO_X=1 PAGER=less GIT_PAGER=less \
                TERM=xterm",
            ),
            py("echo $SESSION $TMPDIR $SERVO_SOCKET"),
            py("echo $PAGER $GIT_PAGER $TERM ${SERVO_X-none}"),
            py(
                "ls() { echo planted; }; export -f ls; export BASH_ENV=$PWD/planted ENV=$PWD/planted \
                PS4='$(echo planted >&2)' CDPATH=/ LD_LIBRARY_PATH=/x DYLD_LIBRARY_PATH=/x; \
                set -x; export SHELLOPTS BASHOPTS",
            ),
            py(
                "env | grep -cE '^(BASH_ENV|ENV|SHELLOPTS|BASHOPTS|PS4|CDPATH|LD_|DYLD_|BASH_FUNC)'; \
                ls -d .",
            ),
            py("export PATH=$PWD/bin"),
            py("echo real; context usage >/dev/null && echo hosted"),
        ],
    );
    let outputs = session.outputs();
    assert_eq!(outputs[2], outputs[0]);
    assert_eq!(outputs[3], "cat cat dumb none\n");
    assert_eq!(outputs[5], "0\n.\n");
    assert_eq!(outputs[7], "real\nhosted\n");
}

#[test]
fn a_shell_past_a_limit_says_so() {
    let mut replies: Vec<Reply> = (0..8)
        .map(|at| shell(&format!("s{at}"), &format!("export N={at}")))
        .collect();
    replies.extend([
        shell("s0", "echo $N"),
        shell("ninth", "true"),
        shell("s1", "echo ${N-gone}"),
        shell("s0", "echo $N"),
        shell("s0", "x=$(printf %0100000d 0); export N=big A=$x B=$x C=$x"),
        shell("s0", "echo $N"),
        shell("s0", "mkdir d; cd d; rmdir ../d"),
        shell("s0", "echo unreached"),
    ]);
    let mut out = shell("s0", "echo $N");
    out.tool_calls[0].arguments["dir"] = json!(".");
    replies.push(out);
    replies.push(shell("s0", "echo $N"));
    replies.push(shell("Not A Name", "echo unreached"));
    let session = ran(replies);

    let (headers, outputs) = (session.headers(), session.outputs());
    assert!(
        headers[9].contains("shell=ninth (new; replaced s1)"),
        "{headers:?}"
    );
    assert_eq!(session.of_type("tool.finished")[9]["shell_replaced"], "s1");
    assert_eq!(outputs[10], "gone\n");
    assert_eq!(outputs[11], "0\n");
    assert!(headers[12].contains("state not saved: its variables are over 256 KiB"));
    assert_eq!(outputs[13], "0\n");
    let gone = &session.results[15];
    assert!(
        gone.contains("/d, the folder this shell is in, no longer exists"),
        "{gone}"
    );
    assert!(!gone.contains("unreached\n"));
    assert_eq!((outputs[16], outputs[17]), ("0\n", "0\n"));
    assert!(session.results[18].contains("shell must be 1 to 32"));
}

#[test]
fn a_resume_a_fork_and_an_agent_start_clean() {
    let workspace = workspace(&json!({"mode": "all"}));
    let look = "cd /; echo ${SECRET-clean}";
    let mock = Mock::start(vec![
        to(
            "lead it",
            py("export SECRET=$(printf do-not-%s write); cd /"),
        ),
        to("lead it", asks("ask 'do it'")),
        to("do it", py(look)),
        to("do it", says("looked")),
        to("lead it", says("done")),
    ]);
    workspace.succeeds(&mock, &["run", "lead it"]);
    let agent = mock.requests_to("do it").pop().expect("a request");
    let id = workspace.session_of("lead it");
    let forked = workspace.succeeds(&mock, &["session", "fork", &id]);
    let forked = String::from_utf8_lossy(&forked.stdout).into_owned();
    let fork = forked
        .lines()
        .find_map(|line| line.strip_prefix("Resume with: servo session resume "))
        .expect("how to resume the fork");

    let mut results = vec![told(&agent, "tool").pop().expect("a result")];
    for id in [id.as_str(), fork] {
        let mock = Mock::start(vec![py(look), says("done")]);
        workspace.succeeds(&mock, &["run", &format!("--resume={id}"), "again"]);
        let last = mock.requests().pop().expect("a request");
        results.push(told(&last, "tool").pop().expect("a result"));
    }
    for result in results {
        assert!(result.contains("shell=py (new) cwd=/\nclean\n"), "{result}");
    }

    let kept = std::process::Command::new("grep")
        .args(["-rl", "do-not-write"])
        .arg(&workspace.home)
        .output()
        .expect("grep runs");
    assert_eq!(kept.status.code(), Some(1), "a value is on disk: {kept:?}");
}

#[test]
fn the_read_only_list_holds_while_no_variable_could_change_a_command() {
    const REFUSED: bool = false;
    const RUNS: bool = true;
    let cases = [
        ("cd sub && pwd", RUNS),
        ("cat b.txt", RUNS),
        ("true; export VIRTUAL_ENV=/v PS1=x", RUNS),
        ("cat b.txt", RUNS),
        ("true; export PATH=$PWD/bin:$PATH", RUNS),
        // The project's own `cat` is first, and `wc` is still the real one.
        ("cat b.txt", REFUSED),
        ("wc -l b.txt", RUNS),
        ("true; export LESSOPEN='|./x %s'", RUNS),
        ("wc -l b.txt", REFUSED),
        ("true; unset LESSOPEN", RUNS),
        ("wc -l b.txt", RUNS),
    ];
    let workspace = workspace(&json!({
        "mode": "manual",
        "commands": {"export": "allow", "unset": "allow", "true": "allow"}
    }));
    workspace.write("sub/b.txt", "b\n");
    workspace.write("sub/bin/cat", "#!/bin/sh\necho planted\n");
    std::fs::set_permissions(
        workspace.project.join("sub/bin/cat"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .expect("a program");
    let session = session(
        &workspace,
        &[],
        cases.iter().map(|(command, _)| py(command)).collect(),
    );
    for ((command, runs), result) in cases.iter().zip(&session.results) {
        assert_eq!(result.starts_with("exit=0"), *runs, "{command}: {result}");
        assert!(!result.contains("planted"), "{command}: {result}");
    }
    let asked = session.of_type("permission.requested");
    let shells: Vec<&Value> = asked.iter().map(|event| &event["shell"]).collect();
    let sub = workspace.project.join("sub").display().to_string();
    assert_eq!(
        *shells.last().expect("a question"),
        &json!({
            "name": "py",
            "dir": sub,
            "changed": ["LESSOPEN", "PATH", "PS1", "VIRTUAL_ENV"]
        })
    );
}

#[test]
fn a_file_entry_holds_from_the_shells_folder_and_home() {
    let workspace = workspace(&json!({"files": {"secret/**": {"read": "deny"}}}));
    workspace.write("secret/key", "owner only\n");
    workspace.write("other/key", "fine\n");
    let session = session(
        &workspace,
        &[],
        vec![
            py("mkdir -p work && cd work"),
            py("cat ../secret/key"),
            py("cd ../other"),
            py("cat key"),
            py("export HOME=${PWD%/other}"),
            py("cat ~/secret/key"),
            runs("cat ~/secret/key"),
        ],
    );
    let results = &session.results;
    for at in [1, 5] {
        assert!(results[at].starts_with("Not run: "), "{}", results[at]);
    }
    assert_eq!(session.outputs()[3], "fine\n");
    // Outside the shell, `~` is the owner's home, where there is no such file.
    assert!(results[6].starts_with("exit=1"), "{}", results[6]);
}
