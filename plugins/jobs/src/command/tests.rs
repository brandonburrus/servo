use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use servo_agent_plugin_sdk::{AgentState, BackgroundStart, CallId};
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
    .with_session(Arc::clone(session) as Arc<dyn servo_agent_plugin_sdk::SessionOps>);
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
    for argv in [&["list", "--only", "jobs"][..], &["list", "--only"]] {
        let (code, out, err) = job(&session, temp.path(), argv).await;
        assert_eq!((code, out.as_str()), (2, ""), "{argv:?}");
        assert!(err.starts_with("job: --only "), "{err}");
        assert!(err.contains("usage: job start"), "{err}");
    }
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
            "stopped (the same as agent stop 1)\nIts worktree stays.\n".to_owned(),
            String::new()
        )
    );
    assert_eq!(
        run(&["kill", "3"]).await.1,
        "finished (the same as agent stop 3)\n"
    );
    assert!(fake.killed.lock().unwrap().is_empty());
    assert_eq!(run(&["kill", "2"]).await.1, "2: killed\n");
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
    let help = spec.help.split_whitespace().collect::<Vec<_>>().join(" ");
    for told in [
        "--only agents|commands",
        "agent stop",
        "agent transcript <id>",
        "Use `wake` to wait for jobs that are already running",
        "also arm a wake for this job",
        "leave this job out of `wake all` and `wake any`",
        "has a wake armed",
    ] {
        assert!(help.contains(told), "{told}");
    }
}

/// Every subcommand the usage names has a page of its own, which starts with its usage.
#[test]
fn every_subcommand_has_a_help_page() {
    let spec = job_command().spec();
    let mut verbs = Vec::new();
    for line in USAGE.lines() {
        let verb = line
            .trim_start_matches("usage:")
            .split_whitespace()
            .nth(1)
            .expect("a subcommand");
        let page = spec
            .subcommand_help(&[verb.to_owned(), "--help".to_owned()])
            .unwrap_or_else(|| panic!("job {verb} has no help"));
        let usage = line.trim_start_matches("usage:").trim_start();
        assert!(page.starts_with(&format!("usage: {usage}\n")), "{page}");
        assert!(page.lines().all(|line| line.len() <= 90), "{page}");
        assert!(page.contains("Exit codes: 0"), "{page}");
        verbs.push(verb);
    }
    assert_eq!(spec.subcommands.len(), verbs.len());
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
            ports: Vec::new(),
            argv: vec!["sh".to_owned(), "-c".to_owned(), "echo --name".to_owned()],
            waits: Waits::default(),
        }
    );
}

