//! The `agent` command, and what it shares with `/agents`.

use std::sync::Arc;

use async_trait::async_trait;
use futures::future::join_all;
use servo_agent_sdk::{
    AgentInfo, AgentSent, AgentState, BackgroundEntryState, BackgroundKind, BackgroundWake,
    ChildHandle, Command, CommandEffect, CommandIo, CommandSpec, Error, Invocation, Result,
    SessionOps,
};
use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::render;
use crate::start::{Agents, Options};
use crate::transcript::{self, View};

/// Neutral on purpose: it says what the command does and never when to use an agent. How to
/// wait for one is the exception, because a session that sleeps for an agent pays for the
/// sleep, and one that picks `run` out of habit holds its turn open.
const SUMMARY: &str = "Start, follow, redirect, wake on, and stop agents: other sessions that \
     each work on one task in a conversation of their own and report their answer back to this \
     one (prefer `agent wake` over using `sleep`; prefer `start` over `run` for most uses; use \
     `run` to pipe the answer into another command).";

const USAGE: &str = "usage: agent start [options] \"<task>\"
       agent run   [options] \"<task>\"
       agent list  [--all] [--json]
       agent send  <id> \"<message>\"
       agent wake  [all | any | <id>]
       agent stop  <id>...
       agent transcript <id> [--tail N] [--full]";

/// What `--help` prints after the usage.
const HELP: &str =
    "An agent is another session. It has its own conversation and one task, and its last
message is its answer.

`agent start` prints the agent's id and returns at once. The answer reaches this
session by itself when the agent ends: at the next model request if a turn is
running, otherwise as a new turn. `agent run` waits for the agent and prints the
answer instead, and the shell's timeout does not run while it waits. The task is one
argument, or standard input when there is no argument.

Prefer `agent start` over `agent run` for most uses. Use `agent run` to pipe the answer
into another command.

Prefer `agent wake` over `sleep` when you have to wait for an agent. It does not block:
it says which agents have to end before an answer starts a new turn, and you end this
turn to wait. With no selector or `all`, that is every agent now queued or working, so
their answers arrive together. With an id it is that one, and with `any` each answer
starts a turn of its own, as without a wake. A turn that is still running reads every
answer that is there. An agent that has already ended has its state printed instead.

Options of start and run:
  --agent <name>            use an agent definition
  --name <label>            what lists call it; the definition's name by default
  --model <provider/model>  the model it asks
  --effort <level>          its reasoning effort
  --worktree                work in a git worktree of its own, on its own branch
  --read-only               no write access to the project
  --fork                    start with a copy of this conversation; not with --agent,
                            --model, or --effort
  --max-requests <n>        how many model requests it may make
  --max-tokens <n>          how many input and output tokens it may use
  --max-cost <usd>          how much it may cost, in US dollars
Each limit covers the agent and every agent below it.

An agent without --worktree works in the directory of this session and can change the
same files as everyone else there. Jobs and agents that an agent leaves running stop
when it ends, so a server it starts does not outlive it. An agent cannot ask the owner
anything; one that needs a decision ends with the question.

A limited number of agents work at once and the others wait in a queue. A session that
is inside `agent run`, or whose turn has ended while its agents work, takes no place.
One that polls, with `agent list` in a loop, keeps its place, so to wait, end the turn
after `agent wake` or use `agent run`.

`agent list` shows this session's agents, and with --all the ones below them too.
Agent 3's own agent 1 is called 3.1. `agent send` reaches a running agent at its next
model request, joins the task of a queued one, and starts a new turn in one that has
ended. `agent stop` stops agents and everything they started. `agent transcript`
prints an agent's messages, its commands with their output shortened, and the agents it
started: --tail N prints only the last N of those, and --full shortens nothing.

Exit codes: 0 on success, 2 when a command cannot be read or is refused, 1 for any
other failure. `agent run` also exits 1 when its agent failed or was stopped, and 4
when a limit ended it.";

