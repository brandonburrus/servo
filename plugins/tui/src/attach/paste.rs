//! A paste that is nothing but paths, as a terminal makes of a file that is dropped on it.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{Attachment, AttachmentError, Warning};

use super::{LINE_MOST, Places, Reach, Read, Refused, over_the_line, read};

/// The most paths that one paste attaches.
const PATHS_MOST: usize = 10;

/// What a paste may be the paths of, in the two ways that it can be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Paths {
    /// Each line as it stands, which finds a name with a space in it that nothing escaped.
    lines: Option<Vec<PathBuf>>,
    /// The words a shell would make of it.
    words: Option<Vec<PathBuf>>,
}

impl Paths {
    /// The paths that `text` may be, or `None` when it is text whatever is on the disk. That
    /// is said without looking there.
    pub(crate) fn of(text: &str, home: Option<&Path>) -> Option<Self> {
        let text = text.trim();
        let whole = |items: &mut dyn Iterator<Item = &str>| {
            let items: Option<Vec<PathBuf>> = items.map(|item| path(item, home)).collect();
            items.filter(|items| (1..=PATHS_MOST).contains(&items.len()))
        };
        let lines = whole(&mut text.lines());
        let words = words(text);
        let words = words.and_then(|words| whole(&mut words.iter().map(String::as_str)));
        (lines.is_some() || words.is_some()).then_some(Self { lines, words })
    }

    /// Whether each of them is a file, whatever is in it. Without one that is not, all of it
    /// is text, which is so before it is known where a file may be read from.
    pub(crate) fn may_be_read(&self) -> bool {
        let readings = [&self.lines, &self.words].into_iter().flatten();
        readings
            .into_iter()
            .any(|paths| paths.iter().all(|path| path.is_file()))
    }

    /// Read them all, or none when one is not a file that can be attached.
    pub(crate) fn read(&self, places: &Places) -> Read {
        let is_a_file = |path: &PathBuf| path.is_file();
        let lines = self.lines.as_ref();
        let paths = lines.filter(|paths| paths.iter().all(is_a_file));
        let Some(paths) = paths.or(self.words.as_ref()) else {
            return Read::Nothing;
        };
        let mut files: Vec<Attachment> = Vec::with_capacity(paths.len());
        let mut total = 0;
        let mut too_large = None;
        for path in paths {
            match read(path, places, Reach::Anywhere) {
                // The rest are still looked at: a word among them makes all of it text.
                Ok(_) if too_large.is_some() => {}
                Ok(file) => {
                    // The same bytes are sent once.
                    if !files.iter().any(|known| known.bytes() == file.bytes()) {
                        total += file.bytes().len();
                    }
                    match total > LINE_MOST {
                        true => too_large = Some(over_the_line(&file)),
                        false => files.push(file),
                    }
                }
                Err(Refused::File(error @ AttachmentError::TooLarge { .. })) => {
                    let refused = Refused::File(error);
                    let said = Warning::new(refused.said(), refused.hint());
                    too_large.get_or_insert(said);
                }
                Err(_) => return Read::Nothing,
            }
        }
        match too_large {
            Some(said) => Read::Refused(said),
            None => Read::Files(files),
        }
    }
}

/// The absolute path that `item` is, with the home folder for a leading `~/` and a `file://`
/// URL of this machine decoded.
fn path(item: &str, home: Option<&Path>) -> Option<PathBuf> {
    if let Some(rest) = item.strip_prefix("~/") {
        return Some(home?.join(rest.trim_start_matches('/')));
    }
    let path = match item.strip_prefix("file://") {
        Some(rest) => {
            let (host, _) = rest.split_once('/')?;
            if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
                return None;
            }
            PathBuf::from(decoded(&rest[host.len()..])?)
        }
        None => PathBuf::from(item),
    };
    path.is_absolute().then_some(path)
}

/// `text` with each `%` and two hexadecimal digits as the byte that they stand for.
fn decoded(text: &str) -> Option<OsString> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'%' => {
                let mut digit = || char::from(rest.next()?).to_digit(16);
                let (high, low) = (digit()?, digit()?);
                u8::try_from(high * 16 + low).ok().filter(|it| *it != 0)?
            }
            byte => byte,
        });
    }
    Some(OsString::from_vec(bytes))
}

/// The words a POSIX shell splits `text` into, with nothing expanded. `None` when a quote is
/// never closed.
fn words(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut rest = text.chars().peekable();
    while let Some(ch) = rest.next() {
        match ch {
            ' ' | '\t' | '\n' => words.extend(word.take()),
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match rest.next()? {
                        '\'' => break,
                        ch => word.push(ch),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match rest.next()? {
                        '"' => break,
                        // Only what means something inside the quotes is escaped there.
                        '\\' => match rest.next()? {
                            '\n' => {}
                            ch @ ('$' | '`' | '"' | '\\') => word.push(ch),
                            ch => word.extend(['\\', ch]),
                        },
                        ch => word.push(ch),
                    }
                }
            }
            '\\' => match rest.next() {
                // The line goes on.
                Some('\n') => {}
                escaped => word.get_or_insert_default().push(escaped.unwrap_or('\\')),
            },
            ch => word.get_or_insert_default().push(ch),
        }
    }
    words.extend(word);
    Some(words)
}

#[cfg(test)]
mod tests;
