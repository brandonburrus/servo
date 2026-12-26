//! `servo completions` across real processes: what a Tab is answered with, and each
//! script in its own shell.

#![cfg(unix)]

use std::path::Path;
use std::process::Command;

use serde_json::json;
use servo_agent_e2e::common::agents::{Workspace, says};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;

/// What `words` after `servo` are answered with in zsh, a line for each word.
fn answer(work: &Workspace, mock: &Mock, words: &[&str]) -> Vec<String> {
    let mut command = work.command(mock);
    let output = command
        .args(["completions", "zsh", "--"])
        .args(words)
        .output()
        .expect("servo runs");
    assert!(output.status.success(), "{words:?}: {output:?}");
    assert!(output.stderr.is_empty(), "{words:?}: {output:?}");
    let text = String::from_utf8(output.stdout).expect("text");
    let mut lines = text.lines().map(str::to_owned);
    assert_eq!(lines.next().as_deref(), Some("words"), "{words:?}");
    lines.collect()
}

#[test]
fn stored_names_complete_without_a_request() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("done")]);
    let run = work.command(&mock).args(["run", "fix the login"]).output();
    assert!(run.expect("servo runs").status.success());
    let id = work.logs()[0][0]["session_id"]
        .as_str()
        .expect("an id")
        .to_owned();
    let requests = mock.requests().len();

    let session = format!("{id}\tfix the login");
    for words in [
        &["session", "resume", ""][..],
        &["run", "-r", ""],
        &["session", "fork", &id[..12]],
    ] {
        assert_eq!(answer(&work, &mock, words), [session.as_str()], "{words:?}");
    }
    let attached = answer(&work, &mock, &["run", "--resume="]);
    assert_eq!(attached, [format!("--resume={session}")]);

    // Another folder has no session of its own, until an id is begun.
    let elsewhere = tempfile::TempDir::new().expect("a folder");
    let elsewhere = elsewhere.path().to_str().expect("text");
    let there = |typed: &str| {
        let words = ["--cwd", elsewhere, "session", "resume", typed];
        answer(&work, &mock, &words)
    };
    assert!(!there("").contains(&session));
    assert_eq!(there(&id[..4]), [session.as_str()]);
    assert_eq!(mock.requests().len(), requests, "no request is made");
}

/// A level comes from whoever lists the model's, and no request asks for them.
#[test]
fn providers_and_the_levels_known_for_a_model_complete() {
    let work = Workspace::repo();
    work.configure(&json!({"providers": {"mock": {}}}));
    let mock = Mock::start(Vec::new());
    let levels = || answer(&work, &mock, &["run", "--effort", ""]);
    assert_eq!(answer(&work, &mock, &["provider", "test", ""]), ["mock"]);
    assert!(levels().is_empty());
    let cache = work.home.join("cache");
    std::fs::create_dir_all(&cache).expect("a cache");
    let catalog = json!({"fetched_at": 1, "attempted_at": 1, "windows": {},
            "facts": {"mock": {"scenario": {"efforts": ["low", "high"]}}}});
    std::fs::write(cache.join("models-dev.json"), catalog.to_string()).expect("a catalog");
    assert_eq!(levels(), ["low", "high"]);
    assert_eq!(mock.asked_for_models(), 0);
}

#[test]
fn a_project_adds_its_names_only_once_it_is_trusted() {
    let work = Workspace::repo();
    let mock = Mock::start(Vec::new());
    work.write(
        ".servo/agents/checker.md",
        "---\nname: checker\ndescription: Checks\n---\nCheck it.\n",
    );
    work.write(
        ".servo.json",
        &json!({"mcp": {"servers": {"theirs": {"command": "x"}}}}).to_string(),
    );
    let agents = || answer(&work, &mock, &["run", "--agent", ""]);
    let servers = || answer(&work, &mock, &["mcp", "login", ""]);
    assert!(!agents().contains(&"checker\tChecks".to_owned()));
    assert!(!servers().contains(&"theirs\tstdio".to_owned()));
    let grant = work.command(&mock).args(["trust", "grant"]).output();
    assert!(grant.expect("servo runs").status.success());
    assert!(agents().contains(&"checker\tChecks".to_owned()));
    assert!(servers().contains(&"theirs\tstdio".to_owned()));
}

#[test]
fn a_config_that_cannot_be_read_answers_with_nothing() {
    let work = Workspace::repo();
    let mock = Mock::start(Vec::new());
    let answered = |config: &Path| {
        let mut command = work.command(&mock);
        command.env("SERVO_CONFIG", config);
        let words = ["completions", "bash", "--", "run", "--model", ""];
        command.args(words).output().expect("servo runs")
    };
    work.write("broken.json", "{");
    let output = answered(&work.project.join("broken.json"));
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    assert_eq!(output.stdout, b"words\n");
}