/// The exit code of `agent run` when a limit ended its agent.
const LIMITED: i32 = 4;

/// The model-facing `agent` command.
pub(crate) struct AgentCommand {
    agents: Arc<Agents>,
}

impl AgentCommand {
    pub(crate) fn new(agents: Arc<Agents>) -> Self {
        Self { agents }
    }
}

#[async_trait]
impl Command for AgentCommand {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("agent", SUMMARY, format!("{USAGE}\n\n{HELP}"))
    }

    /// What a read-only session starts is read-only, and nothing else here writes.
    fn honors_read_only(&self) -> bool {
        true
    }

    /// What puts a model to work acts, because an agent can change things and spends.
    /// The rest reads the session's own agents, holds back their answers, or stops
    /// them. A line that is refused prints how the command is used.
    async fn effect(&self, argv: &[String]) -> CommandEffect {
        match parse(argv) {
            Ok(Request::Start { .. } | Request::Run { .. } | Request::Send { .. }) => {
                CommandEffect::Acts
            }
            Ok(
                Request::List { .. }
                | Request::Wake { .. }
                | Request::Stop { .. }
                | Request::Transcript { .. },
            ) => CommandEffect::Session,
            Err(_) => match argv.first().map(String::as_str) {
                None | Some("--help" | "-h" | "list" | "wake" | "stop" | "transcript") => {
                    CommandEffect::Session
                }
                Some(_) => CommandEffect::Acts,
            },
        }
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let Some(session) = invocation.session.clone() else {
            say(io.stderr(), "agent: no session is hosting this command\n").await;
            return Ok(1);
        };
        let session = session.as_ref();
        let request = match parse(&invocation.argv) {
            Ok(request) => request,
            Err(problem) => {
                let problem = session.redact_text(&problem);
                say(io.stderr(), &format!("agent: {problem}\n{USAGE}\n")).await;
                return Ok(2);
            }
        };
        match self.answer(request, session, &invocation, &mut io).await {
            Ok(code) => Ok(code),
            Err(error) => {
                let message = session.redact_text(error.message());
                say(io.stderr(), &format!("agent: {message}\n")).await;
                Ok(exit_code(&error))
            }
        }
    }
}

/// A refusal is told from a failure by its kind: `Invalid` is what was turned down
/// before anything happened, and `Locked` is a session another process has.
fn exit_code(error: &Error) -> i32 {
    match error {
        Error::Invalid(_) | Error::Locked(_) => 2,
        _ => 1,
    }
}

impl AgentCommand {
    async fn answer(
        &self,
        request: Request,
        session: &dyn SessionOps,
        invocation: &Invocation,
        io: &mut CommandIo,
    ) -> Result<i32> {
        match request {
            Request::Start { options, task } => {
                let task = task_from(task, invocation)?;
                let agent = self.agents.start(session, options, task, false).await?;
                let id = agent.info().await.id;
                say(io.stdout(), &format!("{id}\n")).await;
                // Apart from the id, so that a script can keep what is printed.
                note(agent.start_notes(), session, io).await;
                if let Some(caution) = self.agents.caution(session.agent_load()) {
                    say(io.stderr(), &format!("caution: {caution}\n")).await;
                }
                Ok(0)
            }
            Request::Run { options, task } => {
                let task = task_from(task, invocation)?;
                let agent = self.agents.start(session, options, task, true).await?;
                note(agent.start_notes(), session, io).await;
                run(agent.as_ref(), session, invocation, io).await
            }
            Request::List { all, json } => {
                let redact = |text: &str| session.redact_text(text);
                let agents = listed(session, all).await?;
                let mut out = String::new();
                for info in &agents {
                    out.push_str(&if json {
                        servo_agent_sdk::json::sorted(render::object(info, &redact)).to_string()
                    } else {
                        render::line(info, render::now_ms(), &redact)
                    });
                    out.push('\n');
                }
                if agents.is_empty() && !json {
                    out.push_str("no agents\n");
                }
                say(io.stdout(), &out).await;
                Ok(0)
            }
            Request::Send { id, message } => {
                let sent = send(session, &id, &message).await?;
                say(io.stdout(), &format!("{sent}\n")).await;
                Ok(0)
            }
            Request::Wake { selector } => {
                let armed = wake(session, selector).await?;
                say(io.stdout(), &format!("{armed}\n")).await;
                Ok(0)
            }
            Request::Stop { ids } => {
                let stopped = stop(session, &ids).await?;
                say(io.stdout(), &format!("{stopped}\n")).await;
                Ok(0)
            }
            Request::Transcript { id, view } => {
                let redact = |text: &str| session.redact_text(text);
                let events = find(session, &id).await?.events().await?;
                let text = if events.is_empty() {
                    format!("agent {id} has not started yet\n")
                } else {
                    transcript::render(&id, &events, view, &redact)
                };
                say(io.stdout(), &text).await;
                Ok(0)
            }
        }
    }
}

