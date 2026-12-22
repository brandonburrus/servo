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
mod tests {
    use super::*;

    fn index() -> Index {
        Index::new(
            [
                ("README.md", false),
                ("src", true),
                ("src/main.rs", false),
                ("src/tui", true),
                ("src/tui/main.rs", false),
                ("src/tui/menu.rs", false),
                ("docs/Main Guide.md", false),
                ("target/debug/main", false),
            ]
            .map(|(path, dir)| (path.to_owned(), dir)),
        )
    }

    fn paths(rows: Vec<&Entry>) -> Vec<&str> {
        rows.into_iter().map(|entry| entry.path.as_str()).collect()
    }

    /// With nothing typed, the top of the workspace comes first and the rest in
    /// path order: what `@` alone is for is finding where to start.
    #[test]
    fn an_empty_query_offers_the_shallowest_paths_first() {
        let index = index();
        assert_eq!(
            paths(index.matching("")),
            vec![
                "README.md",
                "src/",
                "docs/Main Guide.md",
                "src/main.rs",
                "src/tui/",
                "src/tui/main.rs",
                "src/tui/menu.rs",
                "target/debug/main",
            ]
        );
    }

    /// A directory is a path too, and typed with its slash it offers what is in it.
    #[test]
    fn a_directory_is_walked_into_by_typing_its_slash() {
        let index = index();
        assert_eq!(
            paths(index.matching("src/")),
            vec![
                "src/main.rs",
                "src/tui/",
                "src/tui/main.rs",
                "src/tui/menu.rs"
            ],
            "its children, nearest first, and not itself"
        );
        assert_eq!(
            paths(index.matching("src/t")),
            vec!["src/tui/", "src/tui/main.rs", "src/tui/menu.rs"]
        );
    }

    /// A name begins the match before it is merely in the path, and case is not
    /// something to get wrong.
    #[test]
    fn a_name_that_begins_with_the_query_comes_before_one_that_holds_it() {
        let index = index();
        assert_eq!(
            paths(index.matching("MAIN")),
            vec![
                "docs/Main Guide.md",
                "src/main.rs",
                "src/tui/main.rs",
                "target/debug/main",
            ]
        );
        assert_eq!(
            paths(index.matching("ui/m")),
            vec!["src/tui/main.rs", "src/tui/menu.rs"]
        );
        assert_eq!(paths(index.matching("zzz")), Vec::<&str>::new());
    }

    #[test]
    fn a_path_spelled_in_full_leaves_nothing_to_choose() {
        let index = index();
        assert!(index.names_file("src/main.rs"));
        assert!(
            !index.names_file("src/"),
            "a directory is still walked into"
        );
        assert!(!index.names_file("src/mai"));
    }

    /// A path typed in another case is not a path on a filesystem that tells the two
    /// apart: it is still offered, spelled as it is, so that taking the row mends it.
    #[test]
    fn a_path_in_the_wrong_case_is_offered_in_the_right_one() {
        let index = Index::new([("README.md".to_owned(), false)]);
        assert!(!index.names_file("readme.md"));
        assert_eq!(paths(index.matching("readme.md")), vec!["README.md"]);
        assert!(index.names_file("README.md"));
        assert!(
            index.matching("README.md").is_empty(),
            "spelled exactly, nothing is left to choose"
        );
        assert_eq!(
            paths(index.matching("readme.md")),
            vec!["README.md"],
            "a query kept from the exact spelling is not the answer for this one"
        );
    }

    /// A path a line could not carry back is not offered, and a directory is
    /// always spelled with its slash.
    #[test]
    fn a_path_that_cannot_be_written_as_a_mention_is_left_out() {
        let index = Index::new(
            [
                ("odd\"name", false),
                ("two\nlines", false),
                ("angle<name", false),
                ("angle>name", false),
                ("dir", true),
                ("dir", true),
            ]
            .map(|(path, dir)| (path.to_owned(), dir)),
        );
        assert_eq!(paths(index.matching("")), vec!["dir/"]);
        assert!(Index::default().is_empty());
        assert!(index.matching("x").is_empty());
    }

    /// The answer to the same query is the same answer, from the second time on.
    #[test]
    fn the_last_query_is_answered_from_what_was_kept() {
        let index = index();
        let first = paths(index.matching("men"));
        assert_eq!(first, vec!["src/tui/menu.rs"]);
        assert_eq!(paths(index.matching("men")), first);
        assert_eq!(
            paths(index.matching("Men")),
            first,
            "case changes nothing about what matches"
        );
        assert_eq!(
            paths(index.matching("main")).len(),
            4,
            "another query is its own"
        );
    }

    /// A query answers with at most as many rows as the box can sensibly be walked
    /// through.
    #[test]
    fn a_query_is_answered_with_a_bounded_number_of_rows() {
        let index = Index::new((0..500).map(|n| (format!("file{n:03}.txt"), false)));
        assert_eq!(index.matching("").len(), ROWS);
        assert_eq!(index.matching("file4").len(), ROWS);
        assert_eq!(index.matching("file499.txt").len(), 0, "spelled in full");
    }

    fn write(root: &Path, path: &str, text: &str) {
        let at = root.join(path);
        std::fs::create_dir_all(at.parent().expect("a parent")).expect("the directory");
        std::fs::write(at, text).expect("the file");
    }

    /// A scan offers what a person would reach for: the files and directories of
    /// the workspace, relative to it, with what its `.gitignore` rules out, what is
    /// hidden, and what is only a link left out.
    #[test]
    fn a_scan_offers_the_workspace_and_leaves_out_what_is_not_worth_offering() {
        let root = tempfile::tempdir().expect("a workspace");
        write(root.path(), "README.md", "");
        write(root.path(), "src/main.rs", "");
        write(root.path(), "src/deep/mod.rs", "");
        write(root.path(), "target/debug/servo", "");
        write(root.path(), ".gitignore", "target/\n*.log\n");
        write(root.path(), "build.log", "");
        write(root.path(), ".env", "");
        write(root.path(), ".git/config", "");
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hosts", root.path().join("hosts")).expect("a link");

        let index = scan(root.path());
        assert_eq!(
            paths(index.matching("")),
            vec![
                "README.md",
                "src/",
                "src/deep/",
                "src/main.rs",
                "src/deep/mod.rs"
            ]
        );
        assert!(!index.pending());
    }

    /// A workspace that is not there is an empty list and not a failure.
    #[test]
    fn a_scan_of_nothing_is_an_empty_index() {
        let root = tempfile::tempdir().expect("a workspace");
        assert!(scan(&root.path().join("gone")).is_empty());
        assert!(scan(root.path()).is_empty());
        assert!(Index::scanning().pending());
        assert!(Index::scanning().is_empty());
    }

    /// The answer of a scan on its own thread arrives in the slot it was given.
    #[test]
    fn a_background_scan_leaves_its_answer_in_the_slot() {
        let root = tempfile::tempdir().expect("a workspace");
        write(root.path(), "a.txt", "");
        let slot = scan_in_background(root.path().to_path_buf());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let index = loop {
            if let Some(index) = slot.lock().expect("the slot").take() {
                break index;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the scan never answered"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(paths(index.matching("")), vec!["a.txt"]);
    }
}
