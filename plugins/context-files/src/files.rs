//! Reading context files: capped, deduplicated, and found without walking the
//! whole tree.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

/// How much of one file the model is shown: the spec's `bytes / 4` token
/// estimate, and a line count, whichever is hit first.
///
/// One file cannot crowd the system prompt out of the context window, and a file
/// of very short lines cannot either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    pub(crate) bytes: usize,
    pub(crate) lines: usize,
}

impl Limits {
    pub(crate) fn new(tokens: usize, lines: usize) -> Self {
        Self {
            bytes: tokens.saturating_mul(4),
            lines,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new(crate::DEFAULT_MAX_TOKENS, crate::DEFAULT_MAX_LINES)
    }
}

/// Directory entries the startup scan reads before it gives up. A bound rather than
/// a depth limit: a shallow monorepo and a deep one both stay cheap. Past it the
/// answer is "no nested files", which only costs the one-line hint in the prompt.
const SCAN_LIMIT: usize = 20_000;

const SKIPPED_DIRS: [&str; 2] = ["target", "node_modules"];

/// The start of a text within [`Limits`], and how long the whole of it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Excerpt {
    pub(crate) text: String,
    pub(crate) total: u64,
}

impl Excerpt {
    /// The text under a header, with a footer saying where the rest is when it was cut.
    pub(crate) fn render(&self, label: &str) -> String {
        let mut out = self.text.trim_end().to_owned();
        if (self.text.len() as u64) < self.total {
            out.push_str(&format!(
                "\n[truncated: shown {} of {} bytes; read {label} for the rest]",
                self.text.len(),
                self.total
            ));
        }
        out
    }
}

/// Cap a text already in memory, cutting on a line and a character boundary.
#[cfg(test)]
pub(crate) fn cap(text: &str, limits: Limits) -> Excerpt {
    cap_of(text, limits, text.len() as u64)
}

#[cfg(feature = "fuzz")]
pub(crate) fn fuzz_excerpt(text: &str, tokens: usize, lines: usize, label: &str) -> String {
    cap_of(text, Limits::new(tokens, lines), text.len() as u64).render(label)
}

/// [`cap`] for a text that is itself only the start of something `total` bytes long.
pub(crate) fn cap_of(text: &str, limits: Limits, total: u64) -> Excerpt {
    Excerpt {
        text: clip(text, limits),
        total,
    }
}

/// Whether `path` resolves, through any links, to somewhere inside `root`.
///
/// A repository can contain a symlink to any file the user can read. What it
/// points at is not the repository's, so it is never read as context: a link whose
/// target stays inside the workspace is fine, one that leaves it is skipped.
pub(crate) fn contained(root: &Path, path: &Path) -> bool {
    match (fs::canonicalize(root), fs::canonicalize(path)) {
        (Ok(root), Ok(path)) => path.starts_with(root),
        _ => false,
    }
}

/// At most `max` bytes from the start of a text file, and the file's whole length.
///
/// Cut on a character boundary. `None` when it is missing, not a file, or not text.
pub(crate) fn read_prefix(path: &Path, max: usize) -> Option<(String, u64)> {
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(max as u64 + 4).read_to_end(&mut bytes).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let total = meta.len();
    if total > max as u64 {
        bytes.truncate(max);
    }
    let valid = match std::str::from_utf8(&bytes) {
        Ok(_) => bytes.len(),
        // An incomplete character at the cut is fine; at the end of the file it is not text.
        Err(error) if error.error_len().is_none() && total > max as u64 => error.valid_up_to(),
        Err(_) => return None,
    };
    bytes.truncate(valid);
    Some((String::from_utf8(bytes).ok()?, total))
}

/// The first `limits.lines` lines of `text`, then at most `limits.bytes` bytes of
/// those, cut on a character boundary.
fn clip(text: &str, limits: Limits) -> String {
    let mut end = 0;
    for line in text.split_inclusive('\n').take(limits.lines) {
        end += line.len();
    }
    end = end.min(limits.bytes);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// The start of a file, or `None` when it is missing, not a file, or not text.
///
/// Only the capped prefix is read, so a multi-gigabyte `AGENTS.md` costs what a
/// small one does.
pub(crate) fn excerpt(path: &Path, limits: Limits) -> Option<Excerpt> {
    let (text, total) = read_prefix(path, limits.bytes)?;
    Some(cap_of(&text, limits, total))
}

/// The root files that exist, in list order, as `(label, excerpt)`.
///
/// A file reached twice is shown once: a `CLAUDE.md` that is a symlink to
/// `AGENTS.md` is one file, and two different files with the same text are one
/// instruction, not two.
pub(crate) fn root_files(root: &Path, names: &[String], limits: Limits) -> Vec<(String, Excerpt)> {
    let mut paths = HashSet::new();
    let mut texts = HashSet::new();
    let mut found = Vec::new();
    for name in names {
        let path = root.join(name);
        let Ok(canonical) = fs::canonicalize(&path) else {
            continue;
        };
        if !contained(root, &canonical) || !paths.insert(canonical) {
            continue;
        }
        let Some(excerpt) = excerpt(&path, limits) else {
            continue;
        };
        if excerpt.text.trim().is_empty() {
            continue;
        }
        // Only a whole file can be the same instruction as another: two files that
        // merely start alike differ in what the model is told to go and read.
        let complete = excerpt.text.len() as u64 == excerpt.total;
        if complete && !texts.insert(excerpt.text.clone()) {
            continue;
        }
        found.push((name.clone(), excerpt));
    }
    found
}

/// Whether any of `names` exists in a subdirectory of `root`.
pub(crate) fn has_nested(root: &Path, names: &[String]) -> bool {
    if names.is_empty() {
        return false;
    }
    let mut seen = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > SCAN_LIMIT {
                return false;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if kind.is_dir() {
                if !name.starts_with('.') && !SKIPPED_DIRS.contains(&&*name) {
                    stack.push(entry.path());
                }
            } else if dir != root && names.iter().any(|wanted| wanted == &*name) {
                return true;
            }
        }
    }
    false
}

/// The nearest directory at or above `path` that exists, never above `root`.
pub(crate) fn nearest_dir(root: &Path, path: &Path) -> PathBuf {
    let mut here = path;
    loop {
        if here.is_dir() {
            return here.to_path_buf();
        }
        match here.parent() {
            Some(parent) if parent.starts_with(root) => here = parent,
            _ => return root.to_path_buf(),
        }
    }
}

/// The context files between `root` (exclusive) and the directory `path` is in,
/// shallowest first, so a deeper file reads as the more specific one.
pub(crate) fn nested_for(root: &Path, path: &Path, names: &[String]) -> Vec<PathBuf> {
    let dir = nearest_dir(root, path);
    let Ok(below) = dir.strip_prefix(root) else {
        return Vec::new();
    };
    let mut here = root.to_path_buf();
    let mut found = Vec::new();
    for part in below.components() {
        here.push(part);
        for name in names {
            let candidate = here.join(name);
            if candidate.is_file() {
                found.push(candidate);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests;
