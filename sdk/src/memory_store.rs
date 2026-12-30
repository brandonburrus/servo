//! The notes that outlast a session, for a plugin that learns from sessions.
//!
//! The `memory` plugin keeps them and contributes a [`MemoryStore`]; the others reach it
//! through [`MemoryHandle`], which is empty when that plugin is off. What another plugin
//! writes says that it is by reflection, and the owner can undo it in `/memory`. The contract
//! is `spec/tech/memory.md`.

use std::fmt;
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;

use crate::protocol::SessionId;

/// Who wrote a note last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemoryBy {
    Owner,
    Model,
    Reflection,
}

/// One note as it is kept now.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeptMemory {
    pub name: String,
    /// The fact itself, in one line.
    pub about: String,
    pub details: String,
    pub by: MemoryBy,
    /// Whether it is for every project and not for this one.
    pub everywhere: bool,
    /// What tells its text from another. A change names the one that it saw.
    pub digest: String,
}

impl KeptMemory {
    /// A note of this project.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        about: impl Into<String>,
        by: MemoryBy,
        digest: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            about: about.into(),
            details: String::new(),
            by,
            everywhere: false,
            digest: digest.into(),
        }
    }

    with_fields!(
        with_details => details: String,
        with_everywhere => everywhere: bool,
    );
}

/// What the notes of a project are, and what its owner said no to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Memories {
    /// Those of the project, and then those for every project.
    pub notes: Vec<KeptMemory>,
    /// The changes that wait for the owner, whoever asked for them.
    pub waiting: Vec<MemoryChange>,
    /// What the owner undid, declined, or removed, the latest last.
    pub declined: Vec<MemoryChange>,
}

impl Memories {
    #[must_use]
    pub fn new(notes: Vec<KeptMemory>) -> Self {
        Self {
            notes,
            ..Self::default()
        }
    }

    with_fields!(
        with_waiting => waiting: Vec<MemoryChange>,
        with_declined => declined: Vec<MemoryChange>,
    );
}

/// One change to a note of the project.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemoryChange {
    pub name: String,
    pub what: MemoryWhat,
}

/// What a [`MemoryChange`] does.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemoryWhat {
    /// It says this from now on.
    Save { about: String, details: String },
    /// It goes. This is what it says, so that a removal can be told from another.
    Remove { about: String },
}

impl MemoryChange {
    #[must_use]
    pub fn new(name: impl Into<String>, what: MemoryWhat) -> Self {
        Self {
            name: name.into(),
            what,
        }
    }
}

/// A [`MemoryChange`] that a plugin asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemoryEdit {
    pub change: MemoryChange,
    /// The digest of the note as it was read. `None` when there was none of that name.
    pub seen: Option<String>,
    /// The session that it rests on.
    pub session: SessionId,
    /// Why the owner has to approve it, in one line. Without a reason their setting decides.
    pub waits: Option<String>,
}

impl MemoryEdit {
    #[must_use]
    pub fn new(change: MemoryChange, session: SessionId) -> Self {
        Self {
            change,
            seen: None,
            session,
            waits: None,
        }
    }

    with_fields!(
        with_seen => seen: Option<String>,
        with_waits => waits: Option<String>,
    );
}

/// What became of a [`MemoryEdit`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemoryMade {
    Made,
    /// It waits until the owner approves it in `/memory`.
    Waits,
}

/// Why a [`MemoryEdit`] was not made.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemoryProblem {
    /// The note is another one than the edit saw, or a change to it waits already.
    Changed,
    /// The owner wrote or edited it, so only they change it.
    Owners,
    /// The owner declined just this.
    Declined,
    /// As many of these wait for the owner as may.
    NoRoomToWait,
    /// There are as many notes as there may be.
    Full,
    /// What it says cannot be a note.
    Invalid(String),
    /// The notes could not be read or written.
    Unreadable(String),
}

