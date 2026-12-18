//! Reading context files: capped, deduplicated, and found without walking the
//! whole tree.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

/// 1500 tokens at the spec's `bytes / 4` estimate, so one file cannot crowd the
/// system prompt out of the context window.
pub(crate) const MAX_FILE_BYTES: usize = 6000;

/// Directory entries the startup scan reads before it gives up. A bound rather than
/// a depth limit: a shallow monorepo and a deep one both stay cheap. Past it the
/// answer is "no nested files", which only costs the one-line hint in the prompt.
const SCAN_LIMIT: usize = 20_000;

const SKIPPED_DIRS: [&str; 2] = ["target", "node_modules"];

/// Up to [`MAX_FILE_BYTES`] of a text, and how long the whole of it is.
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

/// Cap a text already in memory, cutting on a character boundary.
pub(crate) fn cap(text: &str) -> Excerpt {
    let mut end = text.len().min(MAX_FILE_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Excerpt {
        text: text[..end].to_owned(),
        total: text.len() as u64,
    }
}

/// The start of a file, or `None` when it is missing, not a file, or not text.
///
/// Only the capped prefix is read, so a multi-gigabyte `AGENTS.md` costs what a
/// small one does.
pub(crate) fn excerpt(path: &Path) -> Option<Excerpt> {
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let total = meta.len();
    // Four spare bytes so a character straddling the cap decodes whole or is cut.
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 4)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.contains(&0) {
        return None;
    }
    if total <= MAX_FILE_BYTES as u64 {
        let text = String::from_utf8(bytes).ok()?;
        return Some(Excerpt { text, total });
    }
    bytes.truncate(MAX_FILE_BYTES);
    let valid = match std::str::from_utf8(&bytes) {
        Ok(_) => bytes.len(),
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        Err(_) => return None,
    };
    bytes.truncate(valid);
    Some(Excerpt {
        text: String::from_utf8(bytes).ok()?,
        total,
    })
}

/// The root files that exist, in list order, as `(label, excerpt)`.
///
/// A file reached twice is shown once: a `CLAUDE.md` that is a symlink to
/// `AGENTS.md` is one file, and two different files with the same text are one
/// instruction, not two.
pub(crate) fn root_files(root: &Path, names: &[String]) -> Vec<(String, Excerpt)> {
    let mut paths = HashSet::new();
    let mut texts = HashSet::new();
    let mut found = Vec::new();
    for name in names {
        let path = root.join(name);
        let Ok(canonical) = fs::canonicalize(&path) else {
            continue;
        };
        if !paths.insert(canonical) {
            continue;
        }
        let Some(excerpt) = excerpt(&path) else {
            continue;
        };
        if excerpt.text.trim().is_empty() || !texts.insert(excerpt.text.clone()) {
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
        let excerpt = excerpt(&dir.path().join("AGENTS.md")).unwrap();
        assert_eq!(excerpt.total, 9);
        assert_eq!(excerpt.render("AGENTS.md"), "be brief");
    }

    #[test]
    fn a_long_file_is_cut_with_a_footer_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), "x".repeat(7000)).unwrap();
        let excerpt = excerpt(&dir.path().join("AGENTS.md")).unwrap();
        assert_eq!(excerpt.text.len(), MAX_FILE_BYTES);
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
        let excerpt = excerpt(&dir.path().join("AGENTS.md")).unwrap();
        assert!(excerpt.text.len() <= MAX_FILE_BYTES);
        assert!(excerpt.text.ends_with('é'));
        let capped = cap(&text);
        assert_eq!(capped, excerpt);
    }

    #[test]
    fn binary_and_missing_files_are_not_context() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), [0xff, 0xfe, 0x00, 0x01]).unwrap();
        assert_eq!(excerpt(&dir.path().join("AGENTS.md")), None);
        assert_eq!(excerpt(&dir.path().join("CLAUDE.md")), None);
        assert_eq!(excerpt(dir.path()), None, "a directory is not a file");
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
        );
        let labels: Vec<&str> = found.iter().map(|(label, _)| label.as_str()).collect();
        assert_eq!(labels, ["AGENTS.md", "CONTEXT.md"]);
    }

    #[test]
    fn an_empty_file_contributes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), "  \n").unwrap();
        assert!(root_files(dir.path(), &names(&["AGENTS.md"])).is_empty());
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
