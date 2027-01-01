//! The `agent` command, and what it shares with `/agents`.

use std::sync::Arc;

use async_trait::async_trait;
use futures::future::join_all;
use servo_agent_plugin_sdk::{
    AgentInfo, AgentSent, AgentState, ChildHandle, Command, CommandEffect, CommandIo, CommandSpec,
    Error, Invocation, Result, SessionOps,
};
use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::pages::{self, FIXED_OPTIONS, OPTIONS};
use crate::render;
use crate::start::{Agents, Options};
use crate::transcript::{self, View};

/// It says what agents are for in one sentence, and never when work is worth one: that is the
/// model's to decide.
const SUMMARY: &str = "Use to delegate work. Give a self-contained task to another session with \
     `agent start`. It works in its own context and reports its answer back here by itself.";

const USAGE: &str = "usage: agent start [options] \"<task>\"
       agent list  [--all] [--json]
       agent send  <id> \"<message>\"
       agent stop  <id>...
       agent transcript <id> [--tail N] [--full]";

const FIXED_USAGE: &str = "usage: agent start --agent <name> [options] \"<task>\"
       agent list  [--all] [--json]
       agent send  <id> \"<message>\"
       agent stop  <id>...
       agent transcript <id> [--tail N] [--full]";

/// What `--help` prints where only some agents can be started, as they are defined.
fn fixed_help() -> String {
    format!(
        "{FIXED_USAGE}

Run `agent <subcommand> --help` for one of them.

An agent is another session. It has its own conversation and one task, and its last
message is its answer. It does not see this conversation, so put everything it needs
into the task.

`agent start` prints the agent's id and returns at once. The answer reaches this
session by itself when the agent ends: at the next model request if a turn is
running, otherwise as a new turn. The task is one argument, or standard input when
there is no argument.

To wait for agents, you can safely end your turn: each answer starts a new one. To have
several answers arrive together, run `wake` first, with their ids or with
`--only agents`.

Options of start:
{FIXED_OPTIONS}

Exit codes: 0 on success, 2 when a command cannot be read or is refused, 1 for any
other failure."
    )
}

