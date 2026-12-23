use std::sync::Arc;

use servo_agent_sdk::{BackgroundStart, CallId};

use super::*;
use crate::hooks::tests::StubSession;
use crate::manager::tests::FakeBackground;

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

fn job() -> JobCommand {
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
        assert_eq!(job().starts(&words(&argv)), Some(begins), "{argv:?}");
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
        assert_eq!(job().starts(&words(&argv)), None, "{argv:?}");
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
            job().effect(&words(&argv)).await,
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
            job().effect(&words(&argv)).await,
            CommandEffect::Acts,
            "{argv:?}"
        );
    }
}

#[tokio::test]
async fn a_job_is_started_for_the_call_that_asked() {
    let temp = tempfile::tempdir().unwrap();
    let session = temp.path().join("session");
    let fake = Arc::new(FakeBackground::new(&session));
    let stub = Arc::new(StubSession {
        dir: session,
        background: fake.clone(),
    });
    let calls = [Some(CallId::from("call_7")), None];

    for call in &calls {
        let invocation = Invocation::new(
            words(&["start", "--name", "push", "--", "git", "push"]),
            temp.path().to_path_buf(),
        )
        .with_session(stub.clone())
        .with_call_id(call.clone());
        let io = CommandIo::new(tokio::io::sink(), tokio::io::sink());
        assert_eq!(job().invoke(invocation, io).await.unwrap(), 0);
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
        settled: vec![exited.clone()],
        unverified: vec![servo_agent_sdk::BackgroundUnverified::new(
            "3",
            "secret\nwhy",
        )],
    };
    assert_eq!(
        wake_output(outcome, &redact),
        "wake armed for 1\nexited 0\nunverified background job 3 was not armed: [redacted] why\n"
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
        wake_output(manager::WakeOutcome::NothingRunning, &redact),
        "no background jobs are running\n"
    );
}

#[test]
fn list_takes_no_arguments() {
    assert_eq!(parse(&["list"]).unwrap(), Request::List);
    assert!(parse(&["list", "x"]).is_err());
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
fn wake_refuses_extra_selectors_and_options() {
    for bad in [
        vec!["wake", "1", "2"],
        vec!["wake", "all", "1"],
        vec!["wake", "--bogus"],
        vec!["wake", "--timeout", "1"],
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
    assert_eq!(parse_slash_tokens(&[]).unwrap(), SlashRequest::List);
    assert_eq!(parse_slash_tokens(&["list"]).unwrap(), SlashRequest::List);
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