#[test]
fn start_accepts_the_equals_form_and_rejects_bad_names_and_missing_parts() {
    assert_eq!(
        parse(&["start", "--name=job", "--", "echo"]).unwrap(),
        Request::Start {
            name: Some("job".to_owned()),
            ports: Vec::new(),
            argv: vec!["echo".to_owned()],
            waits: Waits::default(),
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
        vec!["start", "--help"],
        vec!["start", "-h"],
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
        BackgroundStart::new(id, words(&["git", "push"]), temp.path())
            .with_origin(call.clone())
            .with_label(Some("push".to_owned()))
    };
    assert_eq!(
        *fake.started_for.lock().unwrap(),
        [started("1", &calls[0]), started("2", &calls[1])]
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
fn slash_shows_the_jobs_by_default_and_never_starts() {
    assert_eq!(parse_slash_tokens(&[]).unwrap(), SlashRequest::Show);
    assert_eq!(parse_slash_tokens(&["list"]).unwrap(), SlashRequest::List);
    let refused = parse_slash_tokens(&["list", "--only", "agents"]).unwrap_err();
    assert!(refused.contains("/agents"), "{refused}");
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

#[test]
fn the_old_wake_form_is_refused_with_the_line_to_run_instead() {
    for (argv, instead) in [
        (&["wake"][..], "wake"),
        (&["wake", "2"], "wake 2"),
        (
            &["wake", "any", "--only", "agents"],
            "wake any --only agents",
        ),
    ] {
        assert_eq!(
            parse(argv).unwrap_err(),
            format!("job wake is now the wake command; run: {instead}")
        );
    }
}

#[tokio::test]
async fn a_list_says_which_jobs_and_agents_a_wake_covers() {
    let temp = tempfile::tempdir().unwrap();
    let (session, fake) = StubSession::new(temp.path());
    let run = |argv: &'static [&'static str]| job(&session, temp.path(), argv);
    run(&["start", "--", "serve"]).await;
    run(&["start", "--", "serve"]).await;
    fake.put_agent("docs", AgentState::Running);
    *fake.armed.lock().unwrap() = vec!["1".to_owned(), "3".to_owned()];

    let listed = run(&["list"]).await.1;

    let armed: Vec<bool> = listed
        .lines()
        .map(|line| line.ends_with("\twake armed"))
        .collect();
    assert_eq!(armed, [true, false, true], "{listed}");
}

#[test]
fn start_takes_a_wake_or_leaves_the_job_out_and_not_both() {
    let waits = |args: &[&str]| match parse(args).unwrap() {
        Request::Start { waits, .. } => (waits.wake, waits.exclude),
        other => panic!("expected a start, got {other:?}"),
    };
    assert_eq!(waits(&["start", "--", "make"]), (false, false));
    assert_eq!(waits(&["start", "--wake", "--", "make"]), (true, false));
    assert_eq!(
        waits(&["start", "--name", "dev", "--exclude", "--", "serve"]),
        (false, true)
    );
    // After the separator they are the command's own.
    assert_eq!(waits(&["start", "--", "make", "--wake"]), (false, false));
    let refused = parse(&["start", "--wake", "--exclude", "--", "serve"]).unwrap_err();
    assert!(refused.contains("takes no --wake"), "{refused}");
}

#[test]
fn start_takes_up_to_four_distinct_ports() {
    let request = parse(&[
        "start",
        "--port",
        "5173",
        "--wake",
        "--port=3000",
        "--",
        "npm",
        "run",
        "dev",
    ])
    .unwrap();
    assert_eq!(
        request,
        Request::Start {
            name: None,
            ports: vec![5173, 3000],
            argv: vec!["npm".to_owned(), "run".to_owned(), "dev".to_owned()],
            waits: Waits {
                wake: true,
                ..Waits::default()
            },
        }
    );
    for bad in [
        vec!["start", "--port", "0", "--", "echo"],
        vec!["start", "--port", "65536", "--", "echo"],
        vec!["start", "--port", "abc", "--", "echo"],
        vec!["start", "--port", "80", "--port", "80", "--", "echo"],
        vec![
            "start", "--port", "1024", "--port", "1025", "--port", "1026", "--port", "1027",
            "--port", "1028", "--", "echo",
        ],
    ] {
        assert!(parse(&bad).is_err(), "{bad:?}");
    }
}

#[test]
fn only_job_start_with_a_port_is_model_only() {
    let command = JobCommand::new(Settings {
        max_log_bytes: 1024,
    });
    let words = |words: &[&str]| {
        words
            .iter()
            .map(|word| Some((*word).to_owned()))
            .collect::<Vec<_>>()
    };
    assert!(command.model_only(&words(&["start", "--port", "5173", "--", "npm"])));
    assert!(command.model_only(&words(&["start", "--port=5173", "--", "npm"])));
    assert!(command.model_only(&words(&["start", "--port"])));
    assert!(command.model_only(&words(&["start", "--unknown", "--port", "5173"])));
    assert!(!command.model_only(&words(&[
        "start", "--name", "x", "--", "npm", "--port", "5173"
    ])));
    assert!(!command.model_only(&words(&["list"])));
    assert!(command.model_only(&[Some("start".to_owned()), None]));
    assert!(!command.model_only(&words(&["start", "--name"])));
}
