//! Following links, once for each folder a line has to do with.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use servo_agent_plugin_sdk::resolve_links;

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

/// `path`, and everything it leads to one link after another. The last of them alone
/// would not do for a link to a device, which the system may show as something else.
pub(super) fn hops(path: &Path) -> Vec<PathBuf> {
    const MOST: usize = 40;
    let mut hops = vec![path.to_path_buf()];
    let mut path = path.to_path_buf();
    while hops.len() < MOST {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            // It ends in `..`, and only following what is before says where that is.
            hops.push(resolve_links(&path));
            break;
        };
        let folder = resolve_links(folder);
        let real = folder.join(name);
        // A `..` in the target stays until the links before it have been followed.
        let next = std::fs::read_link(&real).map(|target| folder.join(target));
        hops.push(real);
        match next {
            Ok(target) => path = target,
            Err(_) => break,
        }
    }
    hops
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
