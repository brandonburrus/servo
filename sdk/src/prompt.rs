//! What a plugin adds to the system prompt.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::protocol::PromptEnv;

/// One instruction file loaded into the prompt, reported to hooks without contents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct InstructionSource {
    pub path: String,
    pub contribution: String,
    pub kind: String,
    pub bytes: u64,
    pub truncated: bool,
}

impl InstructionSource {
    /// A source read in full.
    #[must_use]
    pub fn new(
        path: impl Into<String>,
        contribution: impl Into<String>,
        kind: impl Into<String>,
        bytes: u64,
    ) -> Self {
        Self {
            path: path.into(),
            contribution: contribution.into(),
            kind: kind.into(),
            bytes,
            truncated: false,
        }
    }

    with_fields!(with_truncated => truncated: bool);
}

/// What one contribution puts into the system prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PromptBlock {
    /// The block's text.
    pub text: String,
    /// The instruction files the text was loaded from, empty for a block backed by
    /// none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instructions: Vec<InstructionSource>,
}

impl PromptBlock {
    /// A block of `text` that loaded no instruction file.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            instructions: Vec::new(),
        }
    }

    /// The block, naming the instruction files it loaded.
    #[must_use]
    pub fn with_instructions(mut self, instructions: Vec<InstructionSource>) -> Self {
        self.instructions = instructions;
        self
    }
}

/// One block of the system prompt.
///
/// Contributions are rendered once per session (tech spec A5), ordered by
/// [`order`](PromptContribution::order), and measured one by one so the budget
/// report can name what to trim.
///
/// A contribution says something about the session, not about the moment: the
/// prompt is hashed into `session.created`, so rendering anything time-varying
/// would make two identical sessions differ and defeat provider prompt caching.
/// [`PromptEnv`] is the whole vocabulary for that.
#[async_trait]
pub trait PromptContribution: Send + Sync {
    /// The block's name inside its plugin, e.g. `base` or `index`.
    ///
    /// The host attributes the block as `<plugin id>.<id>` in the budget
    /// breakdown, so two blocks from one plugin stay distinguishable and a size
    /// report names the thing to trim rather than the whole plugin.
    fn id(&self) -> &str;

    /// Lower renders first. Core owns 0 (the base prompt) and 100 (the command
    /// index), leaving negative orders for a contribution that must precede the
    /// base and everything above 100 for one that follows the index.
    fn order(&self) -> i32;

    /// The block, or `None` to contribute nothing.
    ///
    /// `None` is how a contribution stays silent without the caller guessing at
    /// an empty string, and it keeps a conditional block out of the size
    /// breakdown instead of reporting zero tokens. A contribution backed by
    /// files names them in the block, which is how hooks learn what was loaded.
    async fn render(&self, env: &PromptEnv) -> Option<PromptBlock>;
}

#[cfg(test)]
mod tests;
