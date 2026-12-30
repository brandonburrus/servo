//! What a command was refused, read from what it said about that.
//!
//! The kernel tells nobody that a mount refused a write. The command itself is told, and nearly
//! every program prints it with the path. A command could print the same without having tried,
//! which gets it no further than trying would: the owner is asked the same question.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, ReadBuf};

/// What programs say of a write to a place that can only be read, in small letters: the
/// system's words, and the names of Node, Rust, and Python for it.
const WRITE: [&str; 4] = ["read-only file system", "erofs", "os error 30", "errno 30"];

/// What they say of a place that is closed, which looks empty.
const READ: [&str; 4] = [
    "permission denied",
    "no such file or directory",
    "eacces",
    "enoent",
];

/// The part of one line that is read.
const LINE: usize = 4_096;

/// The lines before and after one with such words that can hold the path, as Cargo and npm
/// print it.
const AROUND: usize = 4;

/// The paths kept of one command, at most.
const MOST: usize = 256;

/// The marks that a path is put between.
const QUOTES: [(char, char); 4] = [('\'', '\''), ('"', '"'), ('`', '`'), ('‘', '’')];

/// A path that a command named beside such words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Told {
    pub(super) path: String,
    pub(super) is_write: bool,
}

#[derive(Debug, Default)]
struct Lines {
    /// The line that has not ended.
    rest: Vec<u8>,
    before: VecDeque<String>,
    /// What the last words with no path beside them were about, and the lines after them that
    /// still count.
    after: Option<(bool, usize)>,
    told: Vec<Told>,
    /// Each command of the line that runs, as its program and what that is given.
    asked: Vec<(String, Vec<String>)>,
}

/// What one command has said.
#[derive(Clone, Debug, Default)]
pub(super) struct Heard(Arc<Mutex<Lines>>);

impl Heard {
    /// Of a command that runs `line`, which says what a program was asked to write when the
    /// program does not, such as the `mkdir` of Ubuntu 26.04: `mkdir: Read-only file system`.
    pub(super) fn from_line(line: &str, home: &Path) -> Self {
        let asked = asked(line, home);
        Self(Arc::new(Mutex::new(Lines {
            asked,
            ..Lines::default()
        })))
    }

    /// `from`, with what is read of it heard.
    pub(super) fn of<R>(&self, from: R) -> Hearing<R> {
        Hearing {
            from,
            heard: self.clone(),
        }
    }

    /// The paths so far, once.
    pub(super) fn take(&self) -> Vec<Told> {
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let rest = std::mem::take(&mut lines.rest);
        lines.line(&rest);
        std::mem::take(&mut lines.told)
    }

    fn hear(&self, bytes: &[u8]) {
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut parts = bytes.split(|byte| matches!(byte, b'\n' | b'\r'));
        let last = parts.next_back().unwrap_or_default();
        for part in parts {
            lines.add(part);
            let line = std::mem::take(&mut lines.rest);
            lines.line(&line);
        }
        lines.add(last);
    }
}

impl Lines {
    fn add(&mut self, part: &[u8]) {
        let room = LINE.saturating_sub(self.rest.len());
        self.rest.extend(&part[..part.len().min(room)]);
    }

    fn line(&mut self, line: &[u8]) {
        let line = plain(&String::from_utf8_lossy(line));
        if line.trim().is_empty() {
            return;
        }
        let small = line.to_ascii_lowercase();
        let words = |words: &[&str]| words.iter().filter_map(|word| small.find(word)).min();
        let found = words(&WRITE).map(|at| (at, true));
        let found = found.or_else(|| words(&READ).map(|at| (at, false)));
        if let Some((at, is_write)) = found {
            let mut paths = named(&line);
            paths.extend(just_before(&line[..at]));
            // The name of the program itself, when there is another.
            let program = line.split(':').next().unwrap_or_default().trim();
            if paths.iter().any(|path| path != program) {
                paths.retain(|path| path != program);
            } else if is_write {
                let same = self.asked.iter().filter(|(name, _)| name == program);
                paths.extend(same.flat_map(|(_, words)| words.clone()));
            }
            self.after = None;
            if paths.is_empty() {
                // The nearest one on each side.
                let mut before = self.before.iter().rev().map(|line| named(line));
                paths = before.find(|paths| !paths.is_empty()).unwrap_or_default();
                self.after = Some((is_write, AROUND));
            }
            self.keep(paths, is_write);
        } else if let Some((is_write, left)) = self.after.take() {
            let paths = named(&line);
            self.after = (paths.is_empty() && left > 1).then(|| (is_write, left - 1));
            self.keep(paths, is_write);
        }
        self.before.push_back(line);
        if self.before.len() > AROUND {
            self.before.pop_front();
        }
    }

