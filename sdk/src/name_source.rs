//! What a message can name with `@` besides a file, such as an agent or a resource of an MCP
//! server.
//!
//! The session reads such a name where it reads the files a message names: when the turn
//! that carries it starts. What it holds goes after the words of the message, so
//! everything downstream sees one ordinary message.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::frontend::Completions;
use crate::session::SessionOps;

/// A plugin's names for things that are not files of the workspace.
///
/// Register one with [`Registry::name_source`](crate::Registry::name_source).
/// What it is given is what follows the `@`. Text that somebody else wrote is not named by
/// the person, so nothing looks for a name in pasted text or in what a model writes.
#[async_trait]
pub trait NameSource: Send + Sync + 'static {
    /// What the source is called, such as `mcp`.
    fn id(&self) -> &str;

    /// Whether `name` is one of its names, as far as its spelling says. The first source
    /// that holds a name has it, and a name nobody holds is a file's. `quoted` says that
    /// the person typed quotes around it, as for a path with a space.
    ///
    /// Asked for every name, so it only looks at what it has already.
    fn holds(&self, name: &str, quoted: bool) -> bool;

    /// The names that finish `typed`, best first, for a list beside the files. A row says
    /// what it is with its label and its detail.
    ///
    /// Asked with every key, so it answers from what it has, and says that it is still
    /// [reading](Completions::reading) when a later question can find more.
    async fn complete(&self, typed: &str) -> Completions;

    /// Read what a name it [holds](Self::holds) stands for, or `None` for one that has
    /// nothing to read, about which [`note`](Self::note) says what there is to say.
    ///
    /// An error keeps the name in the message as it was typed, and is told beside it.
    async fn resolve(&self, name: &str) -> Result<Option<Reference>>;

    /// What the model has to know about the names it holds in `line`, which goes to
    /// `session` as a message. It is asked when the message is delivered.
    ///
    /// The model reads it right after the message as Servo's own words, so it must hold
    /// none that the owner, a model, or a file wrote.
    async fn note(&self, _line: &NamedLine, _session: Arc<dyn SessionOps>) -> Option<String> {
        None
    }

    /// Take `line`, which starts with a name it holds, in place of the session.
    ///
    /// `None` leaves the line to the session, and nothing was done. An error leaves it
    /// with the person.
    async fn direct(
        &self,
        _line: &NamedLine,
        _session: Arc<dyn SessionOps>,
    ) -> Result<Option<DirectLine>> {
        Ok(None)
    }
}

/// A line a person typed, with the names in it that one source holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct NamedLine {
    /// The whole line, as it was typed.
    pub text: String,
    /// In the order they come in it.
    pub names: Vec<LineName>,
    /// Whether files came with it.
    pub files: bool,
}

impl NamedLine {
    #[must_use]
    pub fn new(text: impl Into<String>, names: Vec<LineName>) -> Self {
        Self {
            text: text.into(),
            names,
            files: false,
        }
    }

    with_fields!(with_files => files: bool);
}

/// A name in a [`NamedLine`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LineName {
    /// The name as the source holds it: without its `@`, and without the punctuation of the
    /// sentence it ends.
    pub name: String,
    /// Where the whole word is in the line, in bytes, with all of that.
    pub range: Range<usize>,
}

impl LineName {
    #[must_use]
    pub fn new(name: impl Into<String>, range: Range<usize>) -> Self {
        Self {
            name: name.into(),
            range,
        }
    }
}

/// The agent that took a line in place of the session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DirectLine {
    /// As the session names it.
    pub id: String,
    pub label: String,
    /// Whether the line started it, rather than being told to one at work.
    pub started: bool,
    /// What the person has to know about how it started, such as that nothing holds it to
    /// reading.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl DirectLine {
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>, started: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            started,
            notes: Vec::new(),
        }
    }

    with_fields!(with_notes => notes: Vec<String>);
}

impl fmt::Debug for dyn NameSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NameSource")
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
