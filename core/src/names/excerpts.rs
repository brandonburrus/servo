//! Lines of files that a person selected and sends with a message.
//!
//! The surface sends what the person saw, so nothing is read here for the model. The file
//! is opened only to say if it has other lines there by now.
//!
//! A person can send a text from outside the workspace too, such as one that they dropped on
//! a window. It has an absolute path, and the file itself is never opened here.

use std::path::{Component, Path, PathBuf};

use servo_agent_plugin_sdk::{Error, Excerpt, Result, excerpt_block};

use super::files::{self, FILE_LIMIT, Refused};
use super::{Folder, MESSAGE_LIMIT};

/// The most that one message carries.
const MOST: usize = 20;
/// The most of a file that is read to find the lines in it, in bytes. In a larger one they
/// count as changed, which costs the model a look at the file.
const COMPARED: u64 = 16 * 1024 * 1024;

/// Refuse `excerpts` unless a message may carry each of them. This waits for the disk.
pub(super) fn check(excerpts: &[Excerpt], folder: &Folder) -> Result<()> {
    if excerpts.len() > MOST {
        return Err(Error::Invalid(format!(
            "a message carries lines of at most {MOST} places in files"
        )));
    }
    let (root, protected) = folder.resolved();
    let mut total = 0;
    for excerpt in excerpts {
        let refused = |why: &str| {
            Err(Error::Invalid(format!(
                "the lines of {:?} cannot be sent: {why}",
                excerpt.path
            )))
        };
        if excerpt.first == 0 || excerpt.last < excerpt.first {
            return refused("the first line is 1, and the last is not before the first");
        }
        // A formatted file can show one line as several.
        if !excerpt.part && excerpt.text.lines().count() as u64 > excerpt.last - excerpt.first + 1 {
            return refused("there are more of them than their numbers say");
        }
        total += excerpt.text.len();
        if excerpt.text.len() as u64 > FILE_LIMIT || total > MESSAGE_LIMIT {
            return refused("they are over 256 KiB, or all the lines of the message over 1 MiB");
        }
        let place = root.as_deref().ok_or(Refused::Missing);
        let place = place.and_then(|root| place_of(root, &excerpt.path, &protected));
        if let Err(why) = place {
            return refused(&why.said());
        }
    }
    Ok(())
}

/// The blocks that carry `excerpts`, which [`check`] let through when the message came.
pub(super) fn blocks(excerpts: &[Excerpt], root: Option<&Path>, protected: &[PathBuf]) -> String {
    let mut out = String::new();
    for excerpt in excerpts {
        // The folder can have changed while the message waited, and then the words are still
        // the person's to send, under the path they were sent with.
        let place = root.map(|root| place_of(root, &excerpt.path, protected));
        let mut named = excerpt.clone();
        if let Some(Ok(label)) = place {
            named.path = label;
        }
        let is_elsewhere = Path::new(&named.path).is_absolute();
        let there = excerpt.old
            || is_elsewhere
            || root.is_some_and(|root| still_has(root, excerpt, protected));
        out.push_str(&excerpt_block(&named, !there));
    }
    out
}

/// How the transcript names `path` under `root`, if it may be read. The file can be gone:
/// then the folder that is left of its path is what is checked.
fn place_of(root: &Path, path: &str, protected: &[PathBuf]) -> Result<String, Refused> {
    let asked = Path::new(path);
    if path.is_empty() || asked.components().any(|part| part == Component::ParentDir) {
        return Err(Refused::Outside);
    }
    let whole = root.join(asked);
    let mut left = whole.as_path();
    let mut gone = Vec::new();
    let canonical = loop {
        if let Ok(canonical) = left.canonicalize() {
            break canonical;
        }
        // A link that leads nowhere can lead somewhere later.
        if left.is_symlink() {
            return Err(Refused::Outside);
        }
        let (Some(name), Some(above)) = (left.file_name(), left.parent()) else {
            return Err(Refused::Outside);
        };
        gone.push(name);
        left = above;
    };
    let canonical = gone
        .iter()
        .rev()
        .fold(canonical, |path, name| path.join(name));
    if canonical == root {
        return Err(Refused::Directory);
    }
    // Only the whole path of a file is one outside of the workspace, and never a link.
    if asked == canonical && !canonical.starts_with(root) {
        return files::allowed(Path::new(""), &canonical, protected);
    }
    files::allowed(root, &canonical, protected)
}

/// Whether the file has the lines of `excerpt` where the person saw them.
fn still_has(root: &Path, excerpt: &Excerpt, protected: &[PathBuf]) -> bool {
    let Ok((_, _, body)) = files::open_within(root, &excerpt.path, protected, COMPARED) else {
        return false;
    };
    let whole = |number: u64| usize::try_from(number).unwrap_or(usize::MAX);
    let count = whole(excerpt.last - excerpt.first + 1);
    let now: Vec<&str> = body
        .lines()
        .skip(whole(excerpt.first - 1))
        .take(count)
        .collect();
    if excerpt.part {
        return now.len() == count && has_part(&now.join("\n"), &excerpt.text);
    }
    let mut seen: Vec<&str> = excerpt.text.lines().collect();
    // The last of them can be empty, which a text does not tell from its end.
    if seen.len() < count {
        seen.push("");
    }
    now.len() == count && now == seen
}

/// Whether `lines` still say `part`: as it is, or else with its words in the same order, since
/// a person who reads a formatted file doesn't see its marks and addresses.
fn has_part(lines: &str, part: &str) -> bool {
    if lines.contains(part) {
        return true;
    }
    let mut left = words(lines);
    // The first and the last can be cut.
    words(part).all(|word| left.any(|it| it.contains(word)))
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
}

#[cfg(test)]
mod tests;