    fn keep(&mut self, paths: Vec<String>, is_write: bool) {
        for path in paths {
            let told = Told { path, is_write };
            if self.told.len() < MOST && !self.told.contains(&told) {
                self.told.push(told);
            }
        }
    }
}

/// `line` without what colors it.
fn plain(line: &str) -> String {
    let mut plain = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(next) = chars.next() {
        if next == '\u{1b}' {
            let _ = chars.find(char::is_ascii_alphabetic);
        } else {
            plain.push(next);
        }
    }
    plain
}

/// What in `line` is a path for sure: what is between quotes, and whole paths.
fn named(line: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for (open, close) in QUOTES {
        let mut rest = line;
        while let Some((_, after)) = rest.split_once(open)
            && let Some((path, after)) = after.split_once(close)
        {
            paths.push(path.to_owned());
            rest = after;
        }
    }
    let ends = |c: char| {
        matches!(
            c,
            '\'' | '"' | '`' | ',' | ':' | ';' | '(' | ')' | '‘' | '’'
        )
    };
    let words = line.split_whitespace().map(|word| word.trim_matches(ends));
    paths.extend(
        words
            .filter(|word| word.starts_with('/'))
            .map(str::to_owned),
    );
    // One with a space in it, where a program puts no quotes around it.
    let parts = line.split(": ").map(str::trim);
    paths.extend(
        parts
            .filter(|part| part.starts_with('/'))
            .map(str::to_owned),
    );
    paths.retain(|path| !path.is_empty() && !path.contains('\0'));
    paths
}

/// The path before the words, as in `bash: line 1: some/file: Read-only file system`, and as
/// `dash`, the `sh` of Debian, puts it: `sh: 1: cannot create some/file: Read-only file system`.
fn just_before(line: &str) -> Option<String> {
    let line = line.trim_end().strip_suffix(':')?;
    let path = line.rsplit(": ").next()?.trim();
    let path = ["cannot create ", "cannot open "]
        .iter()
        .find_map(|words| path.strip_prefix(words))
        .unwrap_or(path);
    (!path.is_empty()).then(|| path.to_owned())
}

/// The commands in `line`, each as its name and the words after it that can be a path it writes.
///
/// It is no parser of the shell. A word it gets wrong is a path that the sandbox did not refuse,
/// or one that the owner is asked about by name.
fn asked(line: &str, home: &Path) -> Vec<(String, Vec<String>)> {
    let mut commands: Vec<Vec<String>> = vec![Vec::new()];
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = line.chars();
    while let Some(next) = chars.next() {
        match (quote, next) {
            (Some(open), _) if next == open => quote = None,
            (Some('\''), _) => word.get_or_insert_default().push(next),
            (_, '\\') => word.get_or_insert_default().extend(chars.next()),
            (Some(_), _) => word.get_or_insert_default().push(next),
            (None, '\'' | '"') => {
                word.get_or_insert_default();
                quote = Some(next);
            }
            (None, _) if next.is_whitespace() || ";&|()<>".contains(next) => {
                if let (Some(word), Some(command)) = (word.take(), commands.last_mut()) {
                    command.push(word);
                }
                if next == '\n' || !next.is_whitespace() {
                    commands.push(Vec::new());
                }
            }
            (None, _) => word.get_or_insert_default().push(next),
        }
    }
    if let (Some(word), Some(command)) = (word, commands.last_mut()) {
        command.push(word);
    }
    let in_home = |word: String| {
        let below = ["~/", "$HOME/", "${HOME}/"]
            .iter()
            .find_map(|start| word.strip_prefix(start));
        match below {
            Some(below) => home.join(below).to_string_lossy().into_owned(),
            None => word,
        }
    };
    let split = commands.into_iter().filter_map(|command| {
        let mut words = command.into_iter();
        let program = words.next()?;
        let name = program.rsplit('/').next().unwrap_or_default().to_owned();
        let mut paths: Vec<String> = words
            .filter(|word| !word.starts_with('-'))
            .map(in_home)
            .collect();
        // What a link points to is not written.
        if name == "ln" && paths.len() > 1 {
            paths.drain(..paths.len() - 1);
        }
        Some((name, paths))
    });
    split.collect()
}

/// The path that a command in `cwd` meant with `told`.
pub(super) fn place(told: &Told, cwd: &Path) -> PathBuf {
    cwd.join(&told.path)
}

/// What is read from a command, and heard on the way.
pub(super) struct Hearing<R> {
    from: R,
    heard: Heard,
}

impl<R: AsyncRead + Unpin> AsyncRead for Hearing<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        into: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = into.filled().len();
        let polled = Pin::new(&mut self.from).poll_read(context, into);
        if matches!(polled, Poll::Ready(Ok(()))) {
            self.heard.hear(&into.filled()[before..]);
        }
        polled
    }
}

#[cfg(test)]
mod tests;
