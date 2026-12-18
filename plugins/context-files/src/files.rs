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
mod tests {
    use super::*;
    use std::fs;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_short_file_is_read_whole() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), "be brief\n").unwrap();
        let excerpt = excerpt(&dir.path().join("AGENTS.md"), Limits::default()).unwrap();
        assert_eq!(excerpt.total, 9);
        assert_eq!(excerpt.render("AGENTS.md"), "be brief");
    }

    #[test]
    fn a_long_file_is_cut_with_a_footer_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), "x".repeat(7000)).unwrap();
        let excerpt = excerpt(&dir.path().join("AGENTS.md"), Limits::default()).unwrap();
        assert_eq!(excerpt.text.len(), Limits::default().bytes);
        let shown = excerpt.render("AGENTS.md");
        assert!(
            shown.ends_with("[truncated: shown 6000 of 7000 bytes; read AGENTS.md for the rest]")
        );
    }

    #[test]
    fn the_cut_never_splits_a_character() {
        let dir = tempfile::tempdir().unwrap();
        // 'é' is two bytes, so a cap at an odd offset lands inside one.
        let text = format!("a{}", "é".repeat(4000));
        fs::write(dir.path().join("AGENTS.md"), &text).unwrap();
        let excerpt = excerpt(&dir.path().join("AGENTS.md"), Limits::default()).unwrap();
        assert!(excerpt.text.len() <= Limits::default().bytes);
        assert!(excerpt.text.ends_with('é'));
        let capped = cap(&text, Limits::default());
        assert_eq!(capped, excerpt);
    }

    #[test]
    fn the_token_limit_sets_the_byte_cap() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), "z".repeat(1000)).unwrap();
        let limits = Limits::new(50, 500);
        let excerpt = excerpt(&dir.path().join("AGENTS.md"), limits).unwrap();
        assert_eq!(excerpt.text.len(), 200);
        assert!(
            excerpt
                .render("AGENTS.md")
                .contains("shown 200 of 1000 bytes")
        );
    }

    #[test]
    fn the_line_limit_cuts_a_file_of_short_lines_before_the_token_limit_does() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), "a\n".repeat(100)).unwrap();
        let excerpt = excerpt(&dir.path().join("AGENTS.md"), Limits::new(1500, 10)).unwrap();
        assert_eq!(excerpt.text.lines().count(), 10);
        assert_eq!(excerpt.total, 200);
        assert!(
            excerpt
                .render("AGENTS.md")
                .contains("[truncated: shown 20 of 200 bytes")
        );
        let capped = cap(&"b\n".repeat(100), Limits::new(1500, 3));
        assert_eq!(capped.text, "b\nb\nb\n");
    }

    #[test]
    fn a_file_within_both_limits_is_whole() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), "one\ntwo\n").unwrap();
        let excerpt = excerpt(&dir.path().join("AGENTS.md"), Limits::new(1, 2)).unwrap();
        assert_eq!(excerpt.text, "one\n");
        let whole = excerpt_of("one\ntwo\n", Limits::new(100, 2));
        assert_eq!(whole.text, "one\ntwo\n");
        assert_eq!(whole.render("x"), "one\ntwo");
    }

    fn excerpt_of(text: &str, limits: Limits) -> Excerpt {
        cap(text, limits)
    }

    #[test]
    fn binary_and_missing_files_are_not_context() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), [0xff, 0xfe, 0x00, 0x01]).unwrap();
        assert_eq!(
            excerpt(&dir.path().join("AGENTS.md"), Limits::default()),
            None
        );
        assert_eq!(
            excerpt(&dir.path().join("CLAUDE.md"), Limits::default()),
            None
        );
        assert_eq!(
            excerpt(dir.path(), Limits::default()),
            None,
            "a directory is not a file"
        );
    }

    #[test]
    fn a_symlink_to_another_root_file_is_shown_once() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), "rules").unwrap();
        std::os::unix::fs::symlink("AGENTS.md", dir.path().join("CLAUDE.md")).unwrap();
        fs::write(dir.path().join("GEMINI.md"), "rules").unwrap();
        fs::write(dir.path().join("CONTEXT.md"), "other").unwrap();
        let found = root_files(
            dir.path(),
            &names(&[
                "AGENTS.md",
                "CLAUDE.md",
                "GEMINI.md",
                "CONTEXT.md",
                "MISSING.md",
            ]),
            Limits::default(),
        );
        let labels: Vec<&str> = found.iter().map(|(label, _)| label.as_str()).collect();
        assert_eq!(labels, ["AGENTS.md", "CONTEXT.md"]);
    }

    #[test]
    fn an_empty_file_contributes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), "  \n").unwrap();
        assert!(root_files(dir.path(), &names(&["AGENTS.md"]), Limits::default()).is_empty());
    }

    #[test]
    fn nested_files_are_found_below_the_root_only() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), "root").unwrap();
        assert!(!has_nested(dir.path(), &names(&["AGENTS.md"])));
        fs::create_dir_all(dir.path().join("a/b")).unwrap();
        fs::write(dir.path().join("a/b/AGENTS.md"), "deep").unwrap();
        assert!(has_nested(dir.path(), &names(&["AGENTS.md"])));
        assert!(!has_nested(dir.path(), &names(&["CLAUDE.md"])));
        assert!(!has_nested(dir.path(), &[]));
    }

    #[test]
    fn the_scan_skips_hidden_and_build_directories() {
        let dir = tempfile::tempdir().unwrap();
        for skipped in [".git", "target", "node_modules"] {
            fs::create_dir_all(dir.path().join(skipped).join("pkg")).unwrap();
            fs::write(dir.path().join(skipped).join("pkg/AGENTS.md"), "x").unwrap();
        }
        assert!(!has_nested(dir.path(), &names(&["AGENTS.md"])));
    }

    #[test]
    fn nested_files_come_shallowest_first_and_stop_at_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("a/b/c")).unwrap();
        fs::create_dir_all(dir.path().join("a/other")).unwrap();
        fs::write(dir.path().join("AGENTS.md"), "root").unwrap();
        fs::write(dir.path().join("a/AGENTS.md"), "a").unwrap();
        fs::write(dir.path().join("a/b/AGENTS.md"), "b").unwrap();
        fs::write(dir.path().join("a/other/AGENTS.md"), "other").unwrap();
        let found = nested_for(
            dir.path(),
            &dir.path().join("a/b/c/new.rs"),
            &names(&["AGENTS.md"]),
        );
        assert_eq!(
            found,
            [
                dir.path().join("a/AGENTS.md"),
                dir.path().join("a/b/AGENTS.md")
            ]
        );
    }

    #[test]
    fn a_path_that_does_not_exist_uses_its_nearest_directory() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("a")).unwrap();
        fs::write(dir.path().join("a/AGENTS.md"), "a").unwrap();
        let found = nested_for(
            dir.path(),
            &dir.path().join("a/not/yet/there.rs"),
            &names(&["AGENTS.md"]),
        );
        assert_eq!(found, [dir.path().join("a/AGENTS.md")]);
        assert!(
            nested_for(
                dir.path(),
                &dir.path().join("top.rs"),
                &names(&["AGENTS.md"])
            )
            .is_empty()
        );
    }
}
