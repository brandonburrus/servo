//! Looking for files on the disk, as far as one line may.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::NAMES_IGNORE_CASE;

/// How many files are looked at for one line. A test has to make that many.
pub(super) const MOST: usize = if cfg!(test) { 500 } else { 10_000 };

/// What is on the disk when a line runs. Counts down what is left to look at.
pub(super) struct Disk {
    left: Cell<usize>,
    /// Folders the line makes itself.
    made: Vec<PathBuf>,
}

/// What looking for something came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Found {
    Yes,
    No,
    /// There is more than was looked at.
    Unsure,
}

/// What a pattern matches.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Matches {
    pub(super) found: Vec<PathBuf>,
    /// Folders it goes through that hold more than may be looked at.
    pub(super) unread: Vec<PathBuf>,
}

impl Disk {
    pub(super) fn new() -> Self {
        Self {
            left: Cell::new(MOST),
            made: Vec::new(),
        }
    }

    /// Note a folder that will be there by the time it matters.
    pub(super) fn will_have(&mut self, folder: PathBuf) {
        self.made.push(folder);
    }

    pub(super) fn is_folder(&self, path: &Path) -> bool {
        path.is_dir() || self.made.iter().any(|folder| folder == path)
    }

    /// The entries of a folder, while there is room to look at more. `None` when
    /// there is not.
    fn entries(&self, folder: &Path) -> Option<Vec<std::fs::DirEntry>> {
        let Ok(read) = std::fs::read_dir(folder) else {
            return Some(Vec::new());
        };
        let mut entries = Vec::new();
        for entry in read.flatten() {
            self.left.set(self.left.get().checked_sub(1)?);
            entries.push(entry);
        }
        Some(entries)
    }

    /// Whether `root` or anything under it is one that `wanted` names. Links are
    /// not followed, since what is done to a folder stops at them.
    pub(super) fn holds(&self, root: &Path, wanted: &dyn Fn(&Path) -> bool) -> Found {
        if std::fs::symlink_metadata(root).is_err() {
            return Found::No;
        }
        let mut waiting = vec![root.to_path_buf()];
        while let Some(path) = waiting.pop() {
            if wanted(&path) {
                return Found::Yes;
            }
            if std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir()) {
                let Some(entries) = self.entries(&path) else {
                    return Found::Unsure;
                };
                waiting.extend(entries.iter().map(std::fs::DirEntry::path));
            }
        }
        Found::No
    }

    /// The names in a folder. `None` when there are more than may be looked at.
    pub(super) fn names(&self, folder: &Path) -> Option<Vec<String>> {
        let entries = self.entries(folder)?;
        let names = entries.iter().map(std::fs::DirEntry::file_name);
        Some(names.filter_map(|name| name.into_string().ok()).collect())
    }

    /// The paths a pattern matches from `place`, or the pattern itself, as bash
    /// leaves it when it matches none.
    ///
    /// It matches a little more than bash does: names that start with a dot, and
    /// any depth for `**`.
    pub(super) fn matches(&self, pattern: &str, place: &Path) -> Matches {
        let mut unread = Vec::new();
        let mut found = vec![if pattern.starts_with('/') {
            PathBuf::from("/")
        } else {
            place.to_path_buf()
        }];
        for part in pattern.split('/').filter(|part| !part.is_empty()) {
            let Some(shape) = Shape::of(part) else {
                let name = unescaped(part);
                for path in &mut found {
                    path.push(&name);
                }
                continue;
            };
            let deep = part == "**";
            let mut next = Vec::new();
            while let Some(path) = found.pop() {
                let Some(entries) = self.entries(&path) else {
                    unread.push(path.clone());
                    if deep {
                        next.push(path);
                    }
                    continue;
                };
                for entry in entries {
                    let name = entry.file_name();
                    if !shape.matches(&name.to_string_lossy()) {
                        continue;
                    }
                    if deep && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                        found.push(entry.path());
                    }
                    next.push(entry.path());
                }
                if deep {
                    next.push(path);
                }
            }
            found = next;
        }
        found.retain(|path| path.symlink_metadata().is_ok());
        if found.is_empty() && unread.is_empty() {
            found.push(place.join(unescaped(pattern)));
        }
        Matches { found, unread }
    }
}

