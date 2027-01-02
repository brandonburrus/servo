//! The files of a workspace, as an `@` that is being typed can go on.
//!
//! A session reads its workspace once somebody asks, and holds one snapshot of its paths
//! whoever asks and however often: a client asks with every key. Asking never waits for
//! the disk. A snapshot that has grown old is still offered while the next is read.

use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::{Completion, Completions};

use super::Folder;

/// The most rows an answer has. A list shows a few and scrolls through the rest, and
/// nobody scrolls through a thousand: a query that matches more is asking to be typed
/// further.
pub(crate) const ROWS: usize = 100;

/// The most bytes the rows of an answer come to, whatever they say.
const BYTES: usize = 64 * 1024;

/// The most paths a scan keeps. A workspace with more is offered as far as the walk
/// got before it stopped, which is a bounded cost and a list that is honest about
/// being the top of a very large tree: a path that is not in it can still be typed
/// in full.
pub(crate) const SCAN_LIMIT: usize = 20_000;

/// How long what was read of a workspace is offered before it is read again.
const FRESH: Duration = Duration::from_secs(5);

/// The files a session offers, shared by everything that asks it.
#[derive(Clone, Default)]
pub(crate) struct Workspace(Arc<Mutex<Held>>);

#[derive(Default)]
struct Held {
    /// What `index` was read from.
    folder: Option<Folder>,
    index: Arc<Index>,
    /// When it was read, once it was.
    read: Option<Instant>,
    /// Whether it is being read now.
    reading: bool,
}

impl Workspace {
    /// The paths of `folder` that finish `typed`, as far as they are known, and whether
    /// more of it is being read.
    pub(crate) fn complete(&self, folder: &Folder, typed: &str) -> Completions {
        let (index, reading) = {
            let mut held = self.held();
            // Nothing of another folder is offered, nor what was not protected before.
            if held.folder.as_ref() != Some(folder) {
                *held = Held {
                    folder: Some(folder.clone()),
                    ..Held::default()
                };
            }
            let old = held.read.is_none_or(|at| at.elapsed() >= FRESH);
            if old && !held.reading {
                held.reading = true;
                let (workspace, folder) = (self.clone(), folder.clone());
                tokio::task::spawn_blocking(move || workspace.read(&folder));
            }
            (Arc::clone(&held.index), held.reading)
        };
        let paths = index.matching(typed).into_iter();
        let rows = paths.map(|path| Completion::new(path, ""));
        Completions::new(bounded(rows)).with_reading(reading)
    }

