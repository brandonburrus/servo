//! The `job` command and the argument parser `/jobs` shares with it.

use std::time::Duration;

use async_trait::async_trait;
use servo_agent_sdk::{Command, CommandIo, CommandSpec, Invocation, Result};
use tokio::io::AsyncWriteExt;

use crate::manager::{self, Host, LogSelection};
use crate::render::{render_rows, status_label};
use crate::settings::Settings;

const SUMMARY: &str = "Use when work should continue in the background or a previous background \
     job's status, output, or cleanup is needed; start, list, read logs, wait for, or kill \
     session jobs.";

const HELP: &str = "usage: job start [--name NAME] -- <command...>
       job list
       job logs <id> [--tail LINES] [--from BYTE]
       job wait <id> [--timeout SECONDS]
       job kill <id>

job runs commands as session-owned background jobs. A job outlives the command
that started it but belongs to this session: when the session ends, its jobs are
stopped. `job start` takes an exact argv after `--`; nothing is run through a shell
unless you invoke one yourself. It returns the job id as soon as the process is
started and does not wait for it to finish. `--name` gives the job a label for
`job list` and is optional.

Each job writes merged standard output and error to a private log under the session.
`job logs` reads the last 200 lines by default; `--tail N` reads the last N lines
and `--from BYTE` reads from that byte offset onwards. The two flags cannot be
combined. A `--from` beyond the end of the log is refused with both offsets. The
log has a size cap and is marked truncated once output past the cap is discarded.

`job list` shows each job's id, name, status, age, and log size. Unverified jobs say
why they could not be checked; they are not reported as running or stopped. `job
kill` sends TERM, waits two seconds, then sends KILL to the job's process group; a
job that already ended is left alone. `job wait` waits for a job to stop, or returns
its current status after `--timeout` seconds. An unverified job cannot be waited on.

Commands print job status as `running`, `exited N`, or `killed`. Starting a job with
a name that is empty or contains control characters, or with bad arguments, is a
usage error. An unknown job id or a refusal is an ordinary error.";

const USAGE: &str = "usage: job start [--name NAME] -- <command...>
       job list
       job logs <id> [--tail LINES] [--from BYTE]
       job wait <id> [--timeout SECONDS]
       job kill <id>";

/// The model-facing `job` command.
pub(crate) struct JobCommand {
    settings: Settings,
}

impl JobCommand {
    pub(crate) fn new(settings: Settings) -> Self {
        Self { settings }
    }
}

#[async_trait]
impl Command for JobCommand {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("job", SUMMARY, HELP)
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let request = match parse_command(&invocation.argv) {
            Ok(request) => request,
            Err(problem) => {
                let problem = match &invocation.session {
                    Some(session) => session.redact_text(&problem),
                    None => problem,
                };
                say(io.stderr(), &format!("job: {problem}\n{USAGE}\n")).await;
                return Ok(2);
            }
        };
        let Some(session) = invocation.session.clone() else {
            say(io.stderr(), "job: no session is hosting this command\n").await;
            return Ok(1);
        };
        let host = Host::for_session(session.as_ref());
        let result = match request {
            Request::Start { name, argv } => {
                match manager::start(
                    &host,
                    &argv,
                    name.as_deref(),
                    &invocation.cwd,
                    self.settings.max_log_bytes,
                )
                .await
                {
                    Ok(record) => Ok(format!("{}\n", session.redact_text(&record.id))),
                    Err(error) => Err(error),
                }
            }
            Request::List => match manager::list(&host).await {
                Ok(jobs) if jobs.is_empty() => Ok("no background jobs\n".to_owned()),
                Ok(jobs) => {
                    let redact = |text: &str| session.redact_text(text);
                    let rows = render_rows(&jobs, &redact);
                    let mut out = String::new();
                    for row in rows {
                        out.push_str(&row.plain_line());
                        out.push('\n');
                    }
                    Ok(out)
                }
                Err(error) => Err(error),
            },
            Request::Logs { id, selection } => {
                let redact = |text: &str| session.redact_text(text);
                manager::logs(&host, &id, selection, &redact).await
            }
            Request::Wait { id, timeout } => match manager::wait(&host, &id, timeout).await {
                Ok(record) => Ok(format!("{}\n", status_label(&record))),
                Err(error) => Err(error),
            },
            Request::Kill { id } => match manager::kill(&host, &id).await {
                Ok(record) => Ok(format!("{}\n", status_label(&record))),
                Err(error) => Err(error),
            },
        };
        match result {
            Ok(output) => {
                if !output.is_empty() {
                    say(io.stdout(), &output).await;
                }
                Ok(0)
            }
            Err(error) => {
                let message = session.redact_text(&error.to_string());
                say(io.stderr(), &format!("job: {message}\n")).await;
                Ok(1)
            }
        }
    }
}

