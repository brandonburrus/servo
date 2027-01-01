//! What the owner keeps for later sessions, for the page of an app that lists it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Ask for the memories of the owner and of their projects.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListMemories {
    /// Folders in the projects to look in, besides those for every project. One that is not
    /// trusted is passed over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cwds: Vec<PathBuf>,
}

impl ListMemories {
    #[must_use]
    pub fn new(cwds: Vec<PathBuf>) -> Self {
        Self { cwds }
    }
}

/// The memories, those of each project in the order that was asked, and then those for every
/// project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OwnMemories {
    /// Changes that the owner has to approve.
    pub waiting: Vec<WaitingMemory>,
    pub memories: Vec<OwnMemory>,
}

impl OwnMemories {
    #[must_use]
    pub fn new(waiting: Vec<WaitingMemory>, memories: Vec<OwnMemory>) -> Self {
        Self { waiting, memories }
    }

    /// Every text that somebody wrote.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let waiting = self.waiting.iter_mut().flat_map(|one| {
            let texts = one.memory.texts_mut();
            texts.chain(&mut one.why).chain(&mut one.replaces)
        });
        waiting.chain(self.memories.iter_mut().flat_map(OwnMemory::texts_mut))
    }
}

/// Who wrote a memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MemoryAuthor {
    Owner,
    Model,
    /// The plugin that learns from finished sessions.
    Reflection,
    /// One that this build does not know.
    #[serde(other)]
    Unknown,
}

/// One memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OwnMemory {
    pub name: String,
    /// The folder that was asked about, for one of a project. Without one it is for every
    /// project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// The one line that says the fact.
    pub about: String,
    /// What there is to say beyond that.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub details: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub important: bool,
    pub by: MemoryAuthor,
    /// The day it was saved, such as `2026-12-31`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<String>,
    /// The session it came from, which can be deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// What tells this text from another, for [`ChangeMemory::seen`].
    pub seen: String,
}

impl OwnMemory {
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        about: impl Into<String>,
        by: MemoryAuthor,
        seen: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            cwd: None,
            about: about.into(),
            details: String::new(),
            important: false,
            by,
            saved: None,
            session: None,
            seen: seen.into(),
        }
    }

    with_fields!(
        with_cwd => cwd: Option<PathBuf>,
        with_details => details: String,
        with_important => important: bool,
        with_saved => saved: Option<String>,
        with_session => session: Option<String>,
    );

    /// Every text of it that somebody wrote.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        [&mut self.about, &mut self.details].into_iter()
    }
}

/// A change to a memory that waits for the owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WaitingMemory {
    /// What it would be, or for a removal what is there now.
    pub memory: OwnMemory,
    /// Whether the change removes it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removes: bool,
    /// What the memory that it replaces says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    /// Why the owner is asked, when no setting of theirs is the reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// When it was asked, in seconds since 1970.
    pub at: i64,
}

impl WaitingMemory {
    #[must_use]
    pub fn new(memory: OwnMemory, at: i64) -> Self {
        Self {
            memory,
            removes: false,
            replaces: None,
            why: None,
            at,
        }
    }

    with_fields!(
        with_removes => removes: bool,
        with_replaces => replaces: Option<String>,
        with_why => why: Option<String>,
    );
}

/// Change a memory for the owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ChangeMemory {
    /// The project that it is of, or for one that is for every project none. To move one from
    /// there to a project, it is that project, with `everywhere`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    pub name: String,
    /// Whether it is for every project, also when a project is named.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub everywhere: bool,
    /// The [`OwnMemory::seen`] that the owner had in front of them. When it is another by now,
    /// nothing is changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
    pub to: MemoryTo,
}

impl ChangeMemory {
    #[must_use]
    pub fn new(cwd: Option<PathBuf>, name: impl Into<String>, to: MemoryTo) -> Self {
        Self {
            everywhere: cwd.is_none(),
            cwd,
            name: name.into(),
            seen: None,
            to,
        }
    }

    with_fields!(
        with_everywhere => everywhere: bool,
        with_seen => seen: Option<String>,
    );
}

/// What becomes of a memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "do", rename_all = "snake_case")]
#[non_exhaustive]
pub enum MemoryTo {
    /// Make the change that waits.
    Approve,
    /// Drop the change that waits. Nothing suggests it again.
    Decline,
    /// Take the last approval or refusal back, so that the change waits again.
    Ask,
    /// Save other words in its place, which are the owner's then.
    Edit {
        about: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        details: String,
    },
    Remove,
    /// Bring back what the last change replaced.
    Undo {
        /// Only when reflection made that change.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        learned: bool,
    },
    Mark {
        important: bool,
    },
    /// From the project to every project, or the other way.
    Move,
}