impl fmt::Display for MemoryProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changed => f.write_str("the memory changed meanwhile"),
            Self::Owners => f.write_str("the user wrote this memory"),
            Self::Declined => f.write_str("the user declined this"),
            Self::NoRoomToWait => f.write_str("too many memories wait for the user"),
            Self::Full => f.write_str("there is no room for another memory"),
            Self::Invalid(why) => write!(f, "this cannot be a memory: {why}"),
            Self::Unreadable(why) => {
                write!(f, "the memories could not be read or written: {why}")
            }
        }
    }
}

impl std::error::Error for MemoryProblem {}

/// A note that a session could have started with, and whether it did.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionMemory {
    pub name: String,
    pub everywhere: bool,
    /// Whether the session was told of it when it started.
    pub listed: bool,
    /// Whether the model read it in the session.
    pub opened: bool,
}

impl SessionMemory {
    /// One of the project that was neither listed nor opened.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            everywhere: false,
            listed: false,
            opened: false,
        }
    }

    with_fields!(
        with_everywhere => everywhere: bool,
        with_listed => listed: bool,
        with_opened => opened: bool,
    );
}

/// How a session needed a note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemoryNeed {
    /// The model went by it.
    Used,
    /// It would have prevented a mistake, or something the owner had to say again.
    Missed,
}

/// The notes of the project that is open.
#[async_trait]
pub trait MemoryStore: Send + Sync + 'static {
    /// What there is now.
    async fn read(&self) -> Result<Memories, MemoryProblem>;

    /// Make one change, or have it wait for the owner.
    async fn edit(&self, edit: MemoryEdit) -> Result<MemoryMade, MemoryProblem>;

    /// Take back the last change to the note `name` of the project for the owner, when that
    /// was reflection's.
    async fn undo(&self, name: &str) -> Result<(), MemoryProblem>;

    /// The notes that were there when `session` started and still say the same. None of a
    /// session that kept no record of it.
    async fn at_start(&self, session: &SessionId) -> Result<Vec<SessionMemory>, MemoryProblem>;

    /// Note how `session` needed notes, by name and whether each is for every project. The
    /// order of later lists hangs on it, and only what the session had can move a note.
    async fn needed(
        &self,
        session: &SessionId,
        needs: Vec<(String, bool, MemoryNeed)>,
    ) -> Result<(), MemoryProblem>;

    /// Mark the note `name` of the project as important. `false` when the owner wrote it, or
    /// somebody already said whether it is.
    async fn mark(&self, name: &str) -> Result<bool, MemoryProblem>;
}

/// Where a plugin finds the [`MemoryStore`] once every plugin has registered.
#[derive(Clone, Default)]
pub struct MemoryHandle(Arc<OnceLock<Option<Arc<dyn MemoryStore>>>>);

impl MemoryHandle {
    /// A handle that already has `store` behind it.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn of(store: Arc<dyn MemoryStore>) -> Self {
        let handle = Self::default();
        handle.provide(Some(store));
        handle
    }

    /// The store, or `None` when no plugin keeps notes here.
    #[must_use]
    pub fn store(&self) -> Option<Arc<dyn MemoryStore>> {
        self.0.get().cloned().flatten()
    }

    /// Fill it. The host does this once, when every plugin has registered.
    #[cfg(any(feature = "host", test))]
    pub fn provide(&self, store: Option<Arc<dyn MemoryStore>>) {
        let _ = self.0.set(store);
    }
}

/// Two handles are the same when they were cloned from one.
impl PartialEq for MemoryHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for MemoryHandle {}

impl fmt::Debug for MemoryHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryHandle")
            .field("provided", &self.store().is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_is_empty_until_the_host_fills_it() {
        let handle = MemoryHandle::default();
        assert!(handle.store().is_none());
        assert_eq!(format!("{handle:?}"), "MemoryHandle { provided: false }");
        handle.provide(None);
        assert!(handle.store().is_none());
        assert_eq!(handle, handle.clone());
        assert_ne!(handle, MemoryHandle::default());
    }
}