/// A parsed `job` or `/jobs` request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Start {
        name: Option<String>,
        argv: Vec<String>,
    },
    List,
    Logs {
        id: String,
        selection: LogSelection,
    },
    Wait {
        id: String,
        timeout: Option<Duration>,
    },
    Kill {
        id: String,
    },
}

/// What `/jobs` accepts: only looking at and stopping jobs, never starting one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SlashRequest {
    List,
    Logs { id: String, selection: LogSelection },
    Kill { id: String },
}

pub(crate) fn parse_command(argv: &[String]) -> std::result::Result<Request, String> {
    let Some((subcommand, rest)) = argv.split_first() else {
        return Err("expected a subcommand".to_owned());
    };
    match subcommand.as_str() {
        "start" => parse_start(rest),
        "list" => {
            parse_list(rest)?;
            Ok(Request::List)
        }
        "logs" => {
            let (id, selection) = parse_logs(rest)?;
            Ok(Request::Logs { id, selection })
        }
        "wait" => {
            let (id, timeout) = parse_wait(rest)?;
            Ok(Request::Wait { id, timeout })
        }
        "kill" => Ok(Request::Kill {
            id: parse_kill(rest)?,
        }),
        other => Err(format!("unknown subcommand `{other}`")),
    }
}

pub(crate) fn parse_slash(args: &str) -> std::result::Result<SlashRequest, String> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let Some((subcommand, rest)) = tokens.split_first() else {
        return Ok(SlashRequest::List);
    };
    let rest: Vec<String> = rest.iter().map(|token| (*token).to_owned()).collect();
    match *subcommand {
        "list" => {
            parse_list(&rest)?;
            Ok(SlashRequest::List)
        }
        "logs" => {
            let (id, selection) = parse_logs(&rest)?;
            Ok(SlashRequest::Logs { id, selection })
        }
        "kill" => Ok(SlashRequest::Kill {
            id: parse_kill(&rest)?,
        }),
        "start" => Err(
            "`/jobs` does not start jobs; the model starts them with the `job start` command"
                .to_owned(),
        ),
        other => Err(format!(
            "`/jobs {other}` is not something it does; it takes `list`, `logs <id>`, or `kill <id>`"
        )),
    }
}

fn parse_list(args: &[String]) -> std::result::Result<(), String> {
    if args.is_empty() {
        Ok(())
    } else {
        Err("job list takes no arguments".to_owned())
    }
}

fn parse_start(args: &[String]) -> std::result::Result<Request, String> {
    let mut name = None;
    let mut index = 0;
    let mut separated = false;
    while index < args.len() {
        let token = &args[index];
        if token == "--" {
            separated = true;
            index += 1;
            break;
        }
        if token == "--name" {
            if name.is_some() {
                return Err("--name may be given only once".to_owned());
            }
            index += 1;
            let Some(value) = args.get(index) else {
                return Err("--name needs a value".to_owned());
            };
            name = Some(validate_name(value)?);
            index += 1;
        } else if let Some(value) = token.strip_prefix("--name=") {
            if name.is_some() {
                return Err("--name may be given only once".to_owned());
            }
            name = Some(validate_name(value)?);
            index += 1;
        } else if token.starts_with('-') {
            return Err(format!("unknown option `{token}` for job start"));
        } else {
            return Err("job start takes options, then `--`, then the command".to_owned());
        }
    }
    if !separated {
        return Err("job start needs `--` before the command".to_owned());
    }
    let argv = &args[index..];
    if argv.is_empty() {
        return Err("job start needs a command after `--`".to_owned());
    }
    Ok(Request::Start {
        name,
        argv: argv.to_vec(),
    })
}

fn validate_name(name: &str) -> std::result::Result<String, String> {
    if name.is_empty() {
        return Err("a job name cannot be empty".to_owned());
    }
    if name.chars().any(char::is_control) {
        return Err("a job name cannot contain control characters".to_owned());
    }
    Ok(name.to_owned())
}

