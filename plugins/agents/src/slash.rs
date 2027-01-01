//! `/agents`: the owner's view of the session's agents, on a surface that does not
//! draw one of its own.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, Error, FrontendServices, HelpSection, NoticeKind, Result,
    SessionHandle, SlashCommand,
};

use crate::command::{listed, parse_ids, send, stop};
use crate::render::{self, DEFINITIONS_HEADER, TABLE_HEADER, one_line};
use crate::start::{Agents, Options};

const SUMMARY: &str = "List the agents working for this session, start one, message one, or stop \
     one.";
const USAGE: &str = "[list | start [options] <task> | send <id> <message> | stop <id>]";
const DETAILS: &str = "Lists, starts, messages, and stops this session's agents.\n\n\
     - `/agents` lists every agent below this session, those that agents started included, and \
     the definitions one can be started from, with their model, description, and commands\n\
     - `/agents start [options] <task>` starts one without the model; its answer arrives in the \
     conversation\n\
     - `/agents send <id> <message>` tells one something\n\
     - `/agents stop <id>` stops one and everything it started\n\
     - The model is told what you do here at its next request";

/// What the list says when it has nothing to show.
const NONE: &str = "No agents";

/// The `/agents` slash command.
pub(crate) struct AgentsSlash {
    agents: Arc<Agents>,
}

impl AgentsSlash {
    pub(crate) fn new(agents: Arc<Agents>) -> Self {
        Self { agents }
    }

    async fn answer(&self, request: Request, session: &dyn SessionHandle) -> Result<String> {
        match request {
            Request::List => self.list(session).await,
            Request::Start { options, task } => {
                let agent = self.agents.start(session, options, task).await?;
                let info = agent.info().await;
                let redact = |text: &str| session.redact_text(text);
                let label = one_line(&info.label, &redact);
                let mut said = format!("Started agent {} ({label})", info.id);
                for note in self.agents.start_notes(agent.as_ref()).await {
                    said.push_str(&format!("\n\n{}", session.redact_text(&note)));
                }
                if let Some(caution) = self.agents.caution(session.agent_load()) {
                    said.push_str(&format!("\n\n{caution}"));
                }
                Ok(said)
            }
            Request::Send { id, message } => send(session, &id, &message).await,
            Request::Stop { ids } => stop(session, &ids).await,
        }
    }

    async fn list(&self, session: &dyn SessionHandle) -> Result<String> {
        let redact = |text: &str| session.redact_text(text);
        let table = |header: &str, rows: Vec<String>| {
            (!rows.is_empty()).then(|| format!("{header}\n{}", rows.join("\n")))
        };
        let agents = listed(session, true).await?;
        let agents = agents
            .iter()
            .map(|info| render::table_row(info, render::now_ms(), &redact));
        let definitions = self.agents.catalog.definitions.iter().map(|definition| {
            // A short name nobody has set is shown as the file has it.
            let model = definition
                .model
                .as_deref()
                .map(|model| self.agents.placed(model).unwrap_or(model));
            render::definition_row(definition, model, &redact)
        });
        let tables: Vec<String> = [
            table(TABLE_HEADER, agents.collect()),
            table(
                DEFINITIONS_HEADER,
                definitions
                    .chain(self.agents.programs.iter().map(render::program_row))
                    .collect(),
            ),
        ]
        .into_iter()
        .flatten()
        .collect();
        Ok(match tables.is_empty() {
            true => NONE.to_owned(),
            false => tables.join("\n\n"),
        })
    }
}

#[async_trait]
impl SlashCommand for AgentsSlash {
    fn name(&self) -> &str {
        "agents"
    }

    fn summary(&self) -> &str {
        SUMMARY
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening agents")
            .with_form("start", "Starting an agent")
            .with_form("send", "Telling the agent")
            .with_form("stop", "Stopping {}")
    }

    fn opens(&self) -> bool {
        true
    }

    fn usage(&self) -> &str {
        USAGE
    }

