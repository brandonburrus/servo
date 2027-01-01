//! The definitions block of the system prompt: each one by name and description.

use async_trait::async_trait;
use servo_agent_plugin_sdk::{PromptBlock, PromptContribution, PromptEntry, PromptEnv, brief};

use crate::start::Agents;

/// After core's command index, which sits at 100: the index says `agent` exists and
/// this says what it can start.
const ORDER: i32 = 120;

/// The most of a description the prompt carries.
const DESCRIPTION_WORDS: usize = 60;

const INTRODUCTION: &str = "`agent start` takes `--agent <name>` with one of these definitions:";
/// The same where nothing else can be started.
const ONLY_THESE: &str = "`agent start` needs `--agent <name>` with one of these agents:";

/// The block, or nothing when there is no definition to name. Claude Code and Codex are not
/// in it: the model hears of them only when the user names one.
#[derive(Debug)]
pub(crate) struct DefinitionIndex {
    text: String,
    entries: Vec<PromptEntry>,
}

impl DefinitionIndex {
    pub(crate) fn new(agents: &Agents) -> Option<Self> {
        let entries: Vec<PromptEntry> = agents
            .catalog
            .definitions
            .iter()
            .map(|definition| {
                let line = format!(
                    "- {}: {}",
                    definition.name,
                    brief(&definition.description, DESCRIPTION_WORDS)
                );
                PromptEntry::line("agent definition", definition.name.to_string(), line)
            })
            .collect();
        if entries.is_empty() {
            return None;
        }
        let introduction = if agents.is_fixed {
            ONLY_THESE
        } else {
            INTRODUCTION
        };
        let lines: Vec<&str> = entries.iter().map(|entry| entry.text.as_str()).collect();
        Some(Self {
            text: format!("{introduction}\n\n{}", lines.join("\n")),
            entries,
        })
    }
}

#[async_trait]
impl PromptContribution for DefinitionIndex {
    fn id(&self) -> &'static str {
        "definitions"
    }

    fn order(&self) -> i32 {
        ORDER
    }

    async fn render(&self, env: &PromptEnv) -> Option<PromptBlock> {
        env.offers("agent")
            .then(|| PromptBlock::new(self.text.clone()).with_entries(self.entries.clone()))
    }
}

#[cfg(test)]
mod tests;
