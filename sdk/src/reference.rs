//! What a message can name with `@` besides a file, such as a resource of an MCP server.
//!
//! The session reads such a name where it reads the files a message names: when the turn
//! that carries it starts. What it holds goes after the words of the message, so
//! everything downstream sees one ordinary message.

use std::fmt;

use async_trait::async_trait;

use crate::Result;
use crate::frontend::Completions;

/// A plugin's names for things that are not files of the workspace.
///
/// Register one with [`Registry::reference_source`](crate::Registry::reference_source).
/// What it is given is what follows the `@`. Text that somebody else wrote is not named by
/// the person, so nothing looks for a name in pasted text or in what a model writes.
#[async_trait]
pub trait ReferenceSource: Send + Sync + 'static {
    /// What the source is called, such as `mcp`.
    fn id(&self) -> &str;

    /// Whether `name` is one of its names, as far as its spelling says. The first source
    /// that claims a name reads it, and a name nobody claims is a file's.
    ///
    /// Asked for every name, so it only looks at what it holds already.
    fn claims(&self, name: &str) -> bool;

    /// The names that finish `typed`, best first, for a list beside the files. A row says
    /// what it is with its label and its detail.
    ///
    /// Asked with every key, so it answers from what it has, and says that it is still
    /// [reading](Completions::reading) when a later question can find more.
    async fn complete(&self, typed: &str) -> Completions;

    /// Read what a name it [claims](Self::claims) stands for.
    ///
    /// An error keeps the name in the message as it was typed, and is told beside it.
    async fn resolve(&self, name: &str) -> Result<Reference>;
}

impl fmt::Debug for dyn ReferenceSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReferenceSource")
            .field("id", &self.id())
            .finish()
    }
}

/// What a name in a message stands for, as the model is told it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Reference {
    /// The tag of the block it is sent in, of lower case letters and hyphens, such as
    /// `resource`.
    pub tag: String,
    /// What the block says about it, in order, such as its address.
    pub attributes: Vec<(String, String)>,
    /// What it holds, or `None` for something that is only named.
    pub body: Option<String>,
}

impl Reference {
    /// A reference sent as a `tag` block that says nothing yet.
    #[must_use]
    pub fn new(tag: impl Into<String>) -> Self {
        Self {
            tag: tag.into(),
            ..Self::default()
        }
    }

    /// The same, saying `value` as `name`.
    #[must_use]
    pub fn with_attribute(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.attributes.push((name.into(), value.into()));
        self
    }

    with_fields!(with_body => body: Option<String>);
}
