//! Comparing two trees of a git repository, for a [`ChangeSource`](super::ChangeSource).
//!
//! A source gives the function that runs git, so the repository, the environment, and
//! what git may read of the machine stay its own to decide. Nothing here names a file to
//! git: a comparison of one file is of two blobs, so neither its name nor what the
//! checkout's attributes say of it reaches the command.

use std::collections::HashMap;

use super::{MOST_BYTES, MOST_LINES};
use crate::changes::{
    ChangeSide, ChangeStatus, ChangedFile, DiffLine, FileDiff, Hunk, LineCounts, LineSide,
};

/// What stands before the id of a nested repository's commit in
/// [`ChangedFile::content`], since it is no blob.
const COMMIT: &str = "commit:";

/// The mode of a nested repository.
const NESTED: &str = "160000";

/// A file above this is not read for its lines, only for its size.
const COUNTED: &str = "core.bigFileThreshold=64m";

/// What has git list how the files of two trees differ.
const LISTING: [&str; 11] = [
    "-c",
    COUNTED,
    "diff-tree",
    "-r",
    "-z",
    "--raw",
    "--numstat",
    "--no-abbrev",
    "--find-renames",
    "--no-ext-diff",
    "--no-textconv",
];

/// Why what git printed cannot be read when it ends too soon.
const CUT: &str = "git ended in the middle of a file";

/// Why a comparison failed: what `run` said, or output of git that cannot be read.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Problem<E> {
    /// What the function that runs git returned.
    Git(E),
    /// Git answered with something else than it was asked for.
    Unreadable(&'static str),
}

impl<E> From<E> for Problem<E> {
    fn from(error: E) -> Self {
        Self::Git(error)
    }
}

/// The files that differ between the trees `from` and `to`, in the order of their paths.
///
/// `run` runs git with the arguments and the input it is given, and returns what git
/// printed.
///
/// # Errors
///
/// Git failed, or printed something unexpected.
pub fn files<E>(
    mut run: impl FnMut(&[&str], &[u8]) -> Result<Vec<u8>, E>,
    from: &str,
    to: &str,
) -> Result<Vec<ChangedFile>, Problem<E>> {
    let printed = run(&[&LISTING[..], &[from, to]].concat(), b"")?;
    let mut files = [listed(&printed).map_err(Problem::Unreadable)?];
    sized(run, &mut files)?;
    let [files] = files;
    Ok(files)
}

/// The same for each of `pairs`, which are commits to compare from and to, with two runs of
/// git for all of them.
///
/// # Errors
///
/// Git failed, or printed something unexpected.
pub fn files_of_each<E>(
    mut run: impl FnMut(&[&str], &[u8]) -> Result<Vec<u8>, E>,
    pairs: &[(&str, &str)],
) -> Result<Vec<Vec<ChangedFile>>, Problem<E>> {
    if pairs.is_empty() {
        return Ok(Vec::new());
    }
    // A line has a commit, and then what to compare it with.
    let asked: String = pairs
        .iter()
        .map(|(from, to)| format!("{to} {from}\n"))
        .collect();
    let printed = run(
        &[&LISTING[..], &["--stdin", "--always"]].concat(),
        asked.as_bytes(),
    )?;
    // Each commit stands before its files, in a field of its own.
    let mut parts = Vec::new();
    let mut rest = &printed[..];
    for (_, to) in pairs {
        let (before, after) = headed(rest, to).ok_or(Problem::Unreadable(CUT))?;
        parts.push(before);
        rest = after;
    }
    parts.push(rest);
    let mut all = parts[1..]
        .iter()
        .map(|part| listed(part))
        .collect::<Result<Vec<_>, _>>()
        .map_err(Problem::Unreadable)?;
    sized(run, &mut all)?;
    Ok(all)
}

/// What stands in `printed` before and after the field that has only `commit`.
fn headed<'a>(printed: &'a [u8], commit: &str) -> Option<(&'a [u8], &'a [u8])> {
    let mut at = 0;
    for field in printed.split_inclusive(|byte| *byte == 0) {
        let end = at + field.len();
        if field.strip_suffix(&[0]).unwrap_or(field) == commit.as_bytes() {
            return Some((&printed[..at], &printed[end..]));
        }
        at = end;
    }
    None
}

/// Give the files of each list their sizes, and put them in the order of their paths.
fn sized<E>(
    mut run: impl FnMut(&[&str], &[u8]) -> Result<Vec<u8>, E>,
    lists: &mut [Vec<ChangedFile>],
) -> Result<(), Problem<E>> {
    let asked: String = lists
        .iter()
        .flatten()
        .flat_map(|file| [&file.content.0, &file.content.1])
        .flatten()
        .filter(|id| !id.starts_with(COMMIT))
        .map(|id| format!("{id}\n"))
        .collect();
    if !asked.is_empty() {
        let printed = run(
            &["cat-file", "--batch-check=%(objectname) %(objectsize)"],
            asked.as_bytes(),
        )?;
        let printed = String::from_utf8_lossy(&printed);
        // One that is gone says `missing` where its size would be.
        let sizes: HashMap<&str, u64> = printed
            .lines()
            .filter_map(|line| line.split_once(' '))
            .filter_map(|(id, size)| Some((id, size.parse().ok()?)))
            .collect();
        for file in lists.iter_mut().flatten() {
            let size = |id: &Option<String>| sizes.get(id.as_deref()?).copied();
            file.sizes = (size(&file.content.0), size(&file.content.1));
        }
    }
    for files in lists {
        files.sort_by(|one, other| one.path.cmp(&other.path));
    }
    Ok(())
}

