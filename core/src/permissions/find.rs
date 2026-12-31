//! Reading the expression of `find`, whose words are tests and actions and not
//! options.

use super::line::{Text, Word};

/// Tests that take the next word, whatever it looks like.
const VALUED: [&str; 50] = [
    "-Bmin",
    "-Bnewer",
    "-Btime",
    "-D",
    "-amin",
    "-anewer",
    "-atime",
    "-cmin",
    "-cnewer",
    "-context",
    "-ctime",
    "-f",
    "-flags",
    "-fstype",
    "-gid",
    "-group",
    "-ilname",
    "-iname",
    "-inum",
    "-ipath",
    "-iregex",
    "-iwholename",
    "-links",
    "-lname",
    "-maxdepth",
    "-mindepth",
    "-mmin",
    "-mtime",
    "-name",
    "-newer",
    "-path",
    "-perm",
    "-printf",
    "-regex",
    "-regextype",
    "-samefile",
    "-size",
    "-type",
    "-uid",
    "-used",
    "-user",
    "-wholename",
    "-xattrname",
    "-xtype",
    // These write to the file they name, or read more paths from it.
    "-files0-from",
    "-fls",
    "-fprint",
    "-fprint0",
    "-fprintf",
    "-newerXY",
];

/// Of those, the ones that do more than look.
const WRITES: [&str; 5] = ["-files0-from", "-fls", "-fprint", "-fprint0", "-fprintf"];

/// Everything else `find` takes that only looks or prints.
const PLAIN: [&str; 35] = [
    "!",
    "(",
    ")",
    ",",
    "-E",
    "-H",
    "-L",
    "-O1",
    "-O2",
    "-O3",
    "-P",
    "-X",
    "-a",
    "-and",
    "-d",
    "-daystart",
    "-depth",
    "-empty",
    "-executable",
    "-false",
    "-follow",
    "-ls",
    "-mount",
    "-nogroup",
    "-not",
    "-nouser",
    "-o",
    "-or",
    "-print",
    "-print0",
    "-prune",
    "-quit",
    "-readable",
    "-true",
    "-xdev",
];

pub(super) enum FindWord {
    /// A folder, a test, or something it prints.
    Looks,
    /// Something that changes a file, or is not known.
    Acts,
    Starts {
        command: Vec<Word>,
        /// `{}` can stand for many files.
        together: bool,
        /// It runs in the folder of what was found.
        in_folder: bool,
    },
}

/// Read the words after `find`. When one of them could be an action nobody can see,
/// the error is its place, which is after the last word when one is missing.
pub(super) fn read_find(words: &[Word]) -> Result<Vec<FindWord>, usize> {
    let mut read = Vec::new();
    let mut at = 0;
    while let Some(word) = words.get(at) {
        at += 1;
        let Some(text) = word.known() else {
            if !word.is_operand() {
                return Err(at - 1);
            }
            read.push(FindWord::Looks);
            continue;
        };
        if matches!(text, "-exec" | "-execdir" | "-ok" | "-okdir") {
            let (command, together, end) =
                started(&words[at..], text.starts_with("-exec")).map_err(|unclear| at + unclear)?;
            at += end;
            read.push(FindWord::Starts {
                command,
                together,
                in_folder: text.ends_with("dir"),
            });
        } else if VALUED.contains(&text) || is_newer(text) {
            // A file and then a format.
            for _ in 0..if text == "-fprintf" { 2 } else { 1 } {
                if !words.get(at).is_some_and(Word::is_one) {
                    return Err(at);
                }
                at += 1;
            }
            read.push(if WRITES.contains(&text) {
                FindWord::Acts
            } else {
                FindWord::Looks
            });
        } else if PLAIN.contains(&text) || !text.starts_with('-') {
            read.push(FindWord::Looks);
        } else {
            read.push(FindWord::Acts);
        }
    }
    Ok(read)
}

/// Whether `text` compares two times, as `-newermt` does.
fn is_newer(text: &str) -> bool {
    text.strip_prefix("-newer")
        .is_some_and(|times| times.len() == 2 && times.bytes().all(|time| b"aBcmt".contains(&time)))
}

/// The command an action runs, up to its `;` or `+`, or the place of the word that
/// leaves its end open. `gathers` is whether a `+` after `{}` ends it too, which it does
/// not for one that asks about each file.
fn started(words: &[Word], gathers: bool) -> Result<(Vec<Word>, bool, usize), usize> {
    let mut command: Vec<Word> = Vec::new();
    for (index, word) in words.iter().enumerate() {
        match &word.text {
            Text::Known(text) if text == ";" => return Ok((command, false, index + 1)),
            Text::Known(text)
                if gathers && text == "+" && command.last().and_then(Word::known) == Some("{}") =>
            {
                return Ok((command, true, index + 1));
            }
            // It could be the `;` itself.
            Text::Many | Text::Pattern(_) => return Err(index),
            Text::One(lead) if lead.is_empty() => return Err(index),
            _ => command.push(word.clone()),
        }
    }
    Err(words.len())
}
