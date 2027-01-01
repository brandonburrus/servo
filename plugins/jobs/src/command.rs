//! The `job` command and the argument parser `/jobs` shares with it.

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    BackgroundKind, Command, CommandEffect, CommandIo, CommandSpec, Invocation, Result,
};
use tokio::io::AsyncWriteExt;

use crate::agents;
use crate::manager::{self, Asked, Host, LogSelection, Waits};
use crate::pages;
use crate::render::{list_rows, noun, safe_text, status_label_with};
use crate::settings::Settings;

const SUMMARY: &str = "Run a command in the background, such as a server or a long build (use \
     this, not `nohup` or `&`), and list, read the log of, or kill background jobs.";

const HELP: &str =
    "usage: job start [--name NAME] [--wake | --exclude] [--port N]... -- <command...>
       job list [--only agents|commands]
       job logs <id> [--tail LINES] [--from BYTE]
       job kill <id>

Run `job <subcommand> --help` for one of them.

job runs commands as session-owned background jobs. A job outlives the command that
started it but belongs to this session: when the session ends, its jobs are stopped.

`job start` takes an exact argv after `--`; nothing is run through a shell unless you
invoke one yourself. It prints the job's id as soon as the process is started and does
not wait for it to finish. Every job gets a new id; ids are never reused.

Options of start:
  --name NAME    a label for `job list`
  --wake         also arm a wake for this job, as `wake <id>` does; you can then safely
                 end your turn
  --exclude      leave this job out of `wake all` and `wake any`; for one that runs until
                 it is stopped, such as a development server
  --port N       let this job listen on port N of this computer; up to 4 times. The
                 user is asked the first time, unless sandbox.network.listen has it

Without --wake, a job that ends does not wake you. Use `wake` to wait for jobs that are
already running, and prefer it over `sleep`. To wait until a server is ready, use
`wake <id> --on-output TEXT`. If an excluded job ends by itself, the next wake says so.

Each job writes merged standard output and error to a private log under the session.
`job logs` reads the last 200 lines by default; `--tail N` reads the last N lines and
`--from BYTE` reads from that byte offset onwards. The two flags cannot be combined. A
`--from` beyond the end of the log is refused with both offsets. The log has a size cap
and is marked truncated once output past the cap is discarded.

`job list` shows each job's id, name, status, kind, age, and log size, and whether it is
excluded or has a wake armed. Unverified jobs say why they could not be checked; they
are not reported as running or stopped.

`job kill` sends TERM, waits two seconds, then sends KILL to the job's process group. A
job that already ended is left alone.

An agent this session started is a job too, numbered with the others. `job list` shows
its label as its name, the kind `agent`, its state, and its age. `job kill` on an agent
is the same as `agent stop`. An agent has a conversation and not a log, so `job logs`
refuses one: read it with `agent transcript <id>`.

A run of a workflow is a job too, with the kind `workflow`. `job kill` on it is the same
as `workflow stop`, and `workflow show` says what it does.

A job's status is `running`, `exited N`, or `killed`. An agent's is `queued`, `running`,
`finished`, `failed`, `limited`, `stopped`, or `interrupted`.

Exit codes: 0 on success, 2 for bad usage, 1 for an unknown id, a refusal, or any other
failure.";

