//! `--max-requests`, `--max-tokens`, `--max-cost`, and `--max-time`: what counts toward
//! them, what they are refused for, and what the owner is told.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;
use servo_agent_e2e::common::agents::{Workspace, runs, says, stderr, to, tool_result};
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// A workspace whose model costs $10 for a million tokens either way.
fn priced() -> Workspace {
    let workspace = Workspace::new();
    workspace.configure(&json!({
        "session": {"auto_title": false},
        "providers": {"mock": {"models": {"scenario": {
            "pricing": {"input_per_mtok": 10, "output_per_mtok": 10}
        }}}},
    }));
    workspace
}

/// A reply that asks for a command, so another request follows, and used 100,000 tokens.
fn large() -> Reply {
    Reply {
        usage: Some(json!({"prompt_tokens": 100_000, "completion_tokens": 0})),
        ..runs("true")
    }
}

#[test]
fn each_limit_stops_a_new_run_and_says_which_flag_to_change() {
    for (flag, value, said) in [
        ("--max-requests", "1", "1 of 1 requests"),
        ("--max-tokens", "100000", "100,000 of 100,000 tokens"),
        ("--max-cost", "1", "$1.00 of $1.00"),
    ] {
        let mock = Mock::start(vec![large(), says("never asked")]);
        let output = priced().servo(&mock, &["run", flag, value, "work"]);
        assert_eq!(output.status.code(), Some(4), "{flag}: {output:?}");
        assert_eq!(mock.received(), 1, "{flag}");
        let said = format!("budget reached: {said}, the limit on this run\n");
        assert!(stderr(&output).contains(&said), "{}", stderr(&output));
        let hint = format!("run it again with a higher {flag}, or without it");
        assert!(stderr(&output).contains(&hint), "{}", stderr(&output));
    }
}

/// Whoever read the words may be gone, and the exit code still says why the run ended.
#[test]
fn a_limit_told_to_nobody_keeps_its_exit_code() {
    let mock = Mock::start(vec![large(), says("never asked")]);
    let (nobody, stderr) = std::io::pipe().expect("a pipe");
    drop(nobody);
    let status = priced()
        .command(&mock)
        .args(["run", "--max-requests", "1", "work"])
        .stderr(stderr)
        .status();
    assert_eq!(status.expect("it ran").code(), Some(4));
}

#[test]
fn what_a_session_used_before_does_not_count() {
    let workspace = priced();
    let first = Mock::start(vec![large(), large(), says("done")]);
    workspace.succeeds(&first, &["run", "work"]);
    for (flag, value) in [
        ("--max-requests", "2"),
        ("--max-tokens", "100000"),
        ("--max-cost", "1"),
    ] {
        let mock = Mock::start(vec![says("more")]);
        workspace.succeeds(&mock, &["run", "-r", flag, value, "go on"]);
    }
    let mock = Mock::start(vec![runs("true"), says("never asked")]);
    let output = workspace.servo(&mock, &["run", "-r", "--max-requests", "1", "go on"]);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert_eq!(mock.received(), 1);
}

#[test]
fn agents_count_and_what_they_used_before_does_not() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to("lead the work", runs("agent run 'dig here'")),
        to("dig here", runs("true")),
        to("dig here", says("dug")),
        to("lead the work", says("done")),
    ]);
    workspace.succeeds(&mock, &["run", "lead the work"]);

    // The parent, its old agent, and the parent again: a fourth request is refused.
    let command = "agent send 1 'dig more'\n\
                   while agent list | grep -Eq 'queued|running'; do sleep 0.05; done";
    let mock = Mock::start(vec![
        to("dig more", says("dug more")),
        to("lead the work", runs(command)),
        to("lead the work", runs("true")),
        says("never asked"),
    ]);
    let args = ["run", "-r", "--max-requests", "3", "carry on"];
    let output = workspace.servo(&mock, &args);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert_eq!(mock.received(), 3);
    assert!(stderr(&output).contains("3 of 3 requests, the limit on this run"));
}