fn parse_logs(args: &[String]) -> std::result::Result<(String, LogSelection), String> {
    let mut id: Option<String> = None;
    let mut tail: Option<usize> = None;
    let mut from: Option<u64> = None;
    let mut index = 0;
    while index < args.len() {
        let token = &args[index];
        if token == "--tail" {
            if tail.is_some() {
                return Err("--tail may be given only once".to_owned());
            }
            index += 1;
            let Some(value) = args.get(index) else {
                return Err("--tail needs a number of lines".to_owned());
            };
            tail = Some(parse_tail(value)?);
            index += 1;
        } else if let Some(value) = token.strip_prefix("--tail=") {
            if tail.is_some() {
                return Err("--tail may be given only once".to_owned());
            }
            tail = Some(parse_tail(value)?);
            index += 1;
        } else if token == "--from" {
            if from.is_some() {
                return Err("--from may be given only once".to_owned());
            }
            index += 1;
            let Some(value) = args.get(index) else {
                return Err("--from needs a byte offset".to_owned());
            };
            from = Some(parse_from(value)?);
            index += 1;
        } else if let Some(value) = token.strip_prefix("--from=") {
            if from.is_some() {
                return Err("--from may be given only once".to_owned());
            }
            from = Some(parse_from(value)?);
            index += 1;
        } else if token.starts_with('-') {
            return Err(format!("unknown option `{token}` for job logs"));
        } else if id.is_none() {
            id = Some(token.clone());
            index += 1;
        } else {
            return Err("job logs takes one job id".to_owned());
        }
    }
    let Some(id) = id else {
        return Err("job logs needs a job id".to_owned());
    };
    if tail.is_some() && from.is_some() {
        return Err("--tail and --from cannot be used together".to_owned());
    }
    let selection = match (tail, from) {
        (Some(lines), None) => LogSelection::Tail(lines),
        (None, Some(offset)) => LogSelection::From(offset),
        _ => LogSelection::Tail(manager::DEFAULT_TAIL_LINES),
    };
    Ok((id, selection))
}

fn parse_tail(value: &str) -> std::result::Result<usize, String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("--tail needs a whole number of lines from 0 upwards".to_owned());
    }
    value
        .parse::<usize>()
        .map_err(|_| "--tail is too large".to_owned())
}

fn parse_from(value: &str) -> std::result::Result<u64, String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("--from needs a whole byte offset from 0 upwards".to_owned());
    }
    value
        .parse::<u64>()
        .map_err(|_| "--from is too large".to_owned())
}

fn parse_wait(args: &[String]) -> std::result::Result<(String, Option<Duration>), String> {
    let mut id: Option<String> = None;
    let mut timeout: Option<Duration> = None;
    let mut timeout_given = false;
    let mut index = 0;
    while index < args.len() {
        let token = &args[index];
        if token == "--timeout" {
            if timeout_given {
                return Err("--timeout may be given only once".to_owned());
            }
            index += 1;
            let Some(value) = args.get(index) else {
                return Err("--timeout needs a number of seconds".to_owned());
            };
            timeout = Some(parse_timeout(value)?);
            timeout_given = true;
            index += 1;
        } else if let Some(value) = token.strip_prefix("--timeout=") {
            if timeout_given {
                return Err("--timeout may be given only once".to_owned());
            }
            timeout = Some(parse_timeout(value)?);
            timeout_given = true;
            index += 1;
        } else if token.starts_with('-') {
            return Err(format!("unknown option `{token}` for job wait"));
        } else if id.is_none() {
            id = Some(token.clone());
            index += 1;
        } else {
            return Err("job wait takes one job id".to_owned());
        }
    }
    let Some(id) = id else {
        return Err("job wait needs a job id".to_owned());
    };
    Ok((id, timeout))
}

fn parse_timeout(value: &str) -> std::result::Result<Duration, String> {
    let seconds: f64 = value
        .parse()
        .map_err(|_| "--timeout needs a non-negative finite number of seconds".to_owned())?;
    if !seconds.is_finite() || seconds < 0.0 {
        return Err("--timeout needs a non-negative finite number of seconds".to_owned());
    }
    Duration::try_from_secs_f64(seconds)
        .map_err(|_| "--timeout needs a non-negative finite number of seconds".to_owned())
}

fn parse_kill(args: &[String]) -> std::result::Result<String, String> {
    let mut id: Option<String> = None;
    for token in args {
        if token.starts_with('-') {
            return Err(format!("unknown option `{token}` for job kill"));
        }
        if id.is_some() {
            return Err("job kill takes one job id".to_owned());
        }
        id = Some(token.clone());
    }
    id.ok_or_else(|| "job kill needs a job id".to_owned())
}