    fn details(&self) -> &str {
        DETAILS
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        vec![
            CommandDoc::new("list", "List every agent below this session")
                .with_aliases(vec!["ls".to_owned()])
                .with_details("With no arguments, `/agents` does the same."),
            CommandDoc::new("start", "Start an agent")
                .with_usage("[options] <task>")
                .with_details(
                    "Everything after the options is the task, with no quotes needed. The options \
                     are those of the model's `agent start`: `--agent <name>`, `--name <label>`, \
                     `--model <provider/model>`, `--effort <level>`, `--worktree`, `--read-only`, \
                     `--fork`, `--max-requests <n>`, `--max-tokens <n>`, and `--max-cost <usd>`.",
                ),
            CommandDoc::new("send", "Tell an agent something")
                .with_usage("<id> <message>")
                .with_details(
                    "A running agent reads it at its next model request, a queued one gets it with \
                     its task, and one that has ended starts a new turn.",
                ),
            CommandDoc::new("stop", "Stop an agent and everything it started")
                .with_usage("<id>")
                .with_details("Takes several ids too. An agent that has ended is left as it is."),
        ]
    }

    fn help_section(&self) -> Option<HelpSection> {
        crate::help::section(&self.agents)
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let request = parse(args);
        let lists = matches!(request, Ok(Request::List));
        let answered = match request {
            Ok(request) => self.answer(request, session.as_ref()).await,
            Err(problem) => Err(Error::Invalid(problem)),
        };
        match answered {
            Ok(said) if lists && said != NONE => services.print(&said),
            Ok(said) => {
                services.done();
                services.notice(NoticeKind::Feedback, &said);
            }
            Err(error) => {
                services.notice(NoticeKind::Feedback, &session.redact_text(error.message()));
            }
        }
        Ok(())
    }
}

/// A parsed `/agents` line.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    List,
    Start { options: Options, task: String },
    Send { id: String, message: String },
    Stop { ids: Vec<String> },
}

fn parse(args: &str) -> std::result::Result<Request, String> {
    let (verb, rest) = word(args);
    match verb {
        "" => Ok(Request::List),
        "list" | "ls" if rest.is_empty() => Ok(Request::List),
        "list" | "ls" => Err("/agents list takes no arguments".to_owned()),
        "start" => parse_start(rest),
        "send" => {
            let (id, message) = word(rest);
            if message.is_empty() {
                return Err("/agents send takes an id and a message".to_owned());
            }
            Ok(Request::Send {
                id: id.to_owned(),
                message: message.to_owned(),
            })
        }
        "stop" => {
            let ids: Vec<String> = rest.split_whitespace().map(str::to_owned).collect();
            Ok(Request::Stop {
                ids: parse_ids(&ids)?,
            })
        }
        other => Err(format!(
            "/agents does not take {other}; it takes list, start, send, and stop"
        )),
    }
}

/// The options up to the first word that is not one. The task is the rest of the line
/// as it was typed, so it needs no quotes and may name an option itself. No shell reads
/// this line, so a quoted value would end at its first space and the rest of it would
/// start an agent as the task.
fn parse_start(args: &str) -> std::result::Result<Request, String> {
    let mut options = Options::default();
    let mut rest = args;
    loop {
        let (token, after) = word(rest);
        if !token.starts_with("--") {
            break;
        }
        rest = after;
        if token == "--" {
            break;
        }
        let opens = |value: &str| value.starts_with(['"', '\'']);
        let (name, value) = token.split_once('=').unwrap_or((token, ""));
        let mut quoted = opens(value);
        options.take(token, || {
            let (value, after) = word(rest);
            rest = after;
            quoted = opens(value);
            (!value.is_empty()).then(|| value.to_owned())
        })?;
        if quoted {
            return Err(format!("{name} takes one word here, without quotes"));
        }
    }
    options.check()?;
    if rest.is_empty() {
        return Err("/agents start needs a task".to_owned());
    }
    Ok(Request::Start {
        options,
        task: rest.to_owned(),
    })
}

/// The first word of `text`, and what follows it.
fn word(text: &str) -> (&str, &str) {
    let text = text.trim();
    match text.split_once(char::is_whitespace) {
        Some((word, rest)) => (word, rest.trim_start()),
        None => (text, ""),
    }
}

#[cfg(test)]
mod tests;
