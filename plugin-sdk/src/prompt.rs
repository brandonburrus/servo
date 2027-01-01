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
    /// The things the text names one by one, such as skills. A session that goes on
    /// while they change tells its model about those alone. `None` for a block that
    /// is one piece, which is told again whole when any of it changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<PromptEntry>>,
}

/// One of the things a [`PromptBlock`] names, such as a skill or a context file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PromptEntry {
    /// What it is, in the singular and in the model's words, such as `skill`.
    pub kind: String,
    /// What tells it from the others of its kind in the block.
    pub name: String,
    /// What the block says of it.
    pub text: String,
    /// Whether the text is a document of its own, not a line of a list.
    #[serde(default)]
    pub document: bool,
}

impl PromptEntry {
    /// One line of a list.
    #[must_use]
    pub fn line(kind: impl Into<String>, name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            name: name.into(),
            text: text.into(),
            document: false,
        }
    }

    /// A text that stands alone, with its own heading.
    #[must_use]
    pub fn document(
        kind: impl Into<String>,
        name: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            document: true,
            ..Self::line(kind, name, text)
        }
    }
}

impl PromptBlock {
    /// A block of `text` that loaded no instruction file.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            instructions: Vec::new(),
            entries: None,
        }
    }

    /// The block, saying which things its text names. Text that belongs to none of
    /// them, such as an introduction, is not told again when it changes.
    #[must_use]
    pub fn with_entries(mut self, entries: Vec<PromptEntry>) -> Self {
        self.entries = Some(entries);
        self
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
