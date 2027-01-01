//! The block of the system prompt that names the workflows.

use async_trait::async_trait;
use servo_agent_plugin_sdk::{PromptBlock, PromptContribution, PromptEntry, PromptEnv, brief};

use crate::folder::Listed;
use crate::show;

/// After the index of commands, beside the definitions of agents.
const ORDER: i32 = 121;

/// The most of a description that it carries.
const DESCRIPTION_WORDS: usize = 60;

const INTRODUCTION: &str = "`workflow start <name> [input=value]...` runs one of these, one at a time, and \
     `workflow read <name>` prints its file:";

/// The block, or nothing where there is no workflow.
pub(crate) struct Index {
    text: String,
    entries: Vec<PromptEntry>,
}

impl Index {
    pub(crate) fn new(listed: &Listed) -> Option<Self> {
        let works = listed.found.iter().filter_map(|it| it.read.as_ref().ok());
        let entries: Vec<PromptEntry> = works
            .map(|workflow| {
                let inputs = match workflow.inputs.is_empty() {
                    true => String::new(),
                    false => format!(" ({})", show::inputs(workflow)),
                };
                let about = brief(&workflow.description, DESCRIPTION_WORDS);
                let line = format!("- {}{inputs}: {about}", workflow.name);
                PromptEntry::line("workflow", workflow.name.clone(), line)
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
impl PromptContribution for Index {
    fn id(&self) -> &'static str {
        "workflows"
    }

    fn order(&self) -> i32 {
        ORDER
    }

    /// An agent has no `workflow` that starts one, and neither has a step.
    async fn render(&self, env: &PromptEnv) -> Option<PromptBlock> {
        (!env.step && env.offers("workflow"))
            .then(|| PromptBlock::new(self.text.clone()).with_entries(self.entries.clone()))
    }
}
