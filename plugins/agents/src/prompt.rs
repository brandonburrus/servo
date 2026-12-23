//! The definitions block of the system prompt: each one by name and description.

use async_trait::async_trait;
use servo_agent_sdk::{PromptBlock, PromptContribution, PromptEnv};

use crate::catalog::Catalog;

/// After core's command index, which sits at 100: the index says `agent` exists and
/// this says what it can start.
const ORDER: i32 = 120;

/// The most of a description the prompt carries.
const DESCRIPTION_WORDS: usize = 60;

const INTRODUCTION: &str =
    "`agent start` and `agent run` take `--agent <name>` with one of these definitions:";

/// The block, or nothing when there is no definition to name.
#[derive(Debug)]
pub(crate) struct DefinitionIndex {
    text: String,
}

impl DefinitionIndex {
    pub(crate) fn new(catalog: &Catalog) -> Option<Self> {
        let lines: Vec<String> = catalog
            .definitions
            .iter()
            .map(|definition| format!("- {}: {}", definition.name, brief(&definition.description)))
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
impl PromptContribution for DefinitionIndex {
    fn id(&self) -> &'static str {
        "definitions"
    }

    fn order(&self) -> i32 {
        ORDER
    }

    async fn render(&self, env: &PromptEnv) -> Option<PromptBlock> {
        env.offers("agent")
            .then(|| PromptBlock::new(self.text.clone()))
    }
}

#[cfg(test)]
mod tests;