/// How `file`, one that [`files`] listed, differs, with up to `around` unchanged lines
/// before and after each change.
///
/// # Errors
///
/// `file` names no content, git failed, or git printed something unexpected.
pub fn hunks<E>(
    mut run: impl FnMut(&[&str], &[u8]) -> Result<Vec<u8>, E>,
    file: &ChangedFile,
    around: u32,
) -> Result<FileDiff, Problem<E>> {
    let (before, after) = &file.content;
    if [before, after].into_iter().flatten().any(|id| !is_id(id)) {
        return Err(Problem::Unreadable("the file names no content"));
    }
    let commit = |id: &Option<String>| {
        id.as_deref()
            .and_then(|id| id.strip_prefix(COMMIT))
            .map(|id| format!("Commit {id} of a nested repository"))
    };
    let nested = (commit(before), commit(after));
    if nested != (None, None) {
        let line = |side, text: Option<String>| text.map(|text| DiffLine::new(side, text));
        let lines = line(LineSide::Before, nested.0)
            .into_iter()
            .chain(line(LineSide::After, nested.1))
            .collect();
        return Ok(FileDiff::Hunks {
            hunks: vec![Hunk::new(1, 1, "", lines)],
        });
    }
    if file.filtered {
        return Ok(FileDiff::Filtered);
    }
    if before == after {
        return Ok(FileDiff::Hunks { hunks: Vec::new() });
    }
    let longest = file.sizes.0.max(file.sizes.1).unwrap_or_default();
    let changed = file
        .counts
        .map_or(0, |counts| counts.added + counts.removed);
    if longest > MOST_BYTES || changed > MOST_LINES {
        return Ok(FileDiff::TooLarge);
    }
    let mut empty = None;
    let mut blob = |id: &Option<String>| -> Result<String, E> {
        if let Some(id) = id {
            return Ok(id.clone());
        }
        // Compared with a file that has nothing in it, which the repository may lack.
        if empty.is_none() {
            let made = run(&["hash-object", "-w", "--stdin"], b"")?;
            empty = Some(String::from_utf8_lossy(&made).trim().to_owned());
        }
        Ok(empty.clone().unwrap_or_default())
    };
    let (from, to) = (blob(before)?, blob(after)?);
    // No file that is compared has more lines than bytes, and git refuses larger numbers.
    let around = format!("--unified={}", u64::from(around).min(MOST_BYTES));
    let printed = run(
        &[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            &around,
            &from,
            &to,
        ],
        b"",
    )?;
    patch(&printed).map_err(Problem::Unreadable)
}

/// What `file`, one that [`files`] listed, held on `side`. Nothing where there was no such file.
///
/// # Errors
///
/// `file` names no content, git keeps it behind a filter or has it no more, or it has more than
/// [`MOST_CONTENT`](super::MOST_CONTENT).
pub fn content<E>(
    mut run: impl FnMut(&[&str], &[u8]) -> Result<Vec<u8>, E>,
    file: &ChangedFile,
    side: ChangeSide,
) -> Result<Vec<u8>, Problem<E>> {
    let id = match side {
        ChangeSide::Before => &file.content.0,
        _ => &file.content.1,
    };
    let Some(id) = id else {
        return Ok(Vec::new());
    };
    if !is_id(id) || id.starts_with(COMMIT) {
        return Err(Problem::Unreadable("the file names no content"));
    }
    if file.filtered {
        return Err(Problem::Unreadable("a git filter stands before this file"));
    }
    // The set can come from another process, so what it says of the size counts for nothing.
    let size = run(&["cat-file", "-s", id], b"")?;
    let size = String::from_utf8_lossy(&size).trim().parse::<u64>();
    match size {
        Ok(size) if size <= super::MOST_CONTENT => {}
        Ok(_) => return Err(Problem::Unreadable("this file is too large to show")),
        Err(_) => return Err(Problem::Unreadable("git has the file no more")),
    }
    Ok(run(&["cat-file", "blob", id], b"")?)
}

