use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use servo_agent_sdk::{AgentState, BackgroundStart, CallId};
use tokio::io::AsyncWrite;

use super::*;
use crate::stubs::StubSession;

/// A sink a test can read back, since `CommandIo` takes its writers by value.
#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl AsyncWrite for Capture {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Run `job` with `argv` in `session`: its exit code, output, and errors.
async fn job(session: &Arc<StubSession>, cwd: &Path, argv: &[&str]) -> (i32, String, String) {
    let (out, err) = (Capture::default(), Capture::default());
    let invocation = Invocation::new(
        argv.iter().map(|arg| (*arg).to_owned()).collect(),
        cwd.to_path_buf(),
    )
    .with_session(Arc::clone(session) as Arc<dyn servo_agent_sdk::SessionOps>);
    let command = JobCommand::new(Settings {
        max_log_bytes: 1 << 20,
    });
    let code = command
        .invoke(invocation, CommandIo::new(out.clone(), err.clone()))
        .await
        .unwrap();
    (code, out.text(), err.text())
}

/// The first four fields of each row, which leaves out an age that moves.
fn cells(listing: &str) -> Vec<Vec<&str>> {
    listing
        .lines()
        .map(|line| line.split('\t').take(4).collect())
        .collect()
}

#[tokio::test]
async fn list_shows_commands_and_agents_by_number_or_one_kind() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    let run = |argv: &'static [&'static str]| job(&session, temp.path(), argv);
    assert_eq!(run(&["list"]).await.1, "no background jobs\n");
    assert_eq!(run(&["list", "--only", "agents"]).await.1, "no agents\n");
    assert_eq!(
        run(&["list", "--only=commands"]).await.1,
        "no background commands\n"
    );

    fake.put_agent("parser secret", AgentState::Running);
    assert_eq!(
        run(&["start", "--name", "web", "--", "serve"]).await,
        (0, "2\n".to_owned(), String::new())
    );
    fake.put_agent("docs", AgentState::Queued);

    let agent = ["1", "parser [redacted]", "running", "agent"];
    let command = ["2", "web", "running", "command"];
    let queued = ["3", "docs", "queued", "agent"];
    let (code, all, _) = run(&["list"]).await;
    assert_eq!(code, 0);
    assert_eq!(cells(&all), [agent, command, queued]);
    let (_, agents, _) = run(&["list", "--only", "agents"]).await;
    assert_eq!(cells(&agents), [agent, queued]);
    assert!(!agents.contains("bytes"), "{agents}");
    let (_, commands, _) = run(&["list", "--only", "commands"]).await;
    assert_eq!(cells(&commands), [command]);
    assert!(commands.ends_with("13 bytes\n"), "{commands}");
}

#[tokio::test]
async fn an_unknown_kind_is_a_usage_error() {
    let temp = tempfile::tempdir().unwrap();
    let (session, _) = StubSession::new(temp.path());
    for argv in [
        &["list", "--only", "jobs"][..],
        &["list", "--only"],
        &["wake", "--only="],
        &["wake", "1", "--only", "agents"],
    ] {
        let (code, out, err) = job(&session, temp.path(), argv).await;
        assert_eq!((code, out.as_str()), (2, ""), "{argv:?}");
        assert!(err.starts_with("job: --only "), "{err}");
        assert!(err.contains("usage: job start"), "{err}");
    }
}

#[tokio::test]
async fn wake_names_the_agents_it_armed() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    let run = |argv: &'static [&'static str]| job(&session, temp.path(), argv);
    run(&["start", "--", "serve"]).await;
    assert_eq!(
        run(&["wake", "--only", "agents"]).await.1,
        "no agents are running\n"
    );
    fake.put_agent("parser", AgentState::Running);
    fake.put_agent("docs", AgentState::Limited);

    assert_eq!(run(&["wake"]).await.1, "wake armed for 1, agent 2\n");
    assert_eq!(
        run(&["wake", "any", "--only", "agents"]).await.1,
        "wake armed for agent 2\n"
    );
    assert_eq!(
        run(&["wake", "all", "--only", "commands"]).await.1,
        "wake armed for 1\n"
    );
    assert_eq!(run(&["wake", "2"]).await.1, "wake armed for agent 2\n");
    assert_eq!(
        run(&["wake", "3"]).await,
        (0, "limited\n".to_owned(), String::new())
    );
    let (code, _, err) = run(&["wake", "9"]).await;
    assert_eq!(code, 1);
    assert_eq!(err, "job: Invalid: unknown background job 9\n");
}

