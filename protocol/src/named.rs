//! What a message names or carries lines of: the plain data, without how it is written into
//! the text for the model.

use serde::{Deserialize, Serialize};

/// What a [`NamedFile`] is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MentionKind {
    #[default]
    File,
    Resource,
    Issue,
    PullRequest,
}

/// How an issue or a pull request stands on GitHub.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GithubState {
    Open,
    /// A pull request that is not ready for review.
    Draft,
    Merged,
    /// A pull request that was closed and not merged.
    Closed,
    /// An issue that was closed because it is done.
    Completed,
    /// An issue that was closed for another reason.
    NotPlanned,
}

impl GithubState {
    #[doc(hidden)]
    pub const ALL: [Self; 6] = [
        Self::Open,
        Self::Draft,
        Self::Merged,
        Self::Closed,
        Self::Completed,
        Self::NotPlanned,
    ];

    /// Its name, as the block of an issue says it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Draft => "draft",
            Self::Merged => "merged",
            Self::Closed => "closed",
            Self::Completed => "completed",
            Self::NotPlanned => "not_planned",
        }
    }

    /// The role its number is drawn in, which has the color that GitHub gives it.
    #[must_use]
    pub fn role(self) -> crate::Role {
        match self {
            Self::Open => crate::Role::GithubOpen,
            Self::Draft | Self::NotPlanned => crate::Role::Dim,
            Self::Merged | Self::Completed => crate::Role::GithubMerged,
            Self::Closed => crate::Role::GithubClosed,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.name() == name)
    }
}

/// Lines of a text file, or of a change to one, that a person selected and sends with a
/// message. The session puts them after the text of the message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Excerpt {
    /// The file, inside the folder the session works in. Absolute for a text from outside of it
    /// that the person gave whole.
    pub path: String,
    /// The number of the first line, from 1.
    pub first: u64,
    pub last: u64,
    /// The lines as the person saw them. The session opens the file only to tell the model
    /// if it has other ones there by now.
    pub text: String,
    /// Whether a change removed them, so that the file does not have them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub old: bool,
    /// Whether `text` is only a part of those lines, in the words that the person saw. A
    /// formatted file shows them without its marks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub part: bool,
}

impl Excerpt {
    /// Lines `first` to `last` of the file at `path`, which say `text`.
    #[must_use]
    pub fn new(path: impl Into<String>, first: u64, last: u64, text: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            first,
            last,
            text: text.into(),
            old: false,
            part: false,
        }
    }

    with_fields!(
        with_old => old: bool,
        with_part => part: bool,
    );
}

/// Which lines of a file a message carried, when a person selected them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LineRange {
    /// The number of the first line, from 1.
    pub first: u64,
    pub last: u64,
    /// Whether a change removed them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub old: bool,
    /// Whether the file no longer had them there when the message was sent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
    /// Whether the message carried only a part of them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub part: bool,
}

impl LineRange {
    #[must_use]
    pub fn new(first: u64, last: u64) -> Self {
        Self {
            first,
            last,
            ..Self::default()
        }
    }

    with_fields!(
        with_old => old: bool,
        with_changed => changed: bool,
        with_part => part: bool,
    );
}

impl From<&Excerpt> for LineRange {
    fn from(excerpt: &Excerpt) -> Self {
        Self::new(excerpt.first, excerpt.last)
            .with_old(excerpt.old)
            .with_part(excerpt.part)
    }
}

/// As a place in a file is written after its path: `22`, or `22-26`.
impl std::fmt::Display for LineRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.first == self.last {
            true => write!(f, "{}", self.first),
            false => write!(f, "{}-{}", self.first, self.last),
        }
    }
}

/// Something that a message names and that was sent with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct NamedFile {
    #[serde(default, skip_serializing_if = "is_file")]
    pub kind: MentionKind,
    /// Where it is, or the server and address of a resource, or the `#` and number of an
    /// issue or a pull request.
    pub path: String,
    /// How many lines of it were sent. 0 when only its name was.
    #[serde(default, skip_serializing_if = "is_none")]
    pub lines: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// How an issue or a pull request stood when the message was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<GithubState>,
    /// Which lines of a file they are, when a person selected them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<LineRange>,
}

fn is_file(kind: &MentionKind) -> bool {
    *kind == MentionKind::File
}

fn is_none(count: &usize) -> bool {
    *count == 0
}

impl NamedFile {
    #[must_use]
    pub fn new(path: impl Into<String>, lines: usize, title: Option<String>) -> Self {
        Self {
            kind: MentionKind::File,
            path: path.into(),
            lines,
            title,
            state: None,
            range: None,
        }
    }

    with_fields!(
        with_kind => kind: MentionKind,
        with_state => state: Option<GithubState>,
        with_range => range: Option<LineRange>,
    );
}