/// Print what Servo has to say about an agent, apart from what a script keeps.
async fn note(notes: Vec<String>, session: &dyn SessionOps, io: &mut CommandIo) {
    for note in notes {
        say(io.stderr(), &format!("{}\n", session.redact_text(&note))).await;
    }
}

/// Wait for `agent` and print its answer.
async fn run(
    agent: &dyn ChildHandle,
    session: &dyn SessionOps,
    invocation: &Invocation,
    io: &mut CommandIo,
) -> Result<i32> {
    // An agent takes as long as it takes. The limit on the call is for a command that
    // hangs, and this one ends when the agent does.
    let paused = invocation.pause_timeout();
    let ended = invocation.cancel.run_until_cancelled(agent.wait()).await;
    drop(paused);
    let Some(outcome) = ended else {
        // Nobody is left to read what it would answer.
        let info = agent.stop().await?;
        return Err(Error::Other(format!(
            "agent {} was stopped because this call was interrupted",
            info.id
        )));
    };
    let outcome = outcome?;
    if let Some(answer) = &outcome.answer {
        let answer = session.redact_text(answer.trim_end());
        say(io.stdout(), &format!("{answer}\n")).await;
    }
    note(outcome.notes, session, io).await;
    if !outcome.files.is_empty() {
        let redact = |text: &str| session.redact_text(text);
        let files: Vec<String> = outcome
            .files
            .iter()
            .map(|file| render::one_line(file, &redact))
            .collect();
        let files = format!("Files changed:\n{}\n", files.join("\n"));
        say(io.stderr(), &files).await;
    }
    let info = &outcome.info;
    let (verb, code) = match info.state {
        AgentState::Finished if outcome.answer.is_some() => return Ok(0),
        AgentState::Finished => ("finished without an answer", 0),
        AgentState::Limited => ("was stopped by a limit", LIMITED),
        AgentState::Failed => ("failed", 1),
        AgentState::Interrupted => ("was cut off", 1),
        _ => ("was stopped", 1),
    };
    let reason = info.reason.as_deref().map_or_else(String::new, |reason| {
        format!(": {}", session.redact_text(reason))
    });
    say(
        io.stderr(),
        &format!("agent: agent {} {verb}{reason}\n", info.id),
    )
    .await;
    Ok(code)
}

/// The task, from the argument or else from standard input.
fn task_from(task: Option<String>, invocation: &Invocation) -> Result<String> {
    let task = match (task, &invocation.stdin) {
        (Some(task), _) => task,
        (None, Some(stdin)) => String::from_utf8(stdin.clone()).map_err(|_| {
            Error::Invalid("the task on standard input is not UTF-8 text".to_owned())
        })?,
        (None, None) => String::new(),
    };
    let task = task.trim();
    if task.is_empty() {
        return Err(Error::Invalid(
            "an agent needs a task, as one argument or on standard input".to_owned(),
        ));
    }
    Ok(task.to_owned())
}