#[test]
fn the_first_limit_reached_stops_the_run_whoever_set_it() {
    for (config, flag, said) in [
        (1, "2", "budget reached: 1 of 1 requests\n"),
        (2, "1", "1 of 1 requests, the limit on this run\n"),
    ] {
        let mock = Mock::start(vec![runs("true"), says("never asked")]);
        let config = format!("budgeting.limits.requests={config}");
        let args = ["-c", &config, "run", "--max-requests", flag, "work"];
        let output = Workspace::new().servo(&mock, &args);
        assert_eq!(output.status.code(), Some(4), "{output:?}");
        assert!(stderr(&output).contains(said), "{}", stderr(&output));
    }
}

#[test]
fn a_flag_replaces_the_definitions_limit_of_the_same_kind_alone() {
    let run = |args: &[&str]| {
        let workspace = Workspace::new();
        workspace.configure(&json!({"session": {"auto_title": false}}));
        workspace.define(
            "digger",
            "limits:\n  requests: 1\n  tokens: 10000\n",
            "Dig.",
        );
        let reads = || Reply {
            usage: Some(json!({"prompt_tokens": 5_000, "completion_tokens": 0})),
            ..runs("true")
        };
        let mock = Mock::start(vec![reads(), reads(), says("never asked")]);
        let mut all = vec!["run", "--agent", "digger"];
        all.extend(args);
        all.push("work");
        let output = workspace.servo(&mock, &all);
        assert_eq!(output.status.code(), Some(4), "{output:?}");
        (mock.received(), stderr(&output))
    };
    let (sent, said) = run(&[]);
    assert!(sent == 1 && said.contains("1 of 1 requests"), "{said}");
    let (sent, said) = run(&["--max-requests", "9"]);
    assert!(
        sent == 2 && said.contains("10,000 of 10,000 tokens"),
        "{said}"
    );
}

#[test]
fn a_log_that_cannot_be_read_does_not_stop_a_limited_run() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to("lead the work", runs("agent run 'dig here'")),
        to("dig here", says("dug")),
        to("lead the work", says("done")),
    ]);
    workspace.succeeds(&mock, &["run", "lead the work"]);
    let agent = workspace.session_of("dig here");
    let log = workspace
        .home
        .join("sessions")
        .join(agent)
        .join("events.jsonl");
    let resume = format!("-r={}", workspace.session_of("lead the work"));
    std::fs::write(log, "not a log\n").expect("damaged");

    let mock = Mock::start(vec![says("more")]);
    workspace.succeeds(&mock, &["run", &resume, "--max-requests", "1", "go on"]);
    // A limit on the whole session needs that log.
    let config = "budgeting.limits.requests=9";
    let output = workspace.servo(
        &Mock::start(Vec::new()),
        &["-c", config, "run", &resume, "go"],
    );
    assert_eq!(output.status.code(), Some(4), "{output:?}");
}