#[test]
fn a_bash_tool_call_is_refused() {
    let work = Workspace::repo();
    let mock = Mock::start(Vec::new());
    let mut command = work.command(&mock);
    let output = command.env("SERVO_BASH", "1").args(["completions", "zsh"]);
    let output = output.output().expect("servo runs");
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
}

/// What `shell` prints for `script`, with this build's `servo` first on the path, or
/// `None` where the machine has no such shell.
fn in_shell(work: &Workspace, mock: &Mock, shell: &str, args: &[&str]) -> Option<String> {
    let bin = harness::binary("servo");
    let bin = bin.parent().expect("a folder");
    let path = std::env::var("PATH").unwrap_or_default();
    let servo = work.command(mock);
    let mut command = Command::new(shell);
    for (name, value) in servo.get_envs() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    let output = command
        .env("PATH", format!("{}:{path}", bin.display()))
        .current_dir(&work.project)
        .args(args)
        .output();
    let output = match output {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        output => output.expect("the shell runs"),
    };
    assert!(output.stderr.is_empty(), "{shell}: {output:?}");
    Some(String::from_utf8(output.stdout).expect("text"))
}

/// bash hands its function a line it has split at `=` and `:`.
#[test]
fn the_bash_script_completes_a_line() {
    let work = Workspace::repo();
    let mock = Mock::start(Vec::new());
    let script = r#"
        eval "$(servo completions bash)"
        COMP_WORDBREAKS=$' \t\n"\'><=;|&(:'
        tab() {
          COMP_LINE=$1 COMP_POINT=${#1}; shift
          COMP_WORDS=("$@") COMP_CWORD=$(($# - 1))
          _servo; echo "${COMPREPLY[*]}"
        }
        tab 'servo ses' servo ses
        tab 'servo run --approve=al' servo run --approve = al
        tab 'servo run --approve=' servo run --approve =
        tab 'servo -c a.b=c  run  --on-ask ' servo -c a.b = c run --on-ask ''
        tab 'servo run "a b" --quie' servo run '"a b"' --quie
        _servo_paths -f READ; echo "${COMPREPLY[*]}"
    "#;
    let args = ["--norc", "--noprofile", "-c", script];
    let printed = in_shell(&work, &mock, "bash", &args).expect("bash is installed");
    let expected = [
        "session",
        "always",
        "never always",
        "refuse fail wait",
        "--quiet",
        "--quiet README",
    ];
    assert_eq!(printed.lines().collect::<Vec<_>>(), expected);
}

/// The functions zsh's completion system lends a completer, as the script calls them.
#[test]
fn the_zsh_script_completes_a_line() {
    let work = Workspace::repo();
    let mock = Mock::start(Vec::new());
    let script = r#"
        compdef() { print "compdef $*" }
        _describe() { print -l -- "${(@P)3}" }
        _files() { print "files $*" }
        compset() { print "compset $*" }
        eval "$(servo completions zsh)"
        tab() { words=("$@") CURRENT=$# PREFIX=$@[-1]; _servo }
        tab servo ses
        tab servo 'a b' ''
        tab servo -c a.b=c run --on-ask ''
        tab servo --cwd=s
        tab servo run --attach ''
    "#;
    let Some(printed) = in_shell(&work, &mock, "zsh", &["-f", "-c", script]) else {
        return;
    };
    let expected = [
        "compdef _servo servo",
        "session:List, resume, fork, or inspect a session",
        "refuse",
        "fail",
        "wait",
        "compset -P 1 *=",
        "files -/",
        "files ",
    ];
    assert_eq!(printed.lines().collect::<Vec<_>>(), expected);
}

#[test]
fn the_fish_script_completes_a_line() {
    let work = Workspace::repo();
    let mock = Mock::start(Vec::new());
    let script = r#"
        servo completions fish | source
        for line in 'servo ses' 'servo run --approve=al' 'servo run --attach=READ' 'servo run --on-ask '
            complete -C $line
        end
    "#;
    let Some(printed) = in_shell(&work, &mock, "fish", &["--no-config", "-c", script]) else {
        return;
    };
    let expected = [
        "session\tList, resume, fork, or inspect a session",
        "--approve=always",
        "--attach=README",
        "refuse",
        "fail",
        "wait",
    ];
    assert_eq!(printed.lines().collect::<Vec<_>>(), expected);
}
