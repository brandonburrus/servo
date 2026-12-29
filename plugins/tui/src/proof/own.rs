//! The words that the person added, one on each line of a file in Servo's home, and the
//! names of what is in the project.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// How many files and folders are looked at for their names, and how deep.
const MOST: usize = 5000;
const DEEP: usize = 4;

pub(super) fn read(path: Option<&Path>) -> HashSet<String> {
    let text = path.and_then(|path| fs::read_to_string(path).ok());
    let text = text.unwrap_or_default();
    text.lines()
        .map(|word| word.trim().to_lowercase())
        .collect()
}

/// Add `word` at the end, so that what another session adds meanwhile stays.
pub(super) fn keep(path: Option<&Path>, word: &str) -> io::Result<()> {
    let Some(path) = path else {
        return Ok(());
    };
    if let Some(home) = path.parent() {
        fs::create_dir_all(home)?;
    }
    // The person may have written the file, with no line end after the last word.
    let open = fs::read(path).is_ok_and(|text| text.last().is_some_and(|last| *last != b'\n'));
    let line = format!("{}{word}\n", if open { "\n" } else { "" });
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(line.as_bytes())
}

/// Put the words in the names under `folder` into `words`, those nearest to it first.
pub(super) fn names(folder: &Path, words: &mut HashSet<String>) {
    let mut folders = std::collections::VecDeque::from([(folder.to_owned(), 0)]);
    let mut seen = 0;
    let own = folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    split(&own.unwrap_or_default(), words);
    while let Some((folder, depth)) = folders.pop_front() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            seen += 1;
            if seen > MOST {
                return;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            split(&name, words);
            let built = name.starts_with('.') || matches!(&*name, "target" | "node_modules");
            // The kind of the entry itself, so no link is followed.
            if depth < DEEP && !built && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push_back((entry.path(), depth + 1));
            }
        }
    }
}

fn split(name: &str, words: &mut HashSet<String>) {
    let parts = name.split(|ch: char| !ch.is_alphabetic());
    words.extend(parts.filter(|it| it.len() > 2).map(str::to_lowercase));
}