/// What `--help` prints.
fn help() -> String {
    format!(
        "{USAGE}

Run `agent <subcommand> --help` for one of them.

An agent is another session. It has its own conversation and one task, and its last
message is its answer.

`agent start` prints the agent's id and returns at once. The answer reaches this
session by itself when the agent ends: at the next model request if a turn is
running, otherwise as a new turn. The task is one argument, or standard input when
there is no argument.

To wait for agents, you can safely end your turn: each answer starts a new one. To have
several answers arrive together, run `wake` first, with their ids or with
`--only agents`. Never wait with `sleep`.

Options of start:
{OPTIONS}

An agent without --worktree works in the directory of this session and can change the
same files as everyone else there. Jobs and agents that an agent leaves running stop
when it ends, so a server it starts does not outlive it. An agent cannot ask the user
anything; one that needs a decision ends with the question.

A limited number of agents work at once and the others wait in a queue. A session whose
turn has ended while its agents work takes no place. One that polls, with `agent list`
in a loop, keeps its place, so end the turn instead.

`agent list` shows this session's agents, and with --all the ones below them too.
Agent 3's own agent 1 is called 3.1. `agent send` reaches a running agent at its next
model request, joins the task of a queued one, and starts a new turn in one that has
ended. `agent stop` stops agents and everything they started. `agent transcript`
prints an agent's messages, its commands with their output shortened, and the agents it
started: --tail N prints only the last N of those, and --full shortens nothing.

Exit codes: 0 on success, 2 when a command cannot be read or is refused, 1 for any
other failure."
    )
}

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
        let is_fixed = self.agents.is_fixed;
        let help = if is_fixed { fixed_help() } else { help() };
        pages::pages(is_fixed).into_iter().fold(
            CommandSpec::new("agent", SUMMARY, help),
            |spec, (name, help)| spec.with_subcommand(name, help),
        )
    }

    /// What a read-only session starts is read-only, and nothing else here writes.
    fn honors_read_only(&self) -> bool {
        true
    }

    /// A program works outside the sandbox, and nothing checks what it runs. So the model says
    /// itself what one is given, where it can be read beforehand.
    fn model_only(&self, argv: &[Option<String>]) -> bool {
        let word = |at: usize| argv.get(at).and_then(Option::as_deref);
        match word(0) {
            Some("send") => self.agents.may_have_program() && word(1) != Some("--help"),
            Some("start") => (1..argv.len()).any(|at| match word(at) {
                Some("--agent") if at + 1 < argv.len() => {
                    word(at + 1).is_none_or(|name| self.agents.program(name).is_some())
                        && !self.agents.programs.is_empty()
                }
                Some(option) => option
                    .strip_prefix("--agent=")
                    .is_some_and(|name| self.agents.program(name).is_some()),
                None => false,
            }),
            _ => false,
        }
    }

    fn has_model_only(&self) -> bool {
        !self.agents.programs.is_empty()
    }

    /// What puts a model to work acts, because an agent can change things and spends.
    /// The rest reads the session's own agents, holds back their answers, or stops
    /// them. A line that is refused prints how the command is used.
    async fn effect(&self, argv: &[String]) -> CommandEffect {
        if self.spec().subcommand_help(argv).is_some() {
            return CommandEffect::Session;
        }
        match self.read(argv) {
            Ok(Request::Start { .. } | Request::Send { .. }) => CommandEffect::Acts,
            Ok(Request::List { .. } | Request::Stop { .. } | Request::Transcript { .. }) => {
                CommandEffect::Session
            }
            Err(_) => match argv.first().map(String::as_str) {
                None | Some("--help" | "-h" | "list" | "wake" | "stop" | "transcript") => {
                    CommandEffect::Session
                }
                Some(_) => CommandEffect::Acts,
            },
        }
    }

    /// It does its work inside Servo, and what it starts is held to the session's own network.
    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let Some(session) = invocation.session.clone() else {
            say(io.stderr(), "agent: no session is hosting this command\n").await;
            return Ok(1);
        };
        let session = session.as_ref();
        let request = match self.read(&invocation.argv) {
            Ok(request) => request,
            Err(problem) => {
                let problem = session.redact_text(&problem);
                let usage = if self.agents.is_fixed {
                    FIXED_USAGE
                } else {
                    USAGE
                };
                say(io.stderr(), &format!("agent: {problem}\n{usage}\n")).await;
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
    /// What `argv` asks for. Options that nobody has here are refused when it is started.
    fn read(&self, argv: &[String]) -> std::result::Result<Request, String> {
        let request = parse(argv)?;
        if let Request::Start { options, .. } = &request
            && !self.agents.is_fixed
        {
            options.check()?;
        }
        Ok(request)
    }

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
                // The first start of a program waits for the user's word.
                let waits = invocation.pause_timeout();
                let agent = self.agents.start(session, options, task).await?;
                drop(waits);
                let id = agent.info().await.id;
                say(io.stdout(), &format!("{id}\n")).await;
                // Apart from the id, so that a script can keep what is printed.
                note(self.agents.start_notes(agent.as_ref()).await, session, io).await;
                if let Some(caution) = self.agents.caution(session.agent_load()) {
                    say(io.stderr(), &format!("caution: {caution}\n")).await;
                }
                Ok(0)
            }
            Request::List { all, json } => {
                let redact = |text: &str| session.redact_text(text);
                let agents = listed(session, all).await?;
                let mut out = String::new();
                for info in &agents {
                    out.push_str(&if json {
                        servo_agent_plugin_sdk::json::sorted(render::object(info, &redact))
                            .to_string()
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
                may_be_told(session, &id).await?;
                let sent = send(session, &id, &message).await?;
                say(io.stdout(), &format!("{sent}\n")).await;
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

/// Refuse to have an agent write for a session that may not. It can be older than what holds
/// the session.
async fn may_be_told(session: &dyn SessionOps, id: &str) -> Result<()> {
    if !session.read_only() || find(session, id).await?.info().await.read_only {
        return Ok(());
    }
    Err(Error::Invalid(format!(
        "agent {id} can change files, and this session can't now. Start another agent, which \
         only reads"
    )))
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

/// Stop the agents `ids` name and everything they started, and say how each stands.
/// Nothing is stopped when one of them is unknown.
pub(crate) async fn stop(session: &dyn SessionOps, ids: &[String]) -> Result<String> {
    let mut agents = Vec::with_capacity(ids.len());
    for id in ids {
        agents.push(find(session, id).await?);
    }
    // Together, because each one is given time to end.
    let ended = join_all(agents.iter().map(|agent| agent.stop())).await;
    let mut lines = Vec::new();
    for (agent, info) in agents.iter().zip(ended) {
        let info = info?;
        lines.push(format!("agent {} is {}", info.id, info.state));
        // Nobody else says where the work of one that is stopped is: it has no answer.
        if info.state == AgentState::Stopped {
            lines.extend(agent.wait().await?.notes);
        }
    }
    Ok(lines.join("\n"))
}

/// A parsed `agent` call.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    Start {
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
        "list" => parse_list(rest),
        "send" => match rest {
            [id, message] => Ok(Request::Send {
                id: id.clone(),
                message: message.clone(),
            }),
            _ => Err("agent send takes an id and a message in quotes".to_owned()),
        },
        // A conversation from before `wake` was a command has this form in it.
        "wake" => Err(format!(
            "agent wake is now the wake command; run: {}",
            match rest {
                [] => "wake --only agents".to_owned(),
                [selector] => match selector.as_str() {
                    "all" => "wake --only agents".to_owned(),
                    "any" => "wake any --only agents".to_owned(),
                    id => format!("wake {id}"),
                },
                ids => format!("wake {}", ids.join(" ")),
            }
        )),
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
