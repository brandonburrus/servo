//! Finding the file a command's name runs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::examine::Surroundings;
use super::line::Places;
use super::links::Links;

/// Looks names up on the `PATH` a line runs with, once each.
pub(super) struct Tools<'a> {
    around: &'a Surroundings,
    links: &'a Links,
    found: RefCell<HashMap<String, Option<Found>>>,
}

#[derive(Clone)]
struct Found {
    /// The file, with links followed.
    file: PathBuf,
    /// No folder searched before it depends on where the line stands.
    settled: bool,
}

impl<'a> Tools<'a> {
    pub(super) fn new(around: &'a Surroundings, links: &'a Links) -> Self {
        Self {
            around,
            links,
            found: RefCell::default(),
        }
    }

    fn find(&self, name: &str) -> Option<Found> {
        if let Some(found) = self.found.borrow().get(name) {
            return found.clone();
        }
        let mut settled = true;
        let found = self.around.path.as_ref().and_then(|path| {
            std::env::split_paths(path).find_map(|folder| {
                settled &= folder.is_absolute();
                let file = self.around.dir.join(folder).join(name);
                is_program(&file).then(|| Found {
                    file: self.links.follow(&file),
                    settled,
                })
            })
        });
        self.found
            .borrow_mut()
            .insert(name.to_owned(), found.clone());
        found
    }

    /// The file `name` runs, with links followed.
    pub(super) fn on_path(&self, name: &str) -> Option<PathBuf> {
        self.find(name).map(|found| found.file)
    }

    /// The file `name` runs, when nothing the line's commands could have written
    /// can stand in for it.
    pub(super) fn real(&self, name: &str) -> Option<PathBuf> {
        self.find(name)
            .filter(|found| found.settled && !self.can_be_written(&found.file))
            .filter(|found| self.is_usual(name, &found.file))
            .map(|found| found.file)
    }

    /// Whether the line runs in a named shell that changed `PATH`.
    pub(super) fn on_changed_path(&self) -> bool {
        self.usual_path().is_some()
    }

    fn usual_path(&self) -> Option<&OsString> {
        self.around.shell.as_ref()?.usual_path.as_ref()
    }

    /// Whether `file` is what `name` runs outside the named shell as well.
    fn is_usual(&self, name: &str, file: &Path) -> bool {
        self.usual_path().is_none_or(|path| {
            std::env::split_paths(path)
                .map(|folder| self.around.dir.join(folder).join(name))
                .find(|usual| is_program(usual))
                .is_some_and(|usual| self.links.follow(&usual) == file)
        })
    }

    /// Whether running `name` in `place` starts nothing, because no folder searched
    /// has it. One that is not absolute is searched from there.
    pub(super) fn absent(&self, name: &str, place: &Path) -> bool {
        self.around.path.as_ref().is_some_and(|path| {
            std::env::split_paths(path).all(|folder| !is_program(&place.join(folder).join(name)))
        })
    }

    /// Whether the line's commands could have written `path`, which has its links
    /// followed.
    pub(super) fn can_be_written(&self, path: &Path) -> bool {
        let inside = |folder: &Path| path.starts_with(self.links.folder(folder));
        inside(&self.around.checkout)
            || inside(&self.around.dir)
            || self.around.writable.iter().any(|folder| inside(folder))
            || (!self.around.confined
                && ["/tmp", "/var/tmp"]
                    .iter()
                    .any(|folder| inside(Path::new(folder))))
    }

    /// Whether `written`, a name with a path in it, is the file its last part
    /// alone would run, from every place the command may be in.
    pub(super) fn is_itself(&self, written: &str, places: &Places) -> bool {
        let Some(name) = Path::new(written)
            .file_name()
            .and_then(|name| name.to_str())
        else {
            return false;
        };
        let Some(real) = self.on_path(name) else {
            return false;
        };
        places.iter().all(|place| match place {
            Some(place) => self.links.follow(&place.join(written)) == real,
            None => written.starts_with('/') && self.links.follow(Path::new(written)) == real,
        })
    }
}

#[cfg(unix)]
pub(crate) fn is_program(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(file)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
pub(crate) fn is_program(file: &Path) -> bool {
    file.is_file()
}
