//! The look for files in subdirectories, begun before the session that needs it.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::files;

/// How long after it began an answer still counts.
const STAYS: Duration = Duration::from_secs(2);

struct Ahead {
    began: Instant,
    root: PathBuf,
    names: Vec<String>,
    looking: JoinHandle<bool>,
}

static AHEAD: Mutex<Option<Ahead>> = Mutex::new(None);

/// Look for context files below `root` on a thread, for a process that is about to open a
/// session there. Only names are read, and no file is opened.
pub fn look_ahead(root: &Path) {
    let (root, names) = (
        root.to_path_buf(),
        crate::nested_names(&crate::default_files()),
    );
    let (in_root, wanted) = (root.clone(), names.clone());
    let began = Instant::now();
    let looking = std::thread::Builder::new().spawn(move || files::has_nested(&in_root, &wanted));
    let ahead = looking.ok().map(|looking| Ahead {
        began,
        root,
        names,
        looking,
    });
    *AHEAD.lock().unwrap_or_else(PoisonError::into_inner) = ahead;
}

/// Whether any of `names` exists in a subdirectory of `root`, as it was just now.
pub(crate) fn has_nested(root: &Path, names: &[String]) -> bool {
    let ahead = AHEAD.lock().unwrap_or_else(PoisonError::into_inner).take();
    ahead
        .filter(|ahead| ahead.root == root && ahead.names == names && ahead.began.elapsed() < STAYS)
        .and_then(|ahead| ahead.looking.join().ok())
        .unwrap_or_else(|| files::has_nested(root, names))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test, because a process looks ahead for one session.
    #[test]
    fn a_look_ahead_answers_once_and_only_what_it_looked_for() {
        let dir = tempfile::tempdir().unwrap();
        let (root, other) = (dir.path().join("root"), dir.path().join("other"));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(other.join("sub")).unwrap();
        let names = crate::nested_names(&crate::default_files());
        let nested = root.join("sub/AGENTS.md");

        look_ahead(&root);
        while AHEAD
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|ahead| !ahead.looking.is_finished())
        {
            std::thread::yield_now();
        }
        std::fs::write(&nested, "x").unwrap();
        assert!(!has_nested(&root, &names), "as it was when it looked");
        assert!(has_nested(&root, &names), "it looks again");

        look_ahead(&root);
        assert!(!has_nested(&other, &names), "another folder");
        look_ahead(&root);
        assert!(!has_nested(&root, &["NOTES.md".to_owned()]), "other names");
        look_ahead(&root);
        AHEAD.lock().unwrap().as_mut().unwrap().began -= STAYS;
        std::fs::remove_file(&nested).unwrap();
        assert!(!has_nested(&root, &names), "too long ago");
    }
}
