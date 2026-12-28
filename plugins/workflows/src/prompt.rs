//! The block of the system prompt that names the workflows.

use async_trait::async_trait;
use servo_agent_sdk::{PromptBlock, PromptContribution, PromptEnv};

use crate::folder::Listed;
use crate::show;

/// After the index of commands, beside the definitions of agents.
const ORDER: i32 = 121;

/// The most of a description that it carries.
const DESCRIPTION_WORDS: usize = 60;

const INTRODUCTION: &str =
    "`workflow start <name> [input=value]...` runs one of these, one at a time:";

/// The block, or nothing where there is no workflow.
pub(crate) struct Index {
    text: String,
}

impl Index {
    pub(crate) fn new(listed: &Listed) -> Option<Self> {
        let works = listed.found.iter().filter_map(|it| it.read.as_ref().ok());
        let lines: Vec<String> = works
            .map(|workflow| {
                let inputs = match workflow.inputs.is_empty() {
                    true => String::new(),
                    false => format!(" ({})", show::inputs(workflow)),
                };
                let about = brief(&workflow.description);
                format!("- {}{inputs}: {about}", workflow.name)
            })
            .collect();
        (!lines.is_empty()).then(|| Self {
            text: format!("{INTRODUCTION}\n\n{}", lines.join("\n")),
        })
    }
}

/// A description on one line, with `...` where it was cut.
fn brief(description: &str) -> String {
    let words: Vec<&str> = description.split_whitespace().collect();
    match words.get(..DESCRIPTION_WORDS) {
        Some(kept) if words.len() > DESCRIPTION_WORDS => format!("{}...", kept.join(" ")),
        _ => words.join(" "),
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
        (!env.step && env.offers("workflow")).then(|| PromptBlock::new(self.text.clone()))
    }
}
