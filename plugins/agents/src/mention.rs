//! `@reviewer` in what the owner types: the definitions as names, a line that goes straight
//! to an agent, and what the main session is told about the agents any other line names.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    AgentInfo, ChildHandle, Completion, CompletionKind, Completions, DirectLine, Error, NameSource,
    NamedLine, Reference, Result, SessionOps,
};

use crate::command::listed;
use crate::start::{Agents, Options};

/// What stands above the agents a message names, for the model that reads it.
const NOTE_HEADER: &str = "The owner's message names these agents. Give each the part of the \
     message meant for it, when that part is due.";

/// The definitions a session can start agents from, as names for `@`.
pub(crate) struct Mentions {
    agents: Arc<Agents>,
}

impl Mentions {
    pub(crate) fn new(agents: Arc<Agents>) -> Self {
        Self { agents }
    }

    /// Start an agent from the definition `name`, or tell the one at work from it.
    async fn give(
        &self,
        session: &dyn SessionOps,
        name: &str,
        words: &str,
        files: bool,
    ) -> Result<Option<DirectLine>> {
        let working = working(session, name).await?;
        if working.len() > 1 {
            return Ok(None);
        }
        if files {
            return Err(Error::Invalid(
                "An agent cannot be sent an attached file. Name its path instead".to_owned(),
            ));
        }
        if let [one] = working.as_slice()
            && let Some(agent) = session.agent(&one.id).await?
            && agent.send_if_working(words).await?.is_some()
        {
            return Ok(Some(taken(agent.as_ref(), false).await));
        }
        let options = Options {
            agent: Some(name.to_owned()),
            ..Options::default()
        };
        let agent = self
            .agents
            .start(session, options, words.to_owned(), false)
            .await?;
        let mut notes = agent.start_notes();
        notes.extend(self.agents.caution(session.agent_load()));
        let notes = notes.iter().map(|note| session.redact_text(note)).collect();
        Ok(Some(taken(agent.as_ref(), true).await.with_notes(notes)))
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
        !quoted && !name.contains(['/', '.']) && self.agents.catalog.find(name).is_some()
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
        Completions::new(rows.collect::<Vec<_>>())
    }

    async fn resolve(&self, _: &str) -> Result<Option<Reference>> {
        Ok(None)
    }

    async fn note(&self, line: &NamedLine, session: Arc<dyn SessionOps>) -> Option<String> {
        let mut note = NOTE_HEADER.to_owned();
        for (name, times) in names(line) {
            let working = working(session.as_ref(), name).await.unwrap_or_default();
            let ids: Vec<&str> = working.iter().map(|info| info.id.as_str()).collect();
            let said = match (ids.as_slice(), self.hindrance(name)) {
                ([], Some(why)) => format!("none is running, and none can start: {why}."),
                ([], None) => format!(
                    "none is running. Start one with: agent start --agent {name} \"<task>\""
                ),
                ([id], _) => {
                    format!("agent {id} is running. Message it with: agent send {id} \"<message>\"")
                }
                ([ids @ .., last], _) => format!(
                    "agents {} and {last} are running. Message one with: agent send <id> \
                     \"<message>\"",
                    ids.join(", ")
                ),
            };
            note.push_str(&format!("\n- @{name}: {said}"));
            if times > 1 && self.hindrance(name).is_none() {
                note.push_str(&format!(
                    " It is named {times} times, because the owner wants {times} separate \
                     agents of it, each with its own part. Start each new one with: agent start \
                     --agent {name} \"<task>\""
                ));
            }
        }
        Some(note)
    }

    async fn direct(
        &self,
        line: &NamedLine,
        session: Arc<dyn SessionOps>,
    ) -> Result<Option<DirectLine>> {
        // With a second name, also of the same agent, the words are not all for one.
        let [named] = line.names.as_slice() else {
            return Ok(None);
        };
        let name = named.name.as_str();
        let words = line.text.get(named.range.end..).unwrap_or_default().trim();
        if words.is_empty() {
            return Err(Error::Invalid(format!("Say what {name} should do")));
        }
        self.give(session.as_ref(), name, words, line.files).await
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
    agents.retain(|info| info.state.is_live() && info.definition.as_deref() == Some(name));
    Ok(agents)
}

async fn taken(agent: &dyn ChildHandle, started: bool) -> DirectLine {
    let info = agent.info().await;
    DirectLine::new(info.id, info.label, started)
}

#[cfg(test)]
mod tests;
