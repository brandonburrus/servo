use super::*;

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
        unverified: vec![servo_agent_sdk::BackgroundUnverified {
            id: "3".to_owned(),
            reason: "secret\nwhy".to_owned(),
        }],
    };
    assert_eq!(
        wake_output(outcome, &redact),
        "wake armed for 1\nexited 0\nunverified background job `3` was not armed: [redacted] why\n"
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
