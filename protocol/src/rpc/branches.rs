//! The branches of a project, and the worktree that a session gets for itself.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{ChangeSide, ChangedFile, SessionId};

/// List the branches that the checkout around `folder` could switch to.
///
/// `folder` is in a project of [`Workspaces`](super::Workspaces) or in a worktree of one, or it
/// was opened with [`OpenFolder`](super::OpenFolder).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListBranches {
    pub folder: PathBuf,
    /// Whether to count the changed files as well, which takes longer in a large project.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changes: bool,
}

impl ListBranches {
    #[must_use]
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            changes: false,
        }
    }

    with_fields!(with_changes => changes: bool);
}

/// Where a folder stands in its repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Branches {
    /// The top of the checkout, which the calls about files take as their `root`. It is the
    /// folder itself outside of a repository, or when only that folder may be read.
    pub root: PathBuf,
    /// Whether it is in a git repository at all. Without one there is nothing else here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub repository: bool,
    /// Whether the checkout is a worktree beside the main one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub linked: bool,
    /// The branch it is on. Nothing when it is on a commit that no branch was chosen for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    /// The others, the newest commit first, without those that another worktree is on.
    #[serde(default)]
    pub branches: Vec<BranchRow>,
    /// How many files are not as the last commit has them, when that was asked. Nothing for
    /// a project that is not trusted, where git could run what the project says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<usize>,
    /// The other worktrees of the repository that are there, where a session can be started too.
    /// The main checkout is never one of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worktrees: Vec<WorktreeRow>,
}

impl Branches {
    /// A folder outside of any repository.
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            repository: false,
            linked: false,
            current: None,
            branches: Vec::new(),
            changed: None,
            worktrees: Vec::new(),
        }
    }

    with_fields!(
        with_repository => repository: bool,
        with_linked => linked: bool,
        with_current => current: Option<String>,
        with_branches => branches: Vec<BranchRow>,
        with_changed => changed: Option<usize>,
        with_worktrees => worktrees: Vec<WorktreeRow>,
    );
}

/// A worktree beside the main checkout of a repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorktreeRow {
    pub path: PathBuf,
    /// The branch it is on. Nothing when it is on a commit that no branch was chosen for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

impl WorktreeRow {
    #[must_use]
    pub fn new(path: PathBuf, branch: Option<String>) -> Self {
        Self { path, branch }
    }
}

/// One branch that a checkout could switch to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BranchRow {
    pub name: String,
    /// Whether only `origin` has it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remote: bool,
    /// How long ago its last commit was made, in git's words.
    pub age: String,
}

impl BranchRow {
    #[must_use]
    pub fn new(name: impl Into<String>, remote: bool, age: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            remote,
            age: age.into(),
        }
    }
}

/// Switch the checkout around `folder` to another branch, where it is.
///
/// It is refused while a session works in that checkout, while files that git knows have
/// changes, and in a project that is not trusted, since its hooks run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SwitchBranch {
    pub folder: PathBuf,
    pub branch: String,
    /// Whether to make it, from the commit that the checkout is on. One of that name is then
    /// refused, and otherwise one that is not there is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new: bool,
}

impl SwitchBranch {
    #[must_use]
    pub fn new(folder: PathBuf, branch: impl Into<String>) -> Self {
        Self {
            folder,
            branch: branch.into(),
            new: false,
        }
    }

    with_fields!(with_new => new: bool);
}

/// Read what is not committed in the checkout around `folder`, where no session has to be.
///
/// It is refused with `untrusted` in a project that is not trusted, and with `invalid` outside
/// of a repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadUncommitted {
    pub folder: PathBuf,
}

impl ReadUncommitted {
    #[must_use]
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }
}

/// Read how one file differs, as it was when [`ReadUncommitted`] was answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadUncommittedFile {
    pub folder: PathBuf,
    /// One of the files that [`ReadUncommitted`] answered with.
    pub file: ChangedFile,
    /// How many unchanged lines to have before and after each change, 3 when absent. A
    /// number larger than any file gives all of its lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub around: Option<u32>,
}

impl ReadUncommittedFile {
    #[must_use]
    pub fn new(folder: PathBuf, file: ChangedFile) -> Self {
        Self {
            folder,
            file,
            around: None,
        }
    }

    with_fields!(with_around => around: Option<u32>);
}

/// Read a stretch of one of these files as it was before or after the change, at most 2 MiB
/// at a time. One of more than 32 MiB is refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadUncommittedContent {
    pub folder: PathBuf,
    /// One of the files that [`ReadUncommitted`] answered with.
    pub file: ChangedFile,
    pub side: ChangeSide,
    /// Where to start, in bytes.
    #[serde(default)]
    pub offset: u64,
}

impl ReadUncommittedContent {
    #[must_use]
    pub fn new(folder: PathBuf, file: ChangedFile, side: ChangeSide) -> Self {
        Self {
            folder,
            file,
            side,
            offset: 0,
        }
    }

    with_fields!(with_offset => offset: u64);
}

/// Have a session go on in a new worktree of its project, with the files as they are now.
///
/// What was not committed comes along and still is not committed, and the folder the session
/// leaves stays as it is. A session that is open hears of it as
/// [`SessionMoved`](super::SessionMoved).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct MoveToWorktree {
    pub id: SessionId,
}

impl MoveToWorktree {
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self { id }
    }
}

/// Where a session went on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct MovedToWorktree {
    /// The top of the new worktree.
    pub root: PathBuf,
    /// The folder in it that the session works in.
    pub cwd: PathBuf,
    pub branch: String,
    /// What the owner should hear, such as that the worktree is not trusted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl MovedToWorktree {
    #[must_use]
    pub fn new(root: PathBuf, cwd: PathBuf, branch: impl Into<String>) -> Self {
        Self {
            root,
            cwd,
            branch: branch.into(),
            notes: Vec::new(),
        }
    }

    with_fields!(with_notes => notes: Vec<String>);
}
