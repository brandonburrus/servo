//! Following links, once for each folder a line has to do with.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use servo_agent_sdk::resolve_links;

/// Follows links as the kernel does. It remembers folders, because many paths of a
/// line are in the same few and following them takes most of the time.
#[derive(Default)]
pub(super) struct Links {
    folders: RefCell<HashMap<PathBuf, PathBuf>>,
}

impl Links {
    /// `path`, which is absolute, with every link in it followed.
    pub(super) fn follow(&self, path: &Path) -> PathBuf {
        // Going up from a link leads somewhere else than its name says.
        let climbs = path.components().any(|part| part == Component::ParentDir);
        let is_link = || {
            std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
        };
        match (path.parent(), path.file_name()) {
            (Some(folder), Some(name)) if !climbs && !is_link() => self.folder(folder).join(name),
            _ => plain(&resolve_links(path)),
        }
    }

    /// The same for a path that is a folder, which others are under.
    pub(super) fn folder(&self, folder: &Path) -> PathBuf {
        if let Some(real) = self.folders.borrow().get(folder) {
            return real.clone();
        }
        let real = resolve_links(folder);
        self.folders
            .borrow_mut()
            .insert(folder.to_path_buf(), real.clone());
        real
    }
}

/// `path` without `.` and `..`, by its names alone.
pub(super) fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                plain.pop();
            }
            part => plain.push(part),
        }
    }
    plain
}