#[tokio::test]
async fn kill_stops_an_agent_through_its_handle_and_a_command_through_the_host() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    let run = |argv: &'static [&'static str]| job(&session, temp.path(), argv);
    fake.put_agent("parser", AgentState::Running);
    run(&["start", "--", "serve"]).await;
    fake.put_agent("docs", AgentState::Finished);

    assert_eq!(
        run(&["kill", "1"]).await,
        (
            0,
            "stopped (the same as agent stop 1)\n".to_owned(),
            String::new()
        )
    );
    assert_eq!(
        run(&["kill", "3"]).await.1,
        "finished (the same as agent stop 3)\n"
    );
    assert!(fake.killed.lock().unwrap().is_empty());
    assert_eq!(run(&["kill", "2"]).await.1, "killed\n");
    assert_eq!(*fake.killed.lock().unwrap(), ["2"]);

    let (code, out, err) = run(&["kill", "9"]).await;
    assert_eq!((code, out.as_str()), (1, ""));
    assert_eq!(err, "job: Invalid: unknown background job 9\n");
    let (code, _, err) = run(&["kill", "broken"]).await;
    assert_eq!(code, 1);
    assert_eq!(err, "job: [redacted] lookup failed\n");
}

#[tokio::test]
async fn logs_refuses_an_agent_and_names_its_transcript() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    let run = |argv: &'static [&'static str]| job(&session, temp.path(), argv);
    fake.put_agent("parser", AgentState::Running);
    run(&["start", "--", "serve"]).await;

    let (code, out, err) = run(&["logs", "1"]).await;
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.contains("agent transcript 1"), "{err}");
    assert_eq!(run(&["logs", "2"]).await.1, "hello\n[redacted]\n");
    assert_eq!(run(&["logs", "9"]).await.0, 1);
}

#[tokio::test]
async fn a_command_outside_a_session_is_refused() {
    let (out, err) = (Capture::default(), Capture::default());
    let command = JobCommand::new(Settings { max_log_bytes: 1 });
    let code = command
        .invoke(
            Invocation::new(vec!["list".to_owned()], "/".into()),
            CommandIo::new(out.clone(), err.clone()),
        )
        .await
        .unwrap();
    assert_eq!((code, out.text().as_str()), (1, ""));
    assert_eq!(err.text(), "job: no session is hosting this command\n");
}

#[test]
fn a_read_only_session_is_offered_the_command() {
    let command = JobCommand::new(Settings { max_log_bytes: 1 });
    assert!(command.honors_read_only());
    let spec = command.spec();
    for told in [
        "--only agents|commands",
        "agent stop",
        "agent\ntranscript <id>",
    ] {
        assert!(spec.help.contains(told), "{told}");
    }
}

