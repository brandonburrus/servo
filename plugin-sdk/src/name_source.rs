//! What a message can name besides a file: with `@`, such as an agent, with `#`, such as an
//! issue, and with `&`, another session.
//!
//! The session reads such a name where it reads the files a message names: when the turn
//! that carries it starts. What it holds goes after the words of the message, so
//! everything downstream sees one ordinary message.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use async_trait::async_trait;

use crate::Result;
use crate::protocol::Completions;
use crate::session::SessionOps;

/// The sign that the names of a [`NameSource`] begin with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NameSign {
    /// `@`, which files have too.
    #[default]
    At,
    /// `#` and a whole number, such as `#123`.
    Hash,
    /// `&` and the title of a session in quotes, or a start of its ID: `&"Docs"`, `&01K3TA`.
    And,
}

/// The fewest and the most characters of a session's ID that name it.
const ID_CHARS: std::ops::RangeInclusive<usize> = 4..=26;

impl NameSign {
    /// The number that `written` names after its `#`: digits without a zero in front that
    /// fit in a `u32`.
    #[must_use]
    pub fn number(written: &str) -> Option<u32> {
        let digits = written.strip_prefix('#')?;
        let plain = digits.bytes().all(|byte| byte.is_ascii_digit()) && !digits.starts_with('0');
        digits.parse().ok().filter(|_| plain)
    }

    /// How much of `text`, which begins with an `&`, names a session: a title in quotes on one
    /// line, or an ID, which begins with a `0`. An `&` before anything else is only a character.
    #[must_use]
    pub fn session(text: &str) -> Option<usize> {
        let rest = text.strip_prefix('&')?;
        if let Some(title) = rest.strip_prefix('"') {
            let closes = title.find(['"', '\n'])?;
            let whole = title[closes..].starts_with('"') && !title[..closes].trim().is_empty();
            return whole.then_some(closes + 3);
        }
        let id = rest.bytes().take_while(u8::is_ascii_alphanumeric).count();
        let goes_on = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '-');
        let whole = rest.starts_with('0') && !rest[id..].starts_with(goes_on);
        (whole && ID_CHARS.contains(&id)).then_some(id + 1)
    }
}

/// A plugin's names for things that are not files of the workspace.
///
/// Register one with [`Registry::name_source`](crate::Registry::name_source).
/// What it is given is what follows the [sign](NameSign). Text that somebody else wrote is not named by
/// the person, so nothing looks for a name in pasted text or in what a model writes.
#[async_trait]
pub trait NameSource: Send + Sync + 'static {
    /// What the source is called, such as `agents`.
    fn id(&self) -> &str;

    /// What its names begin with. One of [`NameSign::Hash`] is only asked about whole numbers.
    fn sign(&self) -> NameSign {
        NameSign::At
    }

    /// Whether `name` is one of its names, as far as its spelling says. The first source
    /// that holds a name has it, and a name nobody holds is a file's. `quoted` says that
    /// the person typed quotes around it, as for a path with a space.
    ///
    /// Asked for every name, so it only looks at what it has already.
    fn holds(&self, name: &str, quoted: bool) -> bool;

    /// The names that finish `typed`, best first, for a list beside the files, or for one of
    /// their own after a `#`. A row says what it is with its label and its detail.
    ///
    /// After a `#`, a source that has nothing to name here says so with
    /// [`absent`](Completions::absent), and one that cannot say what there is gives the
    /// [`problem`](Completions::problem), in its own words.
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
    async fn note(&self, _line: &NamedLine, _session: Arc<dyn SessionOps>) -> Option<NameNote> {
        None
    }
}

/// What a [source](NameSource::note) tells the model about the names in a message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct NameNote {
    pub text: String,
    /// What the model needs to have read to act on the text, such as the help of a command.
    /// It gets this as a message of its own, and only when it does not have it any more.
    pub manual: Option<String>,
}

impl NameNote {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            manual: None,
        }
    }

    #[must_use]
    pub fn with_manual(mut self, manual: impl Into<String>) -> Self {
        self.manual = Some(manual.into());
        self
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
}

impl NamedLine {
    #[must_use]
    pub fn new(text: impl Into<String>, names: Vec<LineName>) -> Self {
        Self {
            text: text.into(),
            names,
        }
    }
}

/// A name in a [`NamedLine`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LineName {
    /// The name as the source holds it: without its sign, and without the punctuation of the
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
    /// What the model has to know of blocks with this tag, in Servo's own words. It gets this
    /// as a message of its own right after the one that has the block, and only when it does
    /// not have it any more.
    pub manual: Option<String>,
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

    with_fields!(
        with_body => body: Option<String>,
        with_manual => manual: Option<String>,
    );
}

#[cfg(test)]
mod tests;
