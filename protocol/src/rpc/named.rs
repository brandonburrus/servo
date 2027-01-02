//! What a text names of the project that it is about.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Find out which of `names` are files, folders, commits, or branches of the project around
/// `folder`, as a reply writes them. Nothing that they name is read or run.
///
/// `folder` is one that [`ListBranches`](super::ListBranches) takes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FindNamed {
    pub folder: PathBuf,
    /// At most 200, and none with the lines of a file after it.
    pub names: Vec<String>,
}

impl FindNamed {
    #[must_use]
    pub fn new(folder: PathBuf, names: Vec<String>) -> Self {
        Self { folder, names }
    }
}

/// Those of the names that are something. The others are missing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FoundNamed {
    /// The top of the project.
    pub root: PathBuf,
    pub found: Vec<Named>,
}

impl FoundNamed {
    #[must_use]
    pub fn new(root: PathBuf, found: Vec<Named>) -> Self {
        Self { root, found }
    }
}

/// One name, and what it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Named {
    /// As it was asked about.
    pub name: String,
    pub thing: NamedThing,
}

impl Named {
    #[must_use]
    pub fn new(name: impl Into<String>, thing: NamedThing) -> Self {
        Self {
            name: name.into(),
            thing,
        }
    }
}

/// What a name is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "is", rename_all = "snake_case")]
#[non_exhaustive]
pub enum NamedThing {
    /// A file of the project, by its path from the top of it on.
    File {
        path: String,
    },
    Folder {
        path: String,
    },
    Commit(NamedCommit),
    Branch(NamedBranch),
}

/// What a commit is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct NamedCommit {
    /// Its whole hash.
    pub id: String,
    /// The first line of its message.
    pub title: String,
    pub author: String,
    /// When it was made, in RFC 3339.
    pub at: String,
    /// What it changed, compared with its first parent. Missing when that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<NamedChange>,
}

/// How much a commit changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct NamedChange {
    /// How many files.
    pub files: u64,
    /// How many lines.
    pub added: u64,
    pub removed: u64,
}

impl NamedChange {
    #[must_use]
    pub fn new(files: u64, added: u64, removed: u64) -> Self {
        Self {
            files,
            added,
            removed,
        }
    }
}

impl NamedCommit {
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        author: impl Into<String>,
        at: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            author: author.into(),
            at: at.into(),
            changed: None,
        }
    }

    with_fields!(
        with_changed => changed: Option<NamedChange>,
    );
}

/// Where a branch stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct NamedBranch {
    /// The first line of its last commit's message.
    pub title: String,
    /// When that was made, in RFC 3339.
    pub at: String,
    /// Whether the folder is on it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub current: bool,
    /// Whether there is one here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
    /// Whether `origin` had one when it was last asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pushed: bool,
}

impl NamedBranch {
    #[must_use]
    pub fn new(title: impl Into<String>, at: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            at: at.into(),
            current: false,
            local: false,
            pushed: false,
        }
    }

    with_fields!(
        with_current => current: bool,
        with_local => local: bool,
        with_pushed => pushed: bool,
    );
}
