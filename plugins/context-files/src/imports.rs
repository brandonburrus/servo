//! The files that a context file names with `@path`, which are shown after it.
//!
//! What may be read is in `gate.rs`. The contract is
//! "Imports in a context file" in `spec/tech/other-harnesses.md`.

use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use pulldown_cmark::{Event, Parser, Tag};
use servo_agent_plugin_sdk::ClosedFiles;

use crate::files::{Limits, Seen, Shown};
use crate::gate::{Gate, NOT_TEXT, OUTSIDE, Reason, Target};
use crate::prompt::shorten;

/// The files whose imports are followed, and with them the files that those import.
const IMPORTING: [&str; 4] = [
    "CLAUDE.md",
    "CLAUDE.local.md",
    "AGENTS.md",
    "AGENTS.override.md",
];
/// How many files deep an import can be.
const DEPTH: usize = 4;
/// What all imports of one file may add up to, in limits of one file.
const BUDGET_FILES: usize = 4;
/// How many of the names in one file are looked up.
const MOST_NAMES: usize = 100;

/// Whether the imports of the context file at `path` are followed.
pub(crate) fn follows(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| IMPORTING.iter().any(|importing| name == *importing))
}

/// The paths that `text` names with an `@`, as they are written, each once.
///
/// An `@` in code or inside a word is text. A backslash keeps the space after it in the path.
pub(crate) fn named(text: &str) -> Vec<String> {
    if !text.contains('@') {
        return Vec::new();
    }
    let code: Vec<Range<usize>> = Parser::new(text)
        .into_offset_iter()
        .filter(|(event, _)| matches!(event, Event::Code(_) | Event::Start(Tag::CodeBlock(_))))
        .map(|(_, range)| range)
        .collect();
    let mut found: Vec<String> = Vec::new();
    for (at, _) in text.match_indices('@') {
        let before = text[..at].chars().next_back();
        let starts_word = before.is_none_or(|it| it.is_whitespace() || it == '(');
        if !starts_word || code.iter().any(|range| range.contains(&at)) {
            continue;
        }
        let mut path = String::new();
        let mut rest = text[at + 1..].chars().peekable();
        while let Some(next) = rest.next() {
            if next == '\\' && rest.peek() == Some(&' ') {
                path.extend(rest.next());
            } else if next.is_whitespace() || next.is_control() {
                break;
            } else {
                path.push(next);
            }
        }
        if !path.is_empty() && !found.contains(&path) {
            found.push(path);
        }
    }
    found
}

const MISSING: Reason = "which does not exist";
const DEEP: Reason = "which is too many files deep, read it with cat";
const OVER: Reason = "which is over the limit for imports, read it with cat";

/// Follows the imports of context files in one workspace.
pub(crate) struct Importer<'a> {
    pub(crate) gate: Gate<'a>,
    home: Option<&'a Path>,
    limits: Limits,
}

/// How much the imports of one file may still add.
struct Left {
    bytes: usize,
}

impl<'a> Importer<'a> {
    pub(crate) fn new(
        root: &'a Path,
        home: Option<&'a Path>,
        closed: Option<&'a ClosedFiles>,
        limits: Limits,
    ) -> Self {
        Self {
            gate: Gate::new(root, closed),
            home,
            limits,
        }
    }

    /// `file` and after it what it imports, without what `seen` has.
    pub(crate) fn with_imports(&self, file: Shown, seen: &mut Seen) -> Vec<Shown> {
        let mut shown = Vec::new();
        let mut left = Left {
            bytes: self.limits.bytes.saturating_mul(BUDGET_FILES),
        };
        if follows(&file.path) {
            self.follow(file, 0, seen, &mut left, &mut shown);
        } else {
            shown.push(file);
        }
        shown
    }

