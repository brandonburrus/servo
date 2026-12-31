//! The definitions block of the system prompt: each one by name and description.

use async_trait::async_trait;
use servo_agent_sdk::{
    FoundProgram, ProgramPlace, PromptBlock, PromptContribution, PromptEntry, PromptEnv,
};

use crate::start::Agents;

/// After core's command index, which sits at 100: the index says `agent` exists and
/// this says what it can start.
const ORDER: i32 = 120;

/// The most of a description the prompt carries.
const DESCRIPTION_WORDS: usize = 60;

const INTRODUCTION: &str = "`agent start` takes `--agent <name>` with one of these definitions:";

/// The block, or nothing when there is no definition to name.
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
                let line = format!("- {}: {}", definition.name, brief(&definition.description));
                PromptEntry::line("agent definition", definition.name.to_string(), line)
            })
            .chain(allowed_programs(agents))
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

/// The programs that the owner lets work in this project. The model hears of
/// another one only when the owner names it.
fn allowed_programs(agents: &Agents) -> impl Iterator<Item = PromptEntry> {
    let allowed = agents
        .programs
        .iter()
        .filter(|program| program.allowed.is_some());
    allowed.map(|program| {
        let name = program.name.as_str();
        let line = format!("- {name}: {}", described(program));
        PromptEntry::line("agent definition", name.to_owned(), line)
    })
}

/// What `program` is, for the model.
fn described(program: &FoundProgram) -> String {
    let place = match program.allowed {
        Some(ProgramPlace::Worktree) => ", in a worktree of its own",
        _ => "",
    };
    format!(
        "{}, another coding agent, with the user's own sign-in and settings{place}. It takes no \
         --model, --effort, --read-only, --fork, or --max option.",
        program.name.title()
    )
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
            .then(|| PromptBlock::new(self.text.clone()).with_entries(self.entries.clone()))
    }
}

#[cfg(test)]
mod tests;