/// One part of a pattern.
enum Piece {
    /// Any run of characters.
    Any,
    One,
    Character(char),
    /// One of these ranges, or none of them.
    Set(Vec<(char, char)>, bool),
}

/// What one name of a path is matched against.
struct Shape(Vec<Piece>);

impl Shape {
    /// `None` when the part has no wildcard.
    fn of(part: &str) -> Option<Self> {
        let characters: Vec<char> = part.chars().collect();
        let mut pieces = Vec::new();
        let mut wild = false;
        let mut at = 0;
        while let Some(&character) = characters.get(at) {
            at += 1;
            pieces.push(match character {
                '*' => {
                    wild = true;
                    Piece::Any
                }
                '?' => {
                    wild = true;
                    Piece::One
                }
                '\\' => {
                    at += 1;
                    Piece::Character(*characters.get(at - 1)?)
                }
                '[' => match set(&characters[at..]) {
                    Some((piece, taken)) => {
                        wild = true;
                        at += taken;
                        piece
                    }
                    None => Piece::Character('['),
                },
                other => Piece::Character(other),
            });
        }
        wild.then_some(Self(pieces))
    }

    fn matches(&self, name: &str) -> bool {
        let name: Vec<char> = name.chars().collect();
        // Where to go back to when a character does not match: just past the last
        // `*`, with one more character taken by it each time.
        let mut retry: Option<(usize, usize)> = None;
        let (mut piece, mut at) = (0, 0);
        while at < name.len() {
            match self.0.get(piece) {
                Some(Piece::Any) => {
                    piece += 1;
                    retry = Some((piece, at));
                }
                Some(one) if one.is(name[at]) => {
                    piece += 1;
                    at += 1;
                }
                _ => {
                    let Some((after, taken)) = retry else {
                        return false;
                    };
                    retry = Some((after, taken + 1));
                    piece = after;
                    at = taken + 1;
                }
            }
        }
        self.0[piece..]
            .iter()
            .all(|piece| matches!(piece, Piece::Any))
    }
}

impl Piece {
    fn is(&self, character: char) -> bool {
        match self {
            Self::Any | Self::One => true,
            Self::Character(own) => {
                *own == character || NAMES_IGNORE_CASE && own.eq_ignore_ascii_case(&character)
            }
            Self::Set(ranges, without) => {
                let inside = |character: char| {
                    ranges
                        .iter()
                        .any(|(first, last)| (*first..=*last).contains(&character))
                };
                inside(character) != *without
            }
        }
    }
}

/// Read a set after its `[`, and say how much of the pattern it takes. `None` when
/// it does not end, which makes the bracket a character.
fn set(rest: &[char]) -> Option<(Piece, usize)> {
    let without = matches!(rest.first(), Some('!' | '^'));
    let mut at = usize::from(without);
    let mut ranges = Vec::new();
    let mut first = true;
    loop {
        let mut character = *rest.get(at)?;
        at += 1;
        match character {
            ']' if !first => return Some((Piece::Set(ranges, without), at)),
            // A class such as `[:digit:]` is taken for any character.
            '[' if rest.get(at) == Some(&':') => {
                let end = rest[at..].windows(2).position(|pair| pair == [':', ']'])?;
                at += end + 2;
                let close = rest[at..].iter().position(|character| *character == ']')?;
                return Some((Piece::One, at + close + 1));
            }
            '\\' => {
                character = *rest.get(at)?;
                at += 1;
            }
            _ => {}
        }
        first = false;
        if rest.get(at) == Some(&'-') && rest.get(at + 1).is_some_and(|last| *last != ']') {
            ranges.push((character, rest[at + 1]));
            at += 2;
        } else {
            ranges.push((character, character));
        }
    }
}

/// A pattern's text with nothing in it special.
fn unescaped(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut characters = pattern.chars();
    while let Some(character) = characters.next() {
        out.push(if character == '\\' {
            characters.next().unwrap_or('\\')
        } else {
            character
        });
    }
    out
}

#[cfg(test)]
mod tests;