    fn follow(
        &self,
        file: Shown,
        depth: usize,
        seen: &mut Seen,
        left: &mut Left,
        shown: &mut Vec<Shown>,
    ) {
        let folder = file.path.parent().unwrap_or(self.gate.root).to_path_buf();
        let names = named(&file.excerpt.text);
        let importing = file.label.clone();
        let at = shown.len();
        shown.push(file);

        // Each name is looked up and asked about, and no limit shows as many files as this.
        let (names, over) = names.split_at(names.len().min(MOST_NAMES));
        let mut found: Vec<(String, Result<Target, Reason>)> = names
            .iter()
            .filter_map(|name| {
                let target = self.locate(&folder, name)?;
                Some((name.clone(), target))
            })
            .filter(|(_, target)| !target.as_ref().is_ok_and(|it| seen.has(&it.real)))
            .collect();
        self.gate.check_with_git(&mut found);

        let mut notes = Vec::new();
        for (name, target) in found {
            let taken = target.and_then(|target| self.take(target, depth, seen, left));
            match taken {
                Ok(Some(file)) => self.follow(file, depth + 1, seen, left, shown),
                Ok(None) => {}
                Err(reason) => {
                    let name = shorten(&name);
                    notes.push(format!("[{importing} names @{name}, {reason}]"));
                }
            }
        }
        let over = over.iter().filter(|name| looks_like_a_path(name));
        notes.extend(over.map(|name| format!("[{importing} names @{}, {OVER}]", shorten(name))));
        shown[at].notes = notes;
    }

    /// The file at `target` for the model, or `None` when it has nothing new to say.
    fn take(
        &self,
        target: Target,
        depth: usize,
        seen: &mut Seen,
        left: &mut Left,
    ) -> Result<Option<Shown>, Reason> {
        if seen.has(&target.real) {
            return Ok(None);
        }
        if depth == DEPTH {
            return Err(DEEP);
        }
        let excerpt = self
            .gate
            .open(&target)
            .and_then(|file| crate::files::excerpt(file, self.limits))
            .ok_or(NOT_TEXT)?;
        if excerpt.text.len() > left.bytes {
            return Err(OVER);
        }
        let Some(excerpt) = seen.add(target.real, excerpt) else {
            return Ok(None);
        };
        left.bytes -= excerpt.text.len();
        Ok(Some(Shown::new(self.gate.root, target.path, excerpt)))
    }

    /// The file that `name` in a file of `folder` leads to, or why it is not read. `None` when
    /// the word is no path, such as the name of a person or a package.
    fn locate(&self, folder: &Path, name: &str) -> Option<Result<Target, Reason>> {
        let trimmed = name.trim_end_matches(|c: char| ".,;:!?)]}\"'*_".contains(c));
        let sections = [name, trimmed].map(|name| name.split('#').next().unwrap_or(name));
        let mut spellings = vec![name, trimmed];
        spellings.extend(sections);
        spellings.retain(|name| !name.is_empty());
        let mut paths = spellings
            .iter()
            .filter_map(|name| Some(normal(&folder.join(self.expand(name)?))));
        let first = paths.next()?;
        if !self.is_inside(&first) {
            return looks_like_a_path(trimmed).then_some(Err(OUTSIDE));
        }
        let there = std::iter::once(first).chain(paths);
        let there = there.filter(|path| self.is_inside(path)).find_map(|path| {
            let path = crate::files::overriding(self.gate.root, &path).unwrap_or(path);
            let real = fs::canonicalize(&path).ok()?;
            Some((path, real))
        });
        let Some((path, real)) = there else {
            return looks_like_a_path(trimmed).then_some(Err(MISSING));
        };
        if real.is_dir() {
            return None;
        }
        Some(self.gate.import(path, real))
    }

    /// The absolute path that `name` stands for, or `name` when it is relative. `None` for the
    /// home of somebody else.
    fn expand(&self, name: &str) -> Option<PathBuf> {
        if let Some(below) = name.strip_prefix("~/") {
            // Without a home it still leads out of the project.
            let home = self.home.unwrap_or(Path::new("/"));
            return Some(home.join(below));
        }
        (!name.starts_with('~')).then(|| PathBuf::from(name))
    }

    fn is_inside(&self, path: &Path) -> bool {
        path.starts_with(self.gate.root) || path.starts_with(&self.gate.real_root)
    }
}

/// Whether a word that leads to no file was meant as one, so that saying so helps.
fn looks_like_a_path(name: &str) -> bool {
    let path = name.split('#').next().unwrap_or(name);
    if ["./", "../", "~/", "/"]
        .iter()
        .any(|start| path.starts_with(start))
    {
        return true;
    }
    let is_text = ["md", "mdx", "markdown", "txt"];
    let ending = Path::new(path).extension().and_then(|it| it.to_str());
    ending.is_some_and(|ending| is_text.iter().any(|text| ending.eq_ignore_ascii_case(text)))
}

/// `path` without `.` and `..`, by its spelling.
fn normal(path: &Path) -> PathBuf {
    crate::paths::normalize(path)
}

#[cfg(test)]
mod tests;
