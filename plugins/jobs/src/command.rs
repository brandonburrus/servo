//! The `job` command and the argument parser `/jobs` shares with it.

use async_trait::async_trait;
use servo_agent_sdk::{
    BackgroundKind, BackgroundWake, Command, CommandEffect, CommandIo, CommandSpec, Invocation,
    Result,
};
use tokio::io::AsyncWriteExt;

use crate::agents;
use crate::manager::{self, Host, LogSelection};
use crate::render::{list_rows, noun, safe_text, status_label_with};
use crate::settings::Settings;

const SUMMARY: &str = "Use when work should continue in the background or a previous background \
     job's status, output, or cleanup is needed; start, list, read logs, wake on, or kill \
     session jobs, agents included (prefer background jobs over using `sleep`).";

const HELP: &str = "usage: job start [--name NAME] -- <command...>
       job list [--only agents|commands]
       job logs <id> [--tail LINES] [--from BYTE]
       job wake [all | any | <job-id>] [--only agents|commands]
       job kill <id>

Prefer a job and `job wake` over `sleep` when you have to wait for something.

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

`job list` shows each job's id, name, status, kind, age, and log size. Unverified jobs say
why they could not be checked; they are not reported as running or stopped. `job
kill` sends TERM, waits two seconds, then sends KILL to the job's process group; a
job that already ended is left alone. `job wake` does not block: with no selector or
`all` it asks the session to wake you when every running job stops, `any` when the
first one stops, and a job id when that job stops. A job that is already stopped
returns its final status immediately; a stopped job does not arm a wake. An
unverified job cannot be woken on. When woken, continue with `job list` and `job
logs`.

An agent this session started is a job too, numbered with the others. `job list`
shows its label as its name, the kind `agent`, its state, and its age. `--only agents`
or `--only commands` narrows `job list`, and `job wake` with `all` or `any`, to one
kind. An agent reports back when it ends whether or not you arm a wake; a command
does only when you do. `job kill` on an agent is the same as `agent stop`. An agent
has a conversation and not a log, so `job logs` refuses one: read it with `agent
transcript <id>`.

Commands print job status as `running`, `exited N`, or `killed`, and an agent's as
its state: `queued`, `running`, `finished`, `failed`, `limited`, `stopped`, or
`interrupted`. Starting a job with a name that is empty or contains control
characters, or with bad arguments, is a usage error. An unknown job id or a refusal
is an ordinary error.";

