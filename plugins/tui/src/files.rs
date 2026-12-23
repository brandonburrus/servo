//! The files an `@` mention can name, as the completion list offers them.
//!
//! An index is a snapshot of the workspace's paths held in memory and filtered on
//! every keystroke, so a query has to stay cheap however large the workspace is:
//! each entry keeps its lower-cased spelling beside it, and the rows the last query
//! chose are kept beside the index, because the list asks for them several times
//! while one key is handled.

use std::cell::RefCell;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The most rows a query is answered with. The box shows five and scrolls through
/// the rest, and nobody scrolls through a thousand: a query that matches more is
/// asking to be typed further.
const ROWS: usize = 100;

/// The most paths a scan keeps. A workspace with more is offered as far as the walk
/// got before it stopped, which is a bounded cost and a list that is honest about
/// being the top of a very large tree: a path that is not in it can still be typed
/// in full.
const SCAN_LIMIT: usize = 20_000;

/// One path the list can offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    /// The path relative to the workspace, with `/` between its segments and one
    /// after a directory's name.
    pub(crate) path: String,
    pub(crate) dir: bool,
    lower: String,
    /// Where the last segment of `path` starts.
    name_at: usize,
    /// How many directories deep the entry is.
    depth: usize,
}

impl Entry {
    fn new(path: String, dir: bool) -> Self {
        let trimmed = path.trim_end_matches('/');
        let name_at = trimmed.rfind('/').map_or(0, |at| at + 1);
        let depth = trimmed.matches('/').count();
        Self {
            lower: path.to_ascii_lowercase(),
            path,
            dir,
            name_at,
            depth,
        }
    }

    /// The last segment, lower-cased.
    fn name(&self) -> &str {
        &self.lower[self.name_at..]
    }
}

/// The paths a workspace holds, in the order they are offered.
#[derive(Debug, Default)]
pub(crate) struct Index {
    entries: Vec<Entry>,
    /// Whether the paths are still being read, so that an empty list can say it is
    /// waiting rather than that nothing is there.
    pending: bool,
    /// The query the last answer was for, and the entries it chose.
    last: RefCell<Option<(String, Vec<usize>)>>,
}

impl Index {
    /// An index of `paths`, each with whether it is a directory.
    ///
    /// A path that cannot be written as a mention is left out: one with a quote, an
    /// angle bracket or a line break in its name has no spelling a line could carry
    /// back.
    pub(crate) fn new(paths: impl IntoIterator<Item = (String, bool)>) -> Self {
        let mut entries: Vec<Entry> = paths
            .into_iter()
            .filter(|(path, _)| !path.is_empty() && !path.contains(['"', '<', '>', '\n', '\r']))
            .map(|(path, dir)| {
                let path = match dir && !path.ends_with('/') {
                    true => format!("{path}/"),
                    false => path,
                };
                Entry::new(path, dir)
            })
            .collect();
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        entries.dedup_by(|a, b| a.path == b.path);
        Self {
            entries,
            pending: false,
            last: RefCell::new(None),
        }
    }

    /// An index with nothing in it yet, because the scan that will fill it is
    /// still running.
    pub(crate) fn scanning() -> Self {
        Self {
            pending: true,
            ..Self::default()
        }
    }

    pub(crate) fn pending(&self) -> bool {
        self.pending
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entries `query` asks for, best first.
    ///
    /// A path that begins with the query comes first, which is how a directory is
    /// walked into one segment at a time; then a file whose name begins with it,
    /// one whose name holds it, and one whose path does. Within each, the
    /// shallower the better, and then the order of the paths. An empty query is
    /// every path, which is the top of the workspace first. Matching ignores ASCII
    /// case, but a path that is the query spelled exactly offers nothing: it is
    /// already what was typed. A path that differs from it only in case is still
    /// offered, because on a filesystem that tells the two apart the query names
    /// nothing, and taking the row is what corrects the spelling.
    pub(crate) fn matching(&self, typed: &str) -> Vec<&Entry> {
        let query = typed.to_ascii_lowercase();
        if let Some((kept, rows)) = &*self.last.borrow()
            && kept == typed
        {
            return rows.iter().map(|&at| &self.entries[at]).collect();
        }
        let mut hits: Vec<(u8, usize, usize)> = Vec::new();
        for (at, entry) in self.entries.iter().enumerate() {
            if entry.path == typed {
                continue;
            }
            let tier = if entry.lower.starts_with(&query) {
                0
            } else if entry.name().starts_with(&query) {
                1
            } else if entry.name().contains(&query) {
                2
            } else if entry.lower.contains(&query) {
                3
            } else {
                continue;
            };
            hits.push((tier, entry.depth, at));
        }
        hits.sort_unstable();
        hits.truncate(ROWS);
        let rows: Vec<usize> = hits.into_iter().map(|(_, _, at)| at).collect();
        let answer = rows.iter().map(|&at| &self.entries[at]).collect();
        *self.last.borrow_mut() = Some((typed.to_owned(), rows));
        answer
    }

    /// Whether `query` spells a file in full, exactly as the workspace does, which
    /// leaves nothing to choose.
    pub(crate) fn names_file(&self, query: &str) -> bool {
        self.entries
            .iter()
            .any(|entry| !entry.dir && entry.path == query)
    }
}

/// The files and directories under `root` that a mention may name.
///
/// What `.gitignore` rules out is left out, hidden entries are left out, and a
/// symlink is neither: it may point anywhere, and a mention is only ever expanded
/// from inside the workspace. The walk is sorted so that a workspace too large to
/// be read whole is cut at the same place every time.
pub(crate) fn scan(root: &Path) -> Index {
    let walk = ignore::WalkBuilder::new(root)
        .require_git(false)
        .follow_links(false)
        .sort_by_file_name(Ord::cmp)
        .build();
    let mut found = Vec::new();
    for entry in walk.flatten() {
        if entry.depth() == 0 {
            continue;
        }
        let Some(kind) = entry.file_type() else {
            continue;
        };
        if !kind.is_dir() && !kind.is_file() {
            continue;
        }
        let Some(path) = entry.path().strip_prefix(root).ok().and_then(Path::to_str) else {
            continue;
        };
        found.push((path.replace(MAIN_SEPARATOR, "/"), kind.is_dir()));
        if found.len() >= SCAN_LIMIT {
            break;
        }
    }
    Index::new(found)
}

/// Where a scan running on its own thread leaves its answer.
pub(crate) type Slot = Arc<Mutex<Option<Index>>>;

/// Scan `root` without holding up the surface, which draws on the thread that
/// would otherwise be walking.
///
/// A thread that cannot be started answers with an empty index at once, so the
/// list says there is nothing rather than waiting for an answer that is not coming.
pub(crate) fn scan_in_background(root: PathBuf) -> Slot {
    let slot = Slot::default();
    let answer = Arc::clone(&slot);
    let started = std::thread::Builder::new()
        .name("servo-files".to_owned())
        .spawn(move || {
            let index = scan(&root);
            if let Ok(mut held) = answer.lock() {
                *held = Some(index);
            }
        });
    if started.is_err()
        && let Ok(mut held) = slot.lock()
    {
        *held = Some(Index::default());
    }
    slot
}

#[cfg(test)]
mod tests;