async fn say(out: &mut (dyn tokio::io::AsyncWrite + Send + Unpin), text: &str) {
    let _ = out.write_all(text.as_bytes()).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> std::result::Result<Request, String> {
        parse_command(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
    }

    fn parse_slash_tokens(args: &[&str]) -> std::result::Result<SlashRequest, String> {
        parse_slash(&args.join(" "))
    }

    #[test]
    fn start_keeps_the_exact_argv_after_the_separator() {
        let request =
            parse(&["start", "--name", "build", "--", "sh", "-c", "echo --name"]).unwrap();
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
    fn list_takes_no_arguments() {
        assert_eq!(parse(&["list"]).unwrap(), Request::List);
        assert!(parse(&["list", "x"]).is_err());
        assert!(parse(&[]).is_err());
        assert!(parse(&["bogus"]).is_err());
    }

    #[test]
    fn logs_defaults_to_the_last_two_hundred_lines() {
        assert_eq!(
            parse(&["logs", "j1"]).unwrap(),
            Request::Logs {
                id: "j1".to_owned(),
                selection: LogSelection::Tail(200),
            }
        );
        assert_eq!(
            parse(&["logs", "--tail", "5", "j1"]).unwrap(),
            Request::Logs {
                id: "j1".to_owned(),
                selection: LogSelection::Tail(5),
            }
        );
        assert_eq!(
            parse(&["logs", "j1", "--tail=0"]).unwrap(),
            Request::Logs {
                id: "j1".to_owned(),
                selection: LogSelection::Tail(0),
            }
        );
        assert_eq!(
            parse(&["logs", "j1", "--from", "12"]).unwrap(),
            Request::Logs {
                id: "j1".to_owned(),
                selection: LogSelection::From(12),
            }
        );
        assert_eq!(
            parse(&["logs", "j1", "--from=0"]).unwrap(),
            Request::Logs {
                id: "j1".to_owned(),
                selection: LogSelection::From(0),
            }
        );
    }

    #[test]
    fn logs_refuses_bad_or_conflicting_arguments() {
        for bad in [
            vec!["logs"],
            vec!["logs", "j1", "j2"],
            vec!["logs", "j1", "--tail", "-1"],
            vec!["logs", "j1", "--tail", "x"],
            vec!["logs", "j1", "--tail"],
            vec!["logs", "j1", "--from", "-1"],
            vec!["logs", "j1", "--from", "1.5"],
            vec!["logs", "j1", "--from"],
            vec!["logs", "j1", "--from", "0", "--tail", "1"],
            vec!["logs", "j1", "--tail", "1", "--tail", "2"],
            vec!["logs", "j1", "--bogus"],
        ] {
            assert!(parse(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn wait_accepts_a_non_negative_finite_timeout_and_no_timeout() {
        assert_eq!(
            parse(&["wait", "j1"]).unwrap(),
            Request::Wait {
                id: "j1".to_owned(),
                timeout: None,
            }
        );
        assert_eq!(
            parse(&["wait", "j1", "--timeout", "0"]).unwrap(),
            Request::Wait {
                id: "j1".to_owned(),
                timeout: Some(Duration::ZERO),
            }
        );
        assert_eq!(
            parse(&["wait", "--timeout=1.5", "j1"]).unwrap(),
            Request::Wait {
                id: "j1".to_owned(),
                timeout: Some(Duration::from_millis(1500)),
            }
        );
    }

    #[test]
    fn wait_refuses_negative_non_finite_and_bad_timeouts() {
        for bad in [
            vec!["wait"],
            vec!["wait", "j1", "j2"],
            vec!["wait", "j1", "--timeout"],
            vec!["wait", "j1", "--timeout", "-1"],
            vec!["wait", "j1", "--timeout", "NaN"],
            vec!["wait", "j1", "--timeout", "inf"],
            vec!["wait", "j1", "--timeout", "x"],
            vec!["wait", "j1", "--timeout", "1", "--timeout", "2"],
            vec!["wait", "j1", "--bogus"],
        ] {
            assert!(parse(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn kill_takes_exactly_one_id() {
        assert_eq!(
            parse(&["kill", "j1"]).unwrap(),
            Request::Kill {
                id: "j1".to_owned(),
            }
        );
        for bad in [vec!["kill"], vec!["kill", "j1", "j2"], vec!["kill", "--x"]] {
            assert!(parse(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn slash_lists_by_default_and_never_starts() {
        assert_eq!(parse_slash_tokens(&[]).unwrap(), SlashRequest::List);
        assert_eq!(parse_slash_tokens(&["list"]).unwrap(), SlashRequest::List);
        assert_eq!(
            parse_slash_tokens(&["logs", "j1", "--tail", "4"]).unwrap(),
            SlashRequest::Logs {
                id: "j1".to_owned(),
                selection: LogSelection::Tail(4),
            }
        );
        assert_eq!(
            parse_slash_tokens(&["kill", "j1"]).unwrap(),
            SlashRequest::Kill {
                id: "j1".to_owned(),
            }
        );
        assert!(parse_slash_tokens(&["start", "--", "echo"]).is_err());
        assert!(parse_slash_tokens(&["list", "extra"]).is_err());
        assert!(parse_slash_tokens(&["bogus"]).is_err());
    }
}