    fn read(&self, folder: &Folder) {
        let index = Arc::new(scan(folder));
        let mut held = self.held();
        if held.folder.as_ref() == Some(folder) {
            held.index = index;
            held.read = Some(Instant::now());
            held.reading = false;
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// As many of `rows` as an answer has room for.
pub(crate) fn bounded(rows: impl IntoIterator<Item = Completion>) -> Vec<Completion> {
    let mut room = BYTES;
    let fits = |row: &Completion| {
        let label = row.label.as_ref().map_or(0, String::len);
        let size = row.value.len() + label + row.detail.len();
        room = room.saturating_sub(size + 1);
        room > 0
    };
    rows.into_iter().take(ROWS).take_while(fits).collect()
}

/// One path that can be offered.
#[derive(Debug)]
struct Entry {
    /// The path relative to the workspace, with `/` between its segments and one
    /// after a directory's name.
    path: String,
    dir: bool,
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

/// The paths a workspace holds, each with its lower-cased spelling beside it: a query has
/// to stay cheap however large the workspace is.
#[derive(Debug, Default)]
pub(crate) struct Index {
    entries: Vec<Entry>,
}

impl Index {
    /// An index of `paths`, each with whether it is a directory.
    ///
    /// A path that cannot be written as a mention is left out: one with a quote, an
    /// angle bracket or a line break in its name has no spelling a line could carry
    /// back.
    pub(crate) fn new(paths: impl IntoIterator<Item = (String, bool)>) -> Self {
        let fits = |path: &str| !path.contains(['"', '<', '>', '\n', '\r']);
        Self::of(paths.into_iter().filter(|(path, _)| fits(path)))
    }

    /// The file whose path ends with the segments of `end`, when it is the only one.
    pub(crate) fn only_file(&self, end: &str) -> Option<&str> {
        let ends = |path: &str| {
            let above = path.strip_suffix(end);
            above.is_some_and(|above| above.is_empty() || above.ends_with('/'))
        };
        let files = self.entries.iter().filter(|entry| !entry.dir);
        let mut found = files.filter(|entry| ends(&entry.path));
        let first = found.next()?;
        found.next().is_none().then_some(first.path.as_str())
    }

    pub(crate) fn files(&self) -> impl Iterator<Item = &str> {
        let files = self.entries.iter().filter(|entry| !entry.dir);
        files.map(|entry| entry.path.as_str())
    }

    /// An index of `paths`, whatever they are called.
    pub(crate) fn of(paths: impl IntoIterator<Item = (String, bool)>) -> Self {
        let mut entries: Vec<Entry> = paths
            .into_iter()
            .filter(|(path, _)| !path.is_empty())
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
        Self { entries }
    }

    /// The files that `typed` finds: those whose name begins with it, then those whose name
    /// holds it, then those whose path does. Within each, the shorter name first. The
    /// [`loosely`] found ones come last.
    pub(crate) fn named(&self, typed: &str) -> Vec<&str> {
        let query = typed.to_ascii_lowercase();
        let mut hits: Vec<(u8, usize, usize)> = Vec::new();
        for (at, entry) in self.entries.iter().enumerate().filter(|(_, it)| !it.dir) {
            let tier = match entry.name().find(&query) {
                Some(0) => 0,
                Some(_) => 1,
                None if entry.lower.contains(&query) => 2,
                None => {
                    hits.extend(
                        loosely(entry, &query).map(|(tier, spread)| (3 + tier, spread, at)),
                    );
                    continue;
                }
            };
            hits.push((tier, entry.name().len(), at));
        }
        hits.sort_unstable();
        hits.truncate(ROWS);
        let paths = hits.into_iter();
        paths
            .map(|(_, _, at)| self.entries[at].path.as_str())
            .collect()
    }

    /// The paths `typed` asks for, best first.
    ///
    /// The file it names in full comes first, so that whoever asked can tell. Then a
    /// path that begins with the query, which is how a directory is walked into one
    /// segment at a time; then a file whose name begins with it, one whose name holds
    /// it, and one whose path does. Within each, the shallower the better, and then the
    /// order of the paths. The [`loosely`] found ones come last. An empty query is every path, which is the top of the
    /// workspace first. Matching ignores ASCII case, but a path that differs from the
    /// query only in case is not named by it: on a filesystem that tells the two apart
    /// the query names nothing, and taking the row is what corrects the spelling. A
    /// directory typed in full offers what is in it and not itself.
    pub(crate) fn matching(&self, typed: &str) -> Vec<&str> {
        let query = typed.to_ascii_lowercase();
        let mut hits: Vec<(u8, usize, usize)> = Vec::new();
        for (at, entry) in self.entries.iter().enumerate() {
            let tier = if entry.path == typed {
                if entry.dir {
                    continue;
                }
                0
            } else if entry.lower.starts_with(&query) {
                1
            } else if entry.name().starts_with(&query) {
                2
            } else if entry.name().contains(&query) {
                3
            } else if entry.lower.contains(&query) {
                4
            } else {
                hits.extend(loosely(entry, &query).map(|(tier, spread)| (5 + tier, spread, at)));
                continue;
            };
            hits.push((tier, entry.depth, at));
        }
        hits.sort_unstable();
        hits.truncate(ROWS);
        let paths = hits.into_iter();
        paths
            .map(|(_, _, at)| self.entries[at].path.as_str())
            .collect()
    }
}

/// Whether `query` finds `entry` without standing in it as it is, and how well: 0 when the
/// path holds each word of it, in any order, and 1 when the letters are there in their order
/// with others between them, as `sesrow` is in `session_row.ts`. The second number is smaller
/// the closer the letters are to one another.
fn loosely(entry: &Entry, query: &str) -> Option<(u8, usize)> {
    let mut words = query.split_whitespace().peekable();
    words.peek()?;
    if words.all(|word| entry.lower.contains(word)) {
        return Some((0, entry.name().len()));
    }
    let letters: Vec<u8> = query
        .bytes()
        .filter(|it| !it.is_ascii_whitespace())
        .collect();
    // Any two letters are in most names.
    if letters.len() < 3 {
        return None;
    }
    let text = match query.contains('/') {
        true => entry.lower.as_str(),
        false => entry.name(),
    };
    spread(text.as_bytes(), &letters).map(|spread| (1, spread))
}

/// Over how many bytes of `text` the `letters` are, when they are there in their order and
/// the first of them begins a word.
fn spread(text: &[u8], letters: &[u8]) -> Option<usize> {
    let (first, rest) = letters.split_first()?;
    let begins = |at: &usize| {
        at.checked_sub(1)
            .is_none_or(|it| !text[it].is_ascii_alphanumeric())
    };
    let from = |start: usize| {
        let mut end = start;
        for letter in rest {
            end += 1 + text[end + 1..].iter().position(|it| it == letter)?;
        }
        Some(end - start)
    };
    (0..text.len())
        .filter(|at| text[*at] == *first)
        .filter(begins)
        .filter_map(from)
        .min()
}

/// The files and directories of `folder` that a mention may name.
///
/// What `.gitignore` rules out is left out, hidden entries are left out, and a
/// symlink is neither: it may point anywhere, and a mention is only ever expanded
/// from inside the workspace. So is what the sandbox protects, whose names say
/// something about it. The walk is sorted so that a workspace too large to be read
/// whole is cut at the same place every time.
pub(crate) fn scan(folder: &Folder) -> Index {
    // Compared as they really are, since either may have a link in it.
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let root = real(&folder.root);
    let protected: Vec<PathBuf> = folder.protected.iter().map(|path| real(path)).collect();
    let walk = ignore::WalkBuilder::new(&root)
        .require_git(false)
        .follow_links(false)
        .sort_by_file_name(Ord::cmp)
        .filter_entry(move |entry| {
            entry.file_name() != ".git"
                && !protected.iter().any(|path| entry.path().starts_with(path))
        })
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
        let Some(path) = entry.path().strip_prefix(&root).ok().and_then(Path::to_str) else {
            continue;
        };
        found.push((path.replace(MAIN_SEPARATOR, "/"), kind.is_dir()));
        if found.len() >= SCAN_LIMIT {
            break;
        }
    }
    Index::new(found)
}

#[cfg(test)]
mod tests;