fn parse(args: &[&str]) -> std::result::Result<Request, String> {
    parse_command(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
}

fn parse_slash_tokens(args: &[&str]) -> std::result::Result<SlashRequest, String> {
    parse_slash(&args.join(" "))
}

#[test]
fn start_keeps_the_exact_argv_after_the_separator() {
    let request = parse(&["start", "--name", "build", "--", "sh", "-c", "echo --name"]).unwrap();
    assert_eq!(
        request,
        Request::Start {
            name: Some("build".to_owned()),
            argv: vec!["sh".to_owned(), "-c".to_owned(), "echo --name".to_owned()],
        }
    );
}

#[test]
fn start_accepts_the_equals_form_and_rejects_bad_names_and_missing_parts() {
    assert_eq!(
        parse(&["start", "--name=job", "--", "echo"]).unwrap(),
        Request::Start {
            name: Some("job".to_owned()),
            argv: vec!["echo".to_owned()],
        }
    );
    for bad in [
        vec!["start"],
        vec!["start", "--"],
        vec!["start", "echo"],
        vec!["start", "--bogus", "--", "echo"],
        vec!["start", "--name", "--", "echo"],
        vec!["start", "--name=", "--", "echo"],
        vec!["start", "--name=a", "--name=b", "--", "echo"],
        vec!["start", "--name", "bad\nname", "--", "echo"],
        vec!["start", "--name", "bad\u{1b}name", "--", "echo"],
    ] {
        assert!(parse(&bad).is_err(), "{bad:?}");
    }
}

fn words(argv: &[&str]) -> Vec<String> {
    argv.iter().map(|word| (*word).to_owned()).collect()
}

fn job_command() -> JobCommand {
    JobCommand::new(Settings::default())
}

#[test]
fn start_says_where_the_command_it_runs_begins() {
    for (argv, begins) in [
        (vec!["start", "--", "git", "push"], 2),
        (vec!["start", "--name", "build", "--", "git", "push"], 4),
        (vec!["start", "--name=build", "--", "git", "push"], 3),
        // A name that reads like the command, or a word nobody knows yet.
        (vec!["start", "--name", "git", "--", "npm", "test"], 4),
        (vec!["start", "--name", "$NAME", "--", "git", "push"], 4),
        // Only the first separator is the job's own.
        (vec!["start", "--", "npm", "test", "--", "--watch"], 2),
        (vec!["start", "--", "--", "x"], 2),
        (vec!["start", "--name", "--", "--", "git", "push"], 4),
        (vec!["start", "--", "--name", "x"], 2),
        (vec!["start", "--", ""], 2),
    ] {
        assert_eq!(
            job_command().starts(&words(&argv)),
            Some(begins),
            "{argv:?}"
        );
        let Ok(Request::Start { argv: runs, .. }) = parse(&argv) else {
            panic!("{argv:?} is refused when it runs");
        };
        assert_eq!(runs, words(&argv)[begins..], "{argv:?}");
    }
}

#[test]
fn a_line_that_starts_no_job_starts_no_command() {
    for argv in [
        vec![],
        vec![""],
        vec!["start"],
        vec!["start", "--"],
        vec!["start", "git", "push"],
        vec!["start", "--name"],
        vec!["start", "--name", "--"],
        vec!["start", "--name", "--", "git", "push"],
        vec!["start", "--name=", "--", "git", "push"],
        vec!["start", "--name=a", "--name=b", "--", "git", "push"],
        vec!["start", "--name", "bad\nname", "--", "git", "push"],
        vec!["start", "--bogus", "--", "git", "push"],
        vec!["start", "--help"],
        vec!["START", "--", "git", "push"],
        vec!["list"],
        vec!["logs", "--", "git", "push"],
        vec!["kill", "--", "git"],
        vec!["bogus", "--", "git", "push"],
        vec!["--", "git", "push"],
    ] {
        assert_eq!(job_command().starts(&words(&argv)), None, "{argv:?}");
    }
}

#[tokio::test]
async fn only_starting_a_job_reaches_outside_the_session() {
    for argv in [
        vec![],
        vec!["--help"],
        vec!["-h"],
        vec!["list"],
        vec!["logs", "1", "--tail", "5"],
        vec!["wake"],
        vec!["wake", "any"],
        vec!["kill", "1"],
        // Refused when it runs, which prints how it is used and no more.
        vec!["kill"],
        vec!["logs", "--bogus"],
    ] {
        assert_eq!(
            job_command().effect(&words(&argv)).await,
            CommandEffect::Session,
            "{argv:?}"
        );
    }
    for argv in [
        vec!["start", "--", "list"],
        vec!["start", "--name", "list", "--", "npm", "test"],
        vec!["start"],
        vec!["bogus"],
        vec!["LIST"],
        vec![""],
    ] {
        assert_eq!(
            job_command().effect(&words(&argv)).await,
            CommandEffect::Acts,
            "{argv:?}"
        );
    }
}

#[tokio::test]
async fn a_job_is_started_for_the_call_that_asked() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    let calls = [Some(CallId::from("call_7")), None];

    for call in &calls {
        let invocation = Invocation::new(
            words(&["start", "--name", "push", "--", "git", "push"]),
            temp.path().to_path_buf(),
        )
        .with_session(session.clone())
        .with_call_id(call.clone());
        let io = CommandIo::new(tokio::io::sink(), tokio::io::sink());
        assert_eq!(job_command().invoke(invocation, io).await.unwrap(), 0);
    }

    let started = |id: &str, call: &Option<CallId>| {
        BackgroundStart::new(id, words(&["git", "push"]), temp.path()).with_origin(call.clone())
    };
    assert_eq!(
        *fake.started_for.lock().unwrap(),
        [started("1", &calls[0]), started("2", &calls[1])]
    );
}

