//! Code of a plugin's own, which a surface draws in the colors that the plugin gives it.

use crate::protocol::Role;
use crate::theme::Code;

/// How a stretch of a [`Snippet`] is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SnippetInk {
    /// As the text of a reply is.
    Plain,
    /// In the background, as a sign that only holds other things apart.
    Mark,
    /// As this part of any other code.
    Code(Code),
    /// The name of a part, such as a step.
    Part,
    /// The name of the whole, in [`Snippet::tone`].
    Name,
}

/// A stretch of one line in one ink.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SnippetSpan {
    pub text: String,
    pub ink: SnippetInk,
}

impl SnippetSpan {
    #[must_use]
    pub fn new(text: impl Into<String>, ink: SnippetInk) -> Self {
        Self {
            text: text.into(),
            ink,
        }
    }
}

/// A text that a [`SnippetReader`] knows.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Snippet {
    /// What it is, which takes the place of the language on its box, such as `workflow`.
    pub kind: String,
    pub tone: Role,
    /// Its lines, which say what the text says and nothing else. A surface draws the text by
    /// itself otherwise.
    pub lines: Vec<Vec<SnippetSpan>>,
}

impl Snippet {
    #[must_use]
    pub fn new(kind: impl Into<String>, tone: Role, lines: Vec<Vec<SnippetSpan>>) -> Self {
        Self {
            kind: kind.into(),
            tone,
            lines,
        }
    }
}

/// Knows a kind of text when it sees it in a block of code.
///
/// It is asked while a surface draws, so it has nothing to go by but the text, and has to say
/// no to all other texts at once.
pub trait SnippetReader: Send + Sync {
    fn read(&self, text: &str) -> Option<Snippet>;
}
