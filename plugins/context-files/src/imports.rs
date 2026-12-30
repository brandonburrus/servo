//! The files that a context file names with `@path`, which are shown after it.
//!
//! A context file loads without trust in the project, so an import must not reach what a
//! stranger's repository could not say itself: nothing outside the workspace, nothing that git
//! ignores or keeps for itself, and nothing that the owner closed to the model. The contract is
//! "Imports in a context file" in `spec/tech/other-harnesses.md`.

use std::fs;
use std::io::Write;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use pulldown_cmark::{Event, Parser, Tag};
use servo_agent_sdk::ClosedFiles;

use crate::files::{Limits, Seen, Shown};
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

/// Why an import is not shown, in the words that follow the name of the file.
type Reason = &'static str;

const OUTSIDE: Reason = "which is outside this project and was not read";
const MISSING: Reason = "which does not exist";
const NOT_TEXT: Reason = "which is not text and was not read";
const OF_GIT: Reason = "which belongs to git and was not read";
const IGNORED: Reason = "which git ignores and was not read";
const UNCHECKED: Reason = "which git could not check and was not read";
const HIDDEN: Reason = "which is hidden and was not read";
const CLOSED: Reason = "which the user closed to you and was not read";
const DEEP: Reason = "which is too many files deep, read it with cat";
const OVER: Reason = "which is over the limit for imports, read it with cat";

/// An import that names a file of the project.
struct Target {
    /// Below the root, without `.` and `..`.
    path: PathBuf,
    /// With its links followed.
    real: PathBuf,
}

/// Follows the imports of context files in one workspace.
pub(crate) struct Importer<'a> {
    root: &'a Path,
    /// With its links followed.
    real_root: PathBuf,
    home: Option<&'a Path>,
    closed: Option<&'a ClosedFiles>,
    limits: Limits,
    in_git: bool,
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
        let real_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let in_git = real_root.ancestors().any(|it| it.join(".git").exists());
        Self {
            root,
            real_root,
            home,
            closed,
            limits,
            in_git,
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
        let folder = file.path.parent().unwrap_or(self.root).to_path_buf();
        let names = named(&file.excerpt.text);
        let importing = file.label.clone();
        let at = shown.len();
        shown.push(file);

        let mut found: Vec<(String, Result<Target, Reason>)> = names
            .into_iter()
            .filter_map(|name| {
                let target = self.locate(&folder, &name)?;
                Some((name, target))
            })
            .filter(|(_, target)| !target.as_ref().is_ok_and(|it| seen.has(&it.real)))
            .collect();
        self.check_with_git(&mut found);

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
        let excerpt = crate::files::excerpt(&target.real, self.limits).ok_or(NOT_TEXT)?;
        if excerpt.text.len() > left.bytes {
            return Err(OVER);
        }
        let Some(excerpt) = seen.add(target.real, excerpt) else {
            return Ok(None);
        };
        left.bytes -= excerpt.text.len();
        Ok(Some(Shown::new(self.root, target.path, excerpt)))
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
            let path = crate::files::overriding(self.root, &path).unwrap_or(path);
            let real = fs::canonicalize(&path).ok()?;
            Some((path, real))
        });
        let Some((path, real)) = there else {
            return looks_like_a_path(trimmed).then_some(Err(MISSING));
        };
        if real.is_dir() {
            return None;
        }
        Some(self.check(path, real))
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
        path.starts_with(self.root) || path.starts_with(&self.real_root)
    }

    fn check(&self, path: PathBuf, real: PathBuf) -> Result<Target, Reason> {
        let Ok(below) = real.strip_prefix(&self.real_root) else {
            return Err(OUTSIDE);
        };
        let named = path
            .strip_prefix(self.root)
            .or_else(|_| path.strip_prefix(&self.real_root))
            .unwrap_or(&path);
        let parts = || below.components().chain(named.components());
        let is_hidden = |part: Component<'_>| part.as_os_str().as_encoded_bytes()[0] == b'.';
        if parts().any(|part| part.as_os_str().eq_ignore_ascii_case(".git"))
            || self.is_in_git_dir(&real)
        {
            return Err(OF_GIT);
        }
        if !self.in_git && parts().any(is_hidden) {
            return Err(HIDDEN);
        }
        if self.closed.is_some_and(|closed| closed.has(&real)) {
            return Err(CLOSED);
        }
        if !real.is_file() {
            return Err(NOT_TEXT);
        }
        Ok(Target { path, real })
    }

    /// Whether `real` is in a git directory by any name, such as that of a bare repository.
    fn is_in_git_dir(&self, real: &Path) -> bool {
        real.ancestors()
            .skip(1)
            .take_while(|folder| folder.starts_with(&self.real_root))
            .any(|folder| folder.join("HEAD").is_file() && folder.join("objects").is_dir())
    }

    /// Refuse those of `found` that git ignores, by the name they have or by where it leads.
    fn check_with_git(&self, found: &mut [(String, Result<Target, Reason>)]) {
        if !self.in_git || found.iter().all(|(_, target)| target.is_err()) {
            return;
        }
        let places = |target: &Target| {
            // Git looks at nothing behind a link, so the folder has its links followed.
            let folder = target
                .path
                .parent()
                .and_then(|it| fs::canonicalize(it).ok());
            let link = folder.zip(target.path.file_name());
            let link = link.map(|(folder, name)| folder.join(name));
            let mut places = vec![target.real.clone()];
            places.extend(link.filter(|link| *link != target.real));
            places
        };
        let all: Vec<PathBuf> = found
            .iter()
            .filter_map(|(_, target)| target.as_ref().ok())
            .flat_map(places)
            .collect();
        let at_once = ignored(&self.real_root, &all);
        for (_, target) in found {
            let Ok(file) = &target else {
                continue;
            };
            let mine = places(file);
            // One path that git refuses to look at, as in a submodule, fails them all.
            let ignored = match &at_once {
                Some(ignored) => Some(ignored.clone()),
                None => ignored(&self.real_root, &mine),
            };
            match ignored {
                Some(ignored) if mine.iter().any(|path| ignored.contains(path)) => {
                    *target = Err(IGNORED);
                }
                Some(_) => {}
                None => *target = Err(UNCHECKED),
            }
        }
    }
}

/// Which of `paths` git ignores in the repository around `root`. `None` when it cannot say.
fn ignored(root: &Path, paths: &[PathBuf]) -> Option<Vec<PathBuf>> {
    use std::os::unix::ffi::OsStrExt;

    let mut git = Command::new("git")
        // No program that the repository's config names.
        .args(["-c", "core.fsmonitor=false", "check-ignore", "-z", "--stdin"])
        .current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut given = Vec::new();
    for path in paths {
        given.extend_from_slice(path.as_os_str().as_bytes());
        given.push(0);
    }
    let mut stdin = git.stdin.take()?;
    // On a thread, because git answers while it reads and either pipe can be full.
    let (written, output) = std::thread::scope(|scope| {
        let writing = scope.spawn(move || stdin.write_all(&given));
        let output = git.wait_with_output();
        (writing.join(), output)
    });
    let output = output.ok()?;
    if !matches!(written, Ok(Ok(()))) || !matches!(output.status.code(), Some(0 | 1)) {
        return None;
    }
    let names = output.stdout.split(|byte| *byte == 0);
    let names = names.filter(|name| !name.is_empty());
    let paths = names.map(|name| PathBuf::from(std::ffi::OsStr::from_bytes(name)));
    Some(paths.collect())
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