const USAGE: &str = "usage: job start [--name NAME] -- <command...>
       job list [--only agents|commands]
       job logs <id> [--tail LINES] [--from BYTE]
       job wake [all | any | <job-id>] [--only agents|commands]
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

    /// Read with the parser that runs the job, so an entry about the inner
    /// command holds for the words that would really start.
    fn starts(&self, argv: &[String]) -> Option<usize> {
        match parse_command(argv) {
            // The inner command is always the end of the line.
            Ok(Request::Start { argv: inner, .. }) => Some(argv.len() - inner.len()),
            _ => None,
        }
    }

    /// Only `start` runs something. The other verbs read or stop the session's
    /// own jobs, and a line that is refused prints how the command is used.
    async fn effect(&self, argv: &[String]) -> CommandEffect {
        match argv.first().map(String::as_str) {
            None | Some("--help" | "-h" | "list" | "logs" | "wake" | "kill") => {
                CommandEffect::Session
            }
            _ => CommandEffect::Acts,
        }
    }

    /// `job start` runs its command through the session's own executor, whose sandbox
    /// holds a read-only session to that, and nothing else here writes to the project.
    fn honors_read_only(&self) -> bool {
        true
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
        let redact = |text: &str| session.redact_text(text);
        let result = match request {
            Request::Start { name, argv } => {
                match manager::start(
                    &host,
                    &argv,
                    name.as_deref(),
                    &invocation.cwd,
                    invocation.call_id.clone(),
                    self.settings.max_log_bytes,
                )
                .await
                {
                    Ok(record) => Ok(format!("{}\n", session.redact_text(&record.id))),
                    Err(error) => Err(error),
                }
            }
            Request::List { only } => match list_rows(&host, only, &redact).await {
                Ok(rows) if rows.is_empty() => Ok(format!("no {}\n", noun(only))),
                Ok(rows) => {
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
                let instead = format!("read it with agent transcript {id}");
                match agents::refuse_log(session.as_ref(), &id, &instead).await {
                    Ok(()) => manager::logs(&host, &id, selection, &redact).await,
                    Err(error) => Err(error),
                }
            }
            Request::Wake { selector } => match manager::wake(&host, selector).await {
                Ok(outcome) => Ok(wake_output(outcome, &redact)),
                Err(error) => Err(error),
            },
            Request::Kill { id } => match agents::stop(session.as_ref(), &id).await {
                Ok(Some(agent)) => Ok(format!(
                    "{} (the same as agent stop {})\n",
                    agent.state,
                    safe_text(&agent.id, &redact)
                )),
                Ok(None) => match manager::kill(&host, &id, invocation.call_id.as_ref()).await {
                    Ok(record) => Ok(format!("{}\n", status_label_with(&record, &redact))),
                    Err(error) => Err(error),
                },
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

fn wake_output(
    outcome: manager::WakeOutcome,
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) -> String {
    let mut out = String::new();
    match outcome {
        manager::WakeOutcome::Armed {
            jobs,
            agents,
            settled,
            unverified,
        } => {
            let jobs = jobs
                .iter()
                .map(|id| safe_text(id, redact))
                .chain(
                    agents
                        .iter()
                        .map(|id| format!("agent {}", safe_text(id, redact))),
                )
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!("wake armed for {jobs}\n"));
            push_settled(&mut out, &settled, redact);
            push_unverified(&mut out, &unverified, redact);
        }
        manager::WakeOutcome::Settled { jobs, unverified } => {
            push_settled(&mut out, &jobs, redact);
            push_unverified(&mut out, &unverified, redact);
        }
        manager::WakeOutcome::AgentEnded(state) => out.push_str(&format!("{state}\n")),
        manager::WakeOutcome::NothingRunning(only) => {
            out.push_str(&format!("no {} are running\n", noun(only)));
        }
    }
    out
}

fn push_settled(
    out: &mut String,
    jobs: &[manager::Record],
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) {
    for record in jobs {
        out.push_str(&status_label_with(record, redact));
        out.push('\n');
    }
}

fn push_unverified(
    out: &mut String,
    items: &[servo_agent_sdk::BackgroundUnverified],
    redact: &(dyn Fn(&str) -> String + Send + Sync),
) {
    for item in items {
        let id = safe_text(&item.id, redact);
        let reason = safe_text(&item.reason, redact);
        if reason.is_empty() {
            out.push_str(&format!("unverified background job {id} was not armed\n"));
        } else {
            out.push_str(&format!(
                "unverified background job {id} was not armed: {reason}\n"
            ));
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
    List {
        only: Option<BackgroundKind>,
    },
    Logs {
        id: String,
        selection: LogSelection,
    },
    Wake {
        selector: BackgroundWake,
    },
    Kill {
        id: String,
    },
}

/// What `/jobs` accepts: only looking at and stopping jobs, never starting one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SlashRequest {
    /// The page of them, which stays up.
    Show,
    List,
    Logs {
        id: String,
        selection: LogSelection,
    },
    Kill {
        id: String,
    },
}

pub(crate) fn parse_command(argv: &[String]) -> std::result::Result<Request, String> {
    let Some((subcommand, rest)) = argv.split_first() else {
        return Err("expected a subcommand".to_owned());
    };
    match subcommand.as_str() {
        "start" => parse_start(rest),
        "list" => Ok(Request::List {
            only: parse_list(rest)?,
        }),
        "logs" => {
            let (id, selection) = parse_logs(rest)?;
            Ok(Request::Logs { id, selection })
        }
        "wake" => {
            let selector = parse_wake(rest)?;
            Ok(Request::Wake { selector })
        }
        "kill" => Ok(Request::Kill {
            id: parse_kill(rest)?,
        }),
        other => Err(format!("unknown subcommand {other}")),
    }
}

pub(crate) fn parse_slash(args: &str) -> std::result::Result<SlashRequest, String> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let Some((subcommand, rest)) = tokens.split_first() else {
        return Ok(SlashRequest::Show);
    };
    let rest: Vec<String> = rest.iter().map(|token| (*token).to_owned()).collect();
    match *subcommand {
        "list" if rest.is_empty() => Ok(SlashRequest::List),
        "list" => Err("/jobs list takes no arguments; agents are in /agents".to_owned()),
        "logs" => {
            let (id, selection) = parse_logs(&rest)?;
            Ok(SlashRequest::Logs { id, selection })
        }
        "kill" => Ok(SlashRequest::Kill {
            id: parse_kill(&rest)?,
        }),
        "start" => Err(
            "/jobs does not start jobs; the model starts them with the job start command"
                .to_owned(),
        ),
        other => Err(format!(
            "/jobs {other} is not something it does; it takes list, logs <id>, or kill <id>"
        )),
    }
}

fn parse_list(args: &[String]) -> std::result::Result<Option<BackgroundKind>, String> {
    let (only, rest) = take_only(args)?;
    if rest.is_empty() {
        Ok(only)
    } else {
        Err("job list takes only --only agents or --only commands".to_owned())
    }
}

/// Take `--only` out of `args`, and leave the rest in order.
fn take_only(
    args: &[String],
) -> std::result::Result<(Option<BackgroundKind>, Vec<&String>), String> {
    let mut only = None;
    let mut rest = Vec::new();
    let mut args = args.iter();
    while let Some(token) = args.next() {
        let value = if token == "--only" {
            args.next().map(String::as_str)
        } else if let Some(value) = token.strip_prefix("--only=") {
            Some(value)
        } else {
            rest.push(token);
            continue;
        };
        let kind = match value {
            Some("agents") => BackgroundKind::Agent,
            Some("commands") => BackgroundKind::Command,
            _ => return Err("--only takes agents or commands".to_owned()),
        };
        if only.replace(kind).is_some() {
            return Err("--only may be given only once".to_owned());
        }
    }
    Ok((only, rest))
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
            return Err(format!("unknown option {token} for job start"));
        } else {
            return Err("job start takes options, then --, then the command".to_owned());
        }
    }
    if !separated {
        return Err("job start needs -- before the command".to_owned());
    }
    let argv = &args[index..];
    if argv.is_empty() {
        return Err("job start needs a command after --".to_owned());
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
            return Err(format!("unknown option {token} for job logs"));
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

fn parse_wake(args: &[String]) -> std::result::Result<BackgroundWake, String> {
    let (only, rest) = take_only(args)?;
    let mut selector: Option<BackgroundWake> = None;
    for token in rest {
        if token.starts_with('-') {
            return Err(format!("unknown option {token} for job wake"));
        }
        if selector.is_some() {
            return Err("job wake takes at most one selector".to_owned());
        }
        selector = Some(match token.as_str() {
            "all" => BackgroundWake::All,
            "any" => BackgroundWake::Any,
            id => BackgroundWake::Job(id.to_owned()),
        });
    }
    match (selector.unwrap_or(BackgroundWake::All), only) {
        (selector, None) => Ok(selector),
        (BackgroundWake::All, Some(kind)) => Ok(BackgroundWake::AllOf(kind)),
        (BackgroundWake::Any, Some(kind)) => Ok(BackgroundWake::AnyOf(kind)),
        _ => Err("--only goes with all or any, not with a job id".to_owned()),
    }
}

fn parse_kill(args: &[String]) -> std::result::Result<String, String> {
    let mut id: Option<String> = None;
    for token in args {
        if token.starts_with('-') {
            return Err(format!("unknown option {token} for job kill"));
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
mod tests;