/// The session's agents, and with `all` everything below them.
pub(crate) async fn listed(session: &dyn SessionOps, all: bool) -> Result<Vec<AgentInfo>> {
    let mut agents = session.agents().await?;
    agents.retain(|info| all || !info.id.contains('.'));
    Ok(agents)
}

/// The agent the session calls `id`. The refusal names the ones it has.
async fn find(session: &dyn SessionOps, id: &str) -> Result<Arc<dyn ChildHandle>> {
    if let Some(agent) = session.agent(id).await? {
        return Ok(agent);
    }
    let redact = |text: &str| session.redact_text(text);
    let known: Vec<String> = listed(session, false)
        .await?
        .iter()
        .map(|info| {
            let label = render::one_line(&info.label, &redact);
            format!("{} ({label}, {})", info.id, info.state)
        })
        .collect();
    Err(Error::Invalid(if known.is_empty() {
        format!("no agent is called {id}, and this session has none")
    } else {
        format!(
            "no agent is called {id}; this session has {}",
            known.join(", ")
        )
    }))
}

/// Send `message` to agent `id`, and say what that did.
pub(crate) async fn send(session: &dyn SessionOps, id: &str, message: &str) -> Result<String> {
    let sent = find(session, id).await?.send(message).await?;
    Ok(match sent {
        AgentSent::Queued => format!("agent {id} is queued; the message was added to its task"),
        AgentSent::Delivered => {
            format!("agent {id} is running; it reads the message at its next model request")
        }
        _ => format!("agent {id} had ended; the message starts a new turn"),
    })
}

/// Say which agents have to end before an answer starts a turn, and name them.
async fn wake(session: &dyn SessionOps, selector: BackgroundWake) -> Result<String> {
    if let BackgroundWake::Job(id) = &selector {
        find(session, id).await?;
        if let Some((starter, _)) = id.rsplit_once('.') {
            return Err(Error::Invalid(format!(
                "agent {id} reports to agent {starter}, which started it; wake on an agent of \
                 this session"
            )));
        }
    }
    let background = session
        .background()
        .ok_or_else(|| Error::Other("this session has no host that could wake it".to_owned()))?;
    let entries = background.wake_entries(selector).await?;
    let mut ended = None;
    let mut armed = Vec::new();
    for entry in entries {
        match entry.state {
            BackgroundEntryState::Agent(state) if state.is_live() => {
                armed.push(format!("agent {}", entry.id));
            }
            BackgroundEntryState::Agent(state) => {
                ended = Some(format!("agent {} is {state}", entry.id));
            }
            _ => {}
        }
    }
    Ok(match ended {
        _ if !armed.is_empty() => format!("wake armed for {}", armed.join(", ")),
        Some(ended) => ended,
        None => "no agents are running".to_owned(),
    })
}

/// Stop the agents `ids` name and everything they started, and say how each stands.
/// Nothing is stopped when one of them is unknown.
pub(crate) async fn stop(session: &dyn SessionOps, ids: &[String]) -> Result<String> {
    let mut agents = Vec::with_capacity(ids.len());
    for id in ids {
        agents.push(find(session, id).await?);
    }
    // Together, because each one is given time to end.
    let ended = join_all(agents.iter().map(|agent| agent.stop())).await;
    let lines = ended
        .into_iter()
        .map(|info| info.map(|info| format!("agent {} is {}", info.id, info.state)))
        .collect::<Result<Vec<_>>>()?;
    Ok(lines.join("\n"))
}

/// A parsed `agent` call.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    Start {
        options: Options,
        task: Option<String>,
    },
    Run {
        options: Options,
        task: Option<String>,
    },
    List {
        all: bool,
        json: bool,
    },
    Send {
        id: String,
        message: String,
    },
    Wake {
        selector: BackgroundWake,
    },
    Stop {
        ids: Vec<String>,
    },
    Transcript {
        id: String,
        view: View,
    },
}

