//! `@reviewer` in what the owner types: the definitions as names, and what the main session,
//! which does the delegating, is told about the agents a line names.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    AgentInfo, Completion, CompletionKind, Completions, NameNote, NameSource, NamedLine, Reference,
    Result, SessionOps, agent_note_line,
};

use crate::command::listed;
use crate::pages;
use crate::render::{self, program_description};
use crate::start::Agents;

/// What stands above the agents a message names, for the model that reads it.
const NOTE_HEADER: &str = "The user's message names these agents, and you do the delegating. \
     Give each the part of the message meant for it, when that part is due, with what it needs to \
     know from this conversation. If the message has no task for one, take the task from the \
     conversation, or ask the user when there is none.";

/// The help of `agent start`, so that the model has its options without asking for them.
fn manual() -> String {
    format!(
        "This is what `agent start --help` prints:\n\n{}",
        pages::start()
    )
}

/// The definitions a session can start agents from, as names for `@`.
pub(crate) struct Mentions {
    agents: Arc<Agents>,
}

impl Mentions {
    pub(crate) fn new(agents: Arc<Agents>) -> Self {
        Self { agents }
    }

    /// Why no agent can start from the definition `name`, in words that are not its own.
    fn hindrance(&self, name: &str) -> Option<&'static str> {
        let definition = self.agents.catalog.find(name)?;
        self.agents
            .model_of(definition)
            .is_err()
            .then_some("its definition asks for a model that agents.models does not have")
    }
}

#[async_trait]
impl NameSource for Mentions {
    fn id(&self) -> &str {
        crate::PLUGIN_ID
    }

    fn holds(&self, name: &str, quoted: bool) -> bool {
        // A path is always a file's, so a file stays in reach when an agent has its name.
        !quoted && !name.contains(['/', '.']) && self.agents.has(name)
    }

    async fn complete(&self, typed: &str) -> Completions {
        let definitions = self.agents.catalog.definitions.iter();
        let rows = definitions
            .filter(|definition| definition.name.starts_with(typed))
            .filter(|definition| self.holds(&definition.name, false))
            .map(|definition| {
                Completion::new(&definition.name, &definition.description)
                    .with_kind(Some(CompletionKind::Agent))
            });
        let programs = self.agents.programs.iter();
        let programs = programs
            .filter(|program| program.name.as_str().starts_with(typed))
            .map(|program| {
                Completion::new(program.name.as_str(), program_description(program.name))
                    .with_kind(Some(CompletionKind::Agent))
            });
        Completions::new(rows.chain(programs).collect::<Vec<_>>())
    }

    async fn resolve(&self, _: &str) -> Result<Option<Reference>> {
        Ok(None)
    }

    async fn note(&self, line: &NamedLine, session: Arc<dyn SessionOps>) -> Option<NameNote> {
        let mut note = NOTE_HEADER.to_owned();
        for (name, times) in names(line) {
            let working = working(session.as_ref(), name).await.unwrap_or_default();
            let ids: Vec<&str> = working.iter().map(|info| info.id.as_str()).collect();
            let running = match ids.as_slice() {
                [] => "none is running".to_owned(),
                [id] => format!(
                    "agent {id} is running. To go on with its work, message it with: \
                     agent send {id} \"<message>\""
                ),
                [ids @ .., last] => format!(
                    "agents {} and {last} are running. To go on with the work of one, message \
                     it with: agent send <id> \"<message>\"",
                    ids.join(", ")
                ),
            };
            let start = match self.hindrance(name) {
                Some(why) => format!("No new one can start: {why}."),
                None => {
                    let wanted = match times {
                        1 => String::new(),
                        _ => format!(
                            "It is named {times} times, because the user wants {times} separate \
                             agents of it, each with its own part. "
                        ),
                    };
                    format!("{wanted}Start a new one with: agent start --agent {name} \"<task>\"")
                }
            };
            note.push('\n');
            note.push_str(&agent_note_line(name, &format!("{running}. {start}")));
        }
        Some(NameNote::new(note).with_manual(manual()))
    }
}

/// The agents `line` names, each once, in the order they come, with how often it does.
fn names(line: &NamedLine) -> Vec<(&str, usize)> {
    let mut names: Vec<(&str, usize)> = Vec::new();
    for held in &line.names {
        match names.iter_mut().find(|(name, _)| *name == held.name) {
            Some((_, times)) => *times += 1,
            None => names.push((&held.name, 1)),
        }
    }
    names
}

/// The agents `session` itself started from the definition `name` that have not ended.
async fn working(session: &dyn SessionOps, name: &str) -> Result<Vec<AgentInfo>> {
    let mut agents = listed(session, false).await?;
    agents.retain(|info| info.state.is_live() && render::definition(info) == Some(name));
    Ok(agents)
}

#[cfg(test)]
mod tests;
