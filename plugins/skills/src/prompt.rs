//! The skills block of the system prompt: each skill by name and description, and
//! nothing of its instructions.

use async_trait::async_trait;
use servo_agent_plugin_sdk::{PromptBlock, PromptContribution, PromptEntry, PromptEnv};

use crate::catalog::Catalog;
use crate::skill::one_line;

/// After core's command index, which sits at 100: the index says `skill` exists
/// and this says what it can load.
const ORDER: i32 = 110;

const INTRODUCTION: &str = "\
Skills are instructions for particular kinds of task. When a task matches one below, run
`skill <name>` before starting and follow it.";

/// The block, or nothing when there is no skill to name.
///
/// A skill that sets `disable-model-invocation` is left out: the model is told
/// about what it may load, and a description it must not act on is only noise.
#[derive(Debug)]
pub(crate) struct SkillsIndex {
    text: String,
    entries: Vec<PromptEntry>,
}

impl SkillsIndex {
    pub(crate) fn new(catalog: &Catalog) -> Option<Self> {
        let entries: Vec<PromptEntry> = catalog
            .skills
            .iter()
            .filter(|skill| skill.model_invocable)
            .map(|skill| {
                let line = format!("- {}: {}", skill.name, one_line(&skill.description));
                PromptEntry::line("skill", skill.name.to_string(), line)
            })
            .collect();
        if entries.is_empty() {
            return None;
        }
        let lines: Vec<&str> = entries.iter().map(|entry| entry.text.as_str()).collect();
        Some(Self {
            text: format!("{INTRODUCTION}\n\n{}", lines.join("\n")),
            entries,
        })
    }
}

#[async_trait]
impl PromptContribution for SkillsIndex {
    fn id(&self) -> &'static str {
        "index"
    }

    fn order(&self) -> i32 {
        ORDER
    }

    async fn render(&self, _: &PromptEnv) -> Option<PromptBlock> {
        Some(PromptBlock::new(self.text.clone()).with_entries(self.entries.clone()))
    }
}

#[cfg(test)]
mod tests;