#[test]
fn wake_output_reports_armed_settled_and_unverified_without_false_claims() {
    let mut exited = crate::manager::Record {
        id: "2".to_owned(),
        name: None,
        argv: Vec::new(),
        started_at_ms: 0,
        ended_at_ms: Some(1),
        status: crate::manager::JobStatus::Exited,
        truncated: false,
        exit_code: Some(0),
        signal: None,
        unverified: None,
    };
    let redact = |text: &str| text.replace("secret", "[redacted]");
    let outcome = manager::WakeOutcome::Armed {
        jobs: vec!["1".to_owned()],
        agents: vec!["4".to_owned()],
        settled: vec![exited.clone()],
        unverified: vec![servo_agent_sdk::BackgroundUnverified::new(
            "3",
            "secret\nwhy",
        )],
    };
    assert_eq!(
        wake_output(outcome, &redact),
        "wake armed for 1, agent 4\nexited 0\nunverified background job 3 was not armed: [redacted] why\n"
    );
    exited.unverified = Some("token=secret".to_owned());
    let outcome = manager::WakeOutcome::Settled {
        jobs: vec![exited],
        unverified: Vec::new(),
    };
    assert_eq!(
        wake_output(outcome, &redact),
        "unverified: token=[redacted]\n"
    );
    assert_eq!(
        wake_output(manager::WakeOutcome::NothingRunning(None), &redact),
        "no background jobs are running\n"
    );
}

#[test]
fn list_takes_one_kind_and_nothing_else() {
    let agents = Some(BackgroundKind::Agent);
    let commands = Some(BackgroundKind::Command);
    assert_eq!(parse(&["list"]).unwrap(), Request::List { only: None });
    assert_eq!(
        parse(&["list", "--only", "agents"]).unwrap(),
        Request::List { only: agents }
    );
    assert_eq!(
        parse(&["list", "--only=commands"]).unwrap(),
        Request::List { only: commands }
    );
    for bad in [
        vec!["list", "x"],
        vec!["list", "--only", "agents", "x"],
        vec!["list", "--only", "agents", "--only", "agents"],
        vec!["list", "--only", "Agents"],
        vec!["list", "--only"],
        vec!["list", "--kind", "agents"],
    ] {
        assert!(parse(&bad).is_err(), "{bad:?}");
    }
    assert!(parse(&[]).is_err());
    assert!(parse(&["bogus"]).is_err());
}

#[test]
fn logs_defaults_to_the_last_two_hundred_lines() {
    assert_eq!(
        parse(&["logs", "1"]).unwrap(),
        Request::Logs {
            id: "1".to_owned(),
            selection: LogSelection::Tail(200),
        }
    );
    assert_eq!(
        parse(&["logs", "--tail", "5", "1"]).unwrap(),
        Request::Logs {
            id: "1".to_owned(),
            selection: LogSelection::Tail(5),
        }
    );
    assert_eq!(
        parse(&["logs", "1", "--tail=0"]).unwrap(),
        Request::Logs {
            id: "1".to_owned(),
            selection: LogSelection::Tail(0),
        }
    );
    assert_eq!(
        parse(&["logs", "1", "--from", "12"]).unwrap(),
        Request::Logs {
            id: "1".to_owned(),
            selection: LogSelection::From(12),
        }
    );
    assert_eq!(
        parse(&["logs", "1", "--from=0"]).unwrap(),
        Request::Logs {
            id: "1".to_owned(),
            selection: LogSelection::From(0),
        }
    );
}