const USAGE: &str =
    "usage: job start [--name NAME] [--wake | --exclude] [--port N]... -- <command...>
       job list [--only agents|commands]
       job logs <id> [--tail LINES] [--from BYTE]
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
        pages::PAGES.into_iter().fold(
            CommandSpec::new("job", SUMMARY, HELP),
            |spec, (name, help)| spec.with_subcommand(name, help),
        )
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

    fn model_only(&self, argv: &[Option<String>]) -> bool {
        let Some(subcommand) = argv.first() else {
            return false;
        };
        let Some(subcommand) = subcommand.as_deref() else {
            return true;
        };
        if subcommand != "start" {
            return false;
        }
        let mut at = 1;
        while at < argv.len() {
            match argv[at].as_deref() {
                Some("--") => return false,
                Some("--port") | Some("--wake") | Some("--exclude") => {
                    if argv[at].as_deref() == Some("--port") {
                        return true;
                    }
                    at += 1;
                }
                Some("--name") => at += 2,
                Some(word) if word.starts_with("--port=") => return true,
                Some(word) if word.starts_with("--name=") => at += 1,
                Some(word) if word.starts_with('-') => at += 1,
                Some(_) => at += 1,
                None => return true,
            }
        }
        false
    }

    fn has_model_only(&self) -> bool {
        true
    }

    /// Only `start` runs something. The other verbs read or stop the session's
    /// own jobs, and a line that is refused prints how the command is used.
    async fn effect(&self, argv: &[String]) -> CommandEffect {
        if self.spec().subcommand_help(argv).is_some() {
            return CommandEffect::Session;
        }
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

    /// It does its work inside Servo, and what it starts is held to the session's own network.
    fn has_network(&self) -> bool {
        false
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
            Request::Start {
                name,
                ports,
                argv,
                waits,
            } => {
                let listen = if ports.is_empty() {
                    Ok(Vec::new())
                } else {
                    let shown = argv.join(" ");
                    let _paused = invocation.pause_timeout();
                    session
                        .grant_listen(
                            &ports,
                            &shown,
                            invocation.call_id.as_ref(),
                            &invocation.cancel,
                        )
                        .await
                };
                match listen {
                    Ok(listen) => match manager::start(
                        &host,
                        &argv,
                        name.as_deref(),
                        &invocation.cwd,
                        Asked {
                            origin: invocation.call_id.clone(),
                            waits,
                            listen,
                        },
                        self.settings.max_log_bytes,
                    )
                    .await
                    {
                        Ok(record) => Ok(format!("{}\n", session.redact_text(&record.id))),
                        Err(error) => Err(error),
                    },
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
                match agents::refuse_log(session.as_ref(), &id, &instead, "see workflow show").await
                {
                    Ok(()) => manager::logs(&host, &id, selection, &redact).await,
                    Err(error) => Err(error),
                }
            }
            Request::Kill { id } => match agents::stop(session.as_ref(), &id).await {
                Ok(Some((agent, left))) => {
                    let id = safe_text(&agent.id, &redact);
                    let mut said = format!("{} (the same as agent stop {id})\n", agent.state);
                    for line in left {
                        said.push_str(&line);
                        said.push('\n');
                    }
                    Ok(said)
                }
                Ok(None) if session.stop_job(&id, false).await? => {
                    Ok("stopped (the same as workflow stop)\n".to_owned())
                }
                Ok(None) => match manager::kill(&host, &id, invocation.call_id.as_ref()).await {
                    Ok(record) => Ok(format!(
                        "{}: {}\n",
                        safe_text(&record.id, &redact),
                        status_label_with(&record, &redact)
                    )),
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

/// A parsed `job` or `/jobs` request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Start {
        name: Option<String>,
        ports: Vec<u16>,
        argv: Vec<String>,
        waits: Waits,
    },
    List {
        only: Option<BackgroundKind>,
    },
    Logs {
        id: String,
        selection: LogSelection,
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
        // A conversation from before `wake` was a command has this form in it.
        "wake" => Err(format!(
            "job wake is now the wake command; run: {}",
            std::iter::once("wake")
                .chain(rest.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(" ")
        )),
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
    let mut ports = Vec::new();
    let mut waits = Waits::default();
    let mut index = 0;
    let mut separated = false;
    while index < args.len() {
        let token = &args[index];
        if token == "--" {
            separated = true;
            index += 1;
            break;
        }
        if token == "--wake" {
            waits.wake = true;
            index += 1;
        } else if token == "--exclude" {
            waits.exclude = true;
            index += 1;
        } else if token == "--port" || token.starts_with("--port=") {
            let value = if token == "--port" {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err("--port needs a port from 1 to 65535".to_owned());
                };
                value.clone()
            } else {
                token["--port=".len()..].to_owned()
            };
            let port = parse_port(&value)?;
            if ports.contains(&port) {
                return Err(format!("--port {port} may be given only once"));
            }
            if ports.len() >= servo_agent_plugin_sdk::MAX_LISTEN_PORTS {
                return Err(format!(
                    "a job may listen on at most {} ports",
                    servo_agent_plugin_sdk::MAX_LISTEN_PORTS
                ));
            }
            ports.push(port);
            index += 1;
        } else if token == "--name" {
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
    if waits.wake && waits.exclude {
        return Err(
            "--exclude is for a job that runs until it is stopped, so it takes no --wake"
                .to_owned(),
        );
    }
    Ok(Request::Start {
        name,
        ports,
        argv: argv.to_vec(),
        waits,
    })
}

fn parse_port(value: &str) -> std::result::Result<u16, String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("--port needs a port from 1 to 65535".to_owned());
    }
    let port: u16 = value
        .parse()
        .map_err(|_| "--port needs a port from 1 to 65535".to_owned())?;
    if port == 0 {
        return Err("--port needs a port from 1 to 65535".to_owned());
    }
    Ok(port)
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