/// Whether `id` is one that [`files`] can have made, and so never an option or a name.
fn is_id(id: &str) -> bool {
    let id = id.strip_prefix(COMMIT).unwrap_or(id);
    matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// What `git diff-tree -z --raw --numstat` printed: every file, and then the counts of
/// every file.
fn listed(printed: &[u8]) -> Result<Vec<ChangedFile>, &'static str> {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let mut fields = printed.split(|byte| *byte == 0).peekable();
    let mut files: Vec<ChangedFile> = Vec::new();
    let mut at: HashMap<&[u8], usize> = HashMap::new();
    // `:<old mode> <new mode> <old id> <new id> <status>`, then its name, or its two names.
    while let Some(meta) = fields.next_if(|field| field.starts_with(b":")) {
        let meta = text(meta);
        let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, old, new, status] = parts.as_slice() else {
            return Err("git listed a file in another form");
        };
        let first = fields.next().ok_or(CUT)?;
        let content = |mode: &str, id: &str| match mode {
            "000000" => None,
            NESTED => Some(format!("{COMMIT}{id}")),
            _ => Some(id.to_owned()),
        };
        let (status, name) = match status.chars().next() {
            Some('A') => (ChangeStatus::Added, first),
            Some('D') => (ChangeStatus::Deleted, first),
            Some('R') => (ChangeStatus::Renamed, fields.next().ok_or(CUT)?),
            Some(_) => (ChangeStatus::Modified, first),
            None => return Err("git listed a file without a status"),
        };
        let mut file = ChangedFile::new(text(name), status);
        if status == ChangeStatus::Renamed {
            file.renamed_from = Some(text(first));
        }
        file.content = (content(old_mode, old), content(new_mode, new));
        at.insert(name, files.len());
        files.push(file);
    }
    // `<added>\t<removed>\t<name>`, or an empty name and the two of a renamed file.
    while let Some(counts) = fields.next() {
        if counts.is_empty() {
            continue;
        }
        let mut parts = counts.splitn(3, |byte| *byte == b'\t');
        let (Some(added), Some(removed), Some(name)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err("git counted a file in another form");
        };
        let name = if name.is_empty() {
            fields.next().ok_or(CUT)?;
            fields.next().ok_or(CUT)?
        } else {
            name
        };
        // A binary file has `-` for both.
        let count = |bytes: &[u8]| std::str::from_utf8(bytes).ok()?.parse().ok();
        if let (Some(&file), Some(added), Some(removed)) =
            (at.get(name), count(added), count(removed))
        {
            files[file].counts = Some(LineCounts::new(added, removed));
        }
    }
    Ok(files)
}

/// What `git diff` printed for two blobs.
fn patch(printed: &[u8]) -> Result<FileDiff, &'static str> {
    let printed = String::from_utf8_lossy(printed);
    let printed = printed.strip_suffix('\n').unwrap_or(&printed);
    let mut hunks: Vec<Hunk> = Vec::new();
    // How many lines of the hunk are still to come on each side. Only they say where it
    // ends: a line that starts with `@@` can be one of the file's.
    let mut left = (0u64, 0u64);
    for line in printed.split('\n') {
        if left != (0, 0) {
            let hunk = hunks.last_mut().ok_or("git counted lines of no change")?;
            let (side, text) = match line.as_bytes().first() {
                Some(b'+') => (LineSide::After, &line[1..]),
                Some(b'-') => (LineSide::Before, &line[1..]),
                Some(b' ') => (LineSide::Both, &line[1..]),
                Some(b'\\') => {
                    unended(hunk);
                    continue;
                }
                None => (LineSide::Both, line),
                Some(_) => return Err("git ended in the middle of a change"),
            };
            if side != LineSide::After {
                left.0 = left.0.saturating_sub(1);
            }
            if side != LineSide::Before {
                left.1 = left.1.saturating_sub(1);
            }
            hunk.lines.push(DiffLine::new(side, text));
        } else if let Some(head) = line.strip_prefix("@@ -") {
            let (ranges, under) = head.split_once(" @@").ok_or("git began a change oddly")?;
            let (before, after) = ranges.split_once(" +").ok_or("git began a change oddly")?;
            let (before, from) = range(before).ok_or("git numbered a change oddly")?;
            let (after, to) = range(after).ok_or("git numbered a change oddly")?;
            left = (from, to);
            hunks.push(Hunk::new(before, after, under.trim(), Vec::new()));
        } else if line.starts_with('\\') {
            if let Some(hunk) = hunks.last_mut() {
                unended(hunk);
            }
        } else if line.starts_with("Binary files ") {
            return Ok(FileDiff::Binary);
        }
    }
    if left != (0, 0) {
        return Err("git ended in the middle of a change");
    }
    Ok(FileDiff::Hunks { hunks })
}

/// Mark the last line, which `\ No newline at end of file` is about.
fn unended(hunk: &mut Hunk) {
    if let Some(line) = hunk.lines.last_mut() {
        line.unended = true;
    }
}

/// `<first line>,<count>`, whose count is left out when it is one.
fn range(text: &str) -> Option<(u64, u64)> {
    match text.split_once(',') {
        Some((first, count)) => Some((first.parse().ok()?, count.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

#[cfg(test)]
mod tests;