#[test]
fn a_limit_nothing_can_keep_is_refused_before_anything_is_stored() {
    let mock = Mock::start(Vec::new());
    for (config, flag, why) in [
        (
            json!({"budgeting": {"disabled": true}}),
            "--max-requests",
            "enable the budgeting plugin",
        ),
        (
            json!({}),
            "--max-cost",
            "https://getservo.dev/reference/configuration/config-json/#pricing",
        ),
    ] {
        let workspace = Workspace::new();
        workspace.configure(&config);
        let output = workspace.servo(&mock, &["run", flag, "1", "work"]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(stderr(&output).contains(flag), "{}", stderr(&output));
        assert!(stderr(&output).contains(why), "{}", stderr(&output));
        assert!(workspace.logs().is_empty());
    }
    assert_eq!(mock.received(), 0);
}

#[test]
fn an_agent_on_a_model_with_no_price_is_stopped_under_a_cost_limit() {
    let workspace = priced();
    let mock = Mock::start(vec![
        to(
            "lead the work",
            runs("agent run --model mock/unpriced 'dig here'; echo code $?"),
        ),
        to("lead the work", says("done")),
        says("never asked"),
    ]);
    workspace.succeeds(&mock, &["run", "--max-cost", "5", "lead the work"]);
    assert_eq!(mock.requests_to("dig here").len(), 0);
    let result = tool_result(&mock.requests_to("lead the work")[1]);
    assert!(
        result.contains("mock/unpriced has no known price for --max-cost"),
        "{result}"
    );
}

/// A reply that no run with a short time limit lives to read.
fn late() -> Reply {
    Reply {
        delay_ms: 60_000,
        ..says("too late")
    }
}

/// The run ended because of its time limit, well before what it was waiting for.
fn timed_out(output: &std::process::Output, began: Instant) {
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let said = stderr(output);
    assert!(
        said.contains("Error: time limit reached: 2s, the limit on this run\n"),
        "{said}"
    );
    assert!(began.elapsed() < Duration::from_secs(30), "{said}");
}

#[test]
fn a_time_limit_stops_a_request_and_a_command_and_the_session_goes_on_after() {
    for waiting_on in [late(), runs("sleep 60")] {
        let workspace = Workspace::new();
        let mock = Mock::start(vec![waiting_on]);
        let began = Instant::now();
        let output = workspace.servo(&mock, &["run", "--max-time", "2s", "work"]);
        timed_out(&output, began);
        assert!(
            stderr(&output).contains("servo run -r"),
            "{}",
            stderr(&output)
        );
        let ended = workspace.log_of("work");
        let turn = ended
            .iter()
            .find(|record| record["type"] == "turn.finished")
            .expect("the turn was closed");
        assert_eq!(turn["reason"], "interrupted", "{turn}");

        let mock = Mock::start(vec![says("done now")]);
        workspace.succeeds(&mock, &["run", "-r", "--max-time", "1h", "go on"]);
    }
}

/// An agent the turn waits for, and one the run waits for between its turns.
#[test]
fn a_time_limit_covers_agents_and_the_wait_between_turns() {
    for command in ["agent run 'dig here'", "agent start 'dig here'"] {
        let mock = Mock::start(vec![
            to("lead the work", runs(command)),
            to("dig here", late()),
            to("lead the work", says("waiting for it")),
        ]);
        let began = Instant::now();
        let output = Workspace::new().servo(&mock, &["run", "--max-time", "2s", "lead the work"]);
        timed_out(&output, began);
    }
}

#[test]
fn a_time_limit_counts_nothing_so_it_needs_no_budgeting() {
    let mock = Mock::start(vec![late()]);
    let args = [
        "-c",
        "budgeting.disabled=true",
        "run",
        "--max-time",
        "2s",
        "--no-session",
        "work",
    ];
    let began = Instant::now();
    let output = Workspace::new().servo(&mock, &args);
    timed_out(&output, began);
    let said = stderr(&output);
    assert!(
        said.contains("run it again with a higher --max-time"),
        "{said}"
    );
}

#[test]
fn a_run_that_ends_in_time_is_not_stopped_and_a_wrong_time_is_refused() {
    let mock = Mock::start(vec![says("done")]);
    let output = Workspace::new().succeeds(&mock, &["run", "--max-time", "1h", "work"]);
    assert!(!stderr(&output).contains("time limit"), "{output:?}");

    let mock = Mock::start(vec![says("never asked")]);
    let output = Workspace::new().servo(&mock, &["run", "--max-time", "90", "work"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(stderr(&output).contains("90 is not a time of at least 1s"));
    assert_eq!(mock.received(), 0);
}

#[test]
fn an_interrupt_before_the_limit_is_an_interrupt() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![late()]);
    let child = workspace
        .command(&mock)
        .args(["run", "--max-time", "1h", "work"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("servo starts");
    let give_up = Instant::now() + Duration::from_secs(20);
    while mock.received() == 0 {
        assert!(Instant::now() < give_up, "nothing was asked");
        std::thread::sleep(Duration::from_millis(10));
    }
    let interrupted = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("a signal");
    assert!(interrupted.success());
    let output = child.wait_with_output().expect("servo ends");
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert!(!stderr(&output).contains("time limit"), "{output:?}");
}
