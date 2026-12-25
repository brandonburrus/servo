//! How often each project was walked, for the tests that hold a start, a reload, or a
//! command to one walk of a tree. Only a test build has it.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// Kept by root and not by thread, because a session is opened on the blocking pool and
/// tests run beside each other in one process.
static WALKS: Mutex<BTreeMap<PathBuf, usize>> = Mutex::new(BTreeMap::new());

pub(super) fn record(root: &Path) {
    let mut walks = WALKS.lock().unwrap_or_else(PoisonError::into_inner);
    *walks.entry(root.to_path_buf()).or_default() += 1;
}

/// How many times this process has walked the project rooted at `root`.
#[must_use]
pub fn project_walks(root: &Path) -> usize {
    let root = fs::canonicalize(root).expect("a project that exists");
    let walks = WALKS.lock().unwrap_or_else(PoisonError::into_inner);
    walks.get(&root).copied().unwrap_or_default()
}
