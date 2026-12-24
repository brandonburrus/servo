//! Sessions of a run that is not saved, told apart by a marker file.
//!
//! The marker is a file of its own because `meta.json` is rebuilt from the log and
//! the log says what happened, not whether it is kept. Every session of a run
//! carries the id of the run's top session, so a sweep can find all of a run that a
//! crash left behind without reading a log.

use std::collections::BTreeMap;

use super::*;

impl SessionStore {
    /// [`SessionStore::create`], for a run that is not saved.
    ///
    /// The session is an ordinary one that is in no list and that no id typed by a
    /// person reaches. Sessions started below it are marked as it is. Removing it
    /// is the caller's: see [`SessionStore::remove`].
    pub fn create_unsaved(&self, new: NewSession) -> Result<OpenSession, StoreError> {
        let id = crate::id::new_session_id();
        self.create_under(id.clone(), new, None, Some(id))
    }

    /// Every run that is not saved and still has a session in the store, running
    /// ones included: a session's lock says whether its run is over.
    ///
    /// Only the markers are read. One that names no session leaves its session a run
    /// of its own, so it is still found. One that could not be read at all is left
    /// out: what it says may be the id of a run that is still going, whose session
    /// must not be taken for a run that is over.
    pub fn unsaved_runs(&self) -> Result<Vec<UnsavedRun>, StoreError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(StoreError::io(&self.root, error)),
        };
        let mut runs: BTreeMap<SessionId, Vec<SessionId>> = BTreeMap::new();
        for entry in entries {
            let entry = entry.map_err(|error| StoreError::io(&self.root, error))?;
            let dir = entry.path();
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) || !is_unsaved(&dir) {
                continue;
            }
            let id = SessionId::from(entry.file_name().to_string_lossy().into_owned());
            let top = match unsaved_top(&dir) {
                Ok(Some(top)) => top,
                Err(StoreError::Corrupt { .. }) => id.clone(),
                Ok(None) | Err(_) => continue,
            };
            let members = runs.entry(top.clone()).or_default();
            if id != top {
                members.push(id);
            }
        }
        Ok(runs
            .into_iter()
            .map(|(top, mut members)| {
                members.sort();
                UnsavedRun { top, members }
            })
            .collect())
    }
}

/// Whether the session in `dir` belongs to a run that is not saved.
///
/// Only a regular file counts: this decides what is hidden and what may be deleted,
/// so anything else under the name leaves the session a saved one.
pub(super) fn is_unsaved(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(UNSAVED_FILE)).is_ok_and(|meta| meta.is_file())
}

/// The top session of the run that the session in `dir` belongs to, or `None` when
/// the session is saved.
///
/// A marker that is there and does not read is an error rather than no marker: a
/// session started below it would otherwise be saved, and outlive the run.
pub(super) fn unsaved_top(dir: &Path) -> Result<Option<SessionId>, StoreError> {
    let path = dir.join(UNSAVED_FILE);
    let bytes = match read_private(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(StoreError::io(&path, error)),
    };
    String::from_utf8(bytes)
        .ok()
        .map(|text| SessionId::from(text.trim().to_owned()))
        .filter(|top| validate_id(top).is_ok())
        .map(Some)
        .ok_or_else(|| StoreError::Corrupt {
            path,
            reason: "it does not name a session".to_owned(),
        })
}

/// Mark the session in `dir` as one of the run that started with `top`.
pub(super) fn mark_unsaved(dir: &Path, top: &SessionId) -> Result<(), StoreError> {
    let path = dir.join(UNSAVED_FILE);
    durable::atomic_write(&path, format!("{top}\n").as_bytes())
        .map_err(|error| StoreError::io(&path, error))
}