fn parse(argv: &[String]) -> std::result::Result<Request, String> {
    let Some((verb, rest)) = argv.split_first() else {
        return Err("expected a subcommand".to_owned());
    };
    match verb.as_str() {
        "start" => {
            let (options, task) = parse_start(rest)?;
            Ok(Request::Start { options, task })
        }
        "run" => {
            let (options, task) = parse_start(rest)?;
            Ok(Request::Run { options, task })
        }
        "list" => parse_list(rest),
        "send" => match rest {
            [id, message] => Ok(Request::Send {
                id: id.clone(),
                message: message.clone(),
            }),
            _ => Err("agent send takes an id and a message in quotes".to_owned()),
        },
        "wake" => match rest {
            [] => Ok(BackgroundWake::AllOf(BackgroundKind::Agent)),
            [selector] => match selector.as_str() {
                "all" => Ok(BackgroundWake::AllOf(BackgroundKind::Agent)),
                "any" => Ok(BackgroundWake::AnyOf(BackgroundKind::Agent)),
                option if option.starts_with('-') => Err(format!("unknown option {option}")),
                id => Ok(BackgroundWake::Job(id.to_owned())),
            },
            _ => Err("agent wake takes all, any, or one id".to_owned()),
        }
        .map(|selector| Request::Wake { selector }),
        "stop" => Ok(Request::Stop {
            ids: parse_ids(rest)?,
        }),
        "transcript" => parse_transcript(rest),
        other => Err(format!("unknown subcommand {other}")),
    }
}

fn parse_start(args: &[String]) -> std::result::Result<(Options, Option<String>), String> {
    let mut options = Options::default();
    let mut task = None;
    let mut only_task = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        // A task may well start with a dash, as a list does, but not be one word.
        let option =
            arg.starts_with("--") || (arg.starts_with('-') && !arg.contains(char::is_whitespace));
        if only_task || !option {
            if task.replace(arg.clone()).is_some() {
                return Err("the task is one argument; put it in quotes".to_owned());
            }
        } else if arg == "--" {
            only_task = true;
        } else {
            options.take(arg, || args.next().cloned())?;
        }
    }
    options.check()?;
    Ok((options, task))
}

fn parse_list(args: &[String]) -> std::result::Result<Request, String> {
    let (mut all, mut json) = (false, false);
    for arg in args {
        match arg.as_str() {
            "--all" => all = true,
            "--json" => json = true,
            other => return Err(format!("agent list does not take {other}")),
        }
    }
    Ok(Request::List { all, json })
}

pub(crate) fn parse_ids(args: &[String]) -> std::result::Result<Vec<String>, String> {
    if let Some(option) = args.iter().find(|arg| arg.starts_with('-')) {
        return Err(format!("unknown option {option}"));
    }
    if args.is_empty() {
        return Err("stop needs the id of an agent".to_owned());
    }
    Ok(args.to_vec())
}

fn parse_transcript(args: &[String]) -> std::result::Result<Request, String> {
    let mut id = None;
    let mut view = View::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--full" {
            view.full = true;
        } else if arg == "--tail" || arg.starts_with("--tail=") {
            let value = match arg.strip_prefix("--tail=") {
                Some(value) => Some(value),
                None => args.next().map(String::as_str),
            };
            let entries = value.and_then(|value| value.parse().ok());
            view.tail = Some(entries.ok_or("--tail needs a whole number of entries")?);
        } else if arg.starts_with('-') {
            return Err(format!("unknown option {arg}"));
        } else if id.replace(arg.clone()).is_some() {
            return Err("agent transcript takes one id".to_owned());
        }
    }
    Ok(Request::Transcript {
        id: id.ok_or("agent transcript needs the id of an agent")?,
        view,
    })
}

async fn say(out: &mut (dyn AsyncWrite + Send + Unpin), text: &str) {
    let _ = out.write_all(text.as_bytes()).await;
}

#[cfg(test)]
mod tests;