#[test]
fn logs_refuses_bad_or_conflicting_arguments() {
    for bad in [
        vec!["logs"],
        vec!["logs", "1", "2"],
        vec!["logs", "1", "--tail", "-1"],
        vec!["logs", "1", "--tail", "x"],
        vec!["logs", "1", "--tail"],
        vec!["logs", "1", "--from", "-1"],
        vec!["logs", "1", "--from", "1.5"],
        vec!["logs", "1", "--from"],
        vec!["logs", "1", "--from", "0", "--tail", "1"],
        vec!["logs", "1", "--tail", "1", "--tail", "2"],
        vec!["logs", "1", "--bogus"],
    ] {
        assert!(parse(&bad).is_err(), "{bad:?}");
    }
}

#[test]
fn wake_defaults_to_all_and_accepts_any_or_one_job_id() {
    assert_eq!(
        parse(&["wake"]).unwrap(),
        Request::Wake {
            selector: BackgroundWake::All
        }
    );
    assert_eq!(
        parse(&["wake", "all"]).unwrap(),
        Request::Wake {
            selector: BackgroundWake::All
        }
    );
    assert_eq!(
        parse(&["wake", "any"]).unwrap(),
        Request::Wake {
            selector: BackgroundWake::Any
        }
    );
    assert_eq!(
        parse(&["wake", "1"]).unwrap(),
        Request::Wake {
            selector: BackgroundWake::Job("1".to_owned())
        }
    );
}

#[test]
fn wake_narrows_all_and_any_to_one_kind_on_either_side_of_the_selector() {
    let selector = |args: &[&str]| match parse(args).unwrap() {
        Request::Wake { selector } => selector,
        other => panic!("expected a wake, got {other:?}"),
    };
    let agents = BackgroundKind::Agent;
    let commands = BackgroundKind::Command;
    assert_eq!(
        selector(&["wake", "--only", "agents"]),
        BackgroundWake::AllOf(agents)
    );
    assert_eq!(
        selector(&["wake", "--only", "commands", "all"]),
        BackgroundWake::AllOf(commands)
    );
    assert_eq!(
        selector(&["wake", "any", "--only=agents"]),
        BackgroundWake::AnyOf(agents)
    );
}

#[test]
fn wake_refuses_extra_selectors_and_options() {
    for bad in [
        vec!["wake", "1", "2"],
        vec!["wake", "all", "1"],
        vec!["wake", "--bogus"],
        vec!["wake", "--timeout", "1"],
        vec!["wake", "1", "--only", "commands"],
        vec!["wake", "--only", "agents", "1"],
        vec!["wake", "any", "--only", "1"],
    ] {
        assert!(parse(&bad).is_err(), "{bad:?}");
    }
}

#[test]
fn kill_takes_exactly_one_id() {
    assert_eq!(
        parse(&["kill", "1"]).unwrap(),
        Request::Kill { id: "1".to_owned() }
    );
    for bad in [vec!["kill"], vec!["kill", "1", "2"], vec!["kill", "--x"]] {
        assert!(parse(&bad).is_err(), "{bad:?}");
    }
}

#[test]
fn slash_lists_by_default_and_never_starts() {
    assert_eq!(
        parse_slash_tokens(&[]).unwrap(),
        SlashRequest::List { only: None }
    );
    assert_eq!(
        parse_slash_tokens(&["list"]).unwrap(),
        SlashRequest::List { only: None }
    );
    assert_eq!(
        parse_slash_tokens(&["list", "--only", "agents"]).unwrap(),
        SlashRequest::List {
            only: Some(BackgroundKind::Agent)
        }
    );
    assert!(parse_slash_tokens(&["list", "--only", "1"]).is_err());
    assert_eq!(
        parse_slash_tokens(&["logs", "1", "--tail", "4"]).unwrap(),
        SlashRequest::Logs {
            id: "1".to_owned(),
            selection: LogSelection::Tail(4),
        }
    );
    assert_eq!(
        parse_slash_tokens(&["kill", "1"]).unwrap(),
        SlashRequest::Kill { id: "1".to_owned() }
    );
    assert!(parse_slash_tokens(&["start", "--", "echo"]).is_err());
    assert!(parse_slash_tokens(&["list", "extra"]).is_err());
    assert!(parse_slash_tokens(&["bogus"]).is_err());
}
