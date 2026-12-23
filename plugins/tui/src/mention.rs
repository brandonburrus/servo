//! The files a line names with `@`, read for the model.
//!
//! A mention is the person's own words naming a file, so it is read here, on the
//! surface, before the line is sent: the text that reaches the session is the line
//! as typed with each file it named after it, and everything downstream (the log,
//! the redaction pass, the title, a resume) sees one ordinary message. Nothing a
//! model writes is ever read for mentions, which is why this is not a hook.
//!
//! A mention that cannot be read does not stop the line. It is sent as the words it
//! was, and the reason is returned beside it for the surface to say.

use servo_agent_sdk::Warning;
use std::borrow::Cow;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::input::Draft;

/// The most one file may be, in bytes. A mention is for a file read in full, and a
/// file past this is one the model should be reading in pieces with a command.
const FILE_LIMIT: u64 = 256 * 1024;

/// The most all the files of one line may be, in bytes, so that a line naming many
/// files cannot add up to what no single file is allowed to.
const LINE_LIMIT: usize = 1024 * 1024;

/// How much of a file is looked at to decide it is text.
const SNIFF: usize = 8 * 1024;

/// The characters that end a sentence or close a bracket, which are not part of a
/// path unless the path really ends in one.
const TRAILING: &[char] = &['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"'];

/// The tags of the block a file is sent in. [`split`] reads them back from the log,
/// which records no mention, so a stored session depends on their spelling.
const OPEN: &str = "\n\n<file path=\"";
const CLOSE: &str = "\n</file>";

/// What a line names, read.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Attachments {
    /// What follows the line when it is sent: each file, in the order it was first
    /// named.
    pub(crate) suffix: String,
    /// One sentence for each mention that was sent as the words it was.
    pub(crate) warnings: Vec<Warning>,
}

/// A file a sent line carried, as the transcript says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mentioned {
    pub(crate) path: String,
    pub(crate) lines: usize,
}

/// Why a mention was not read.
#[derive(Debug, PartialEq, Eq)]
enum Refused {
    Missing,
    Outside,
    Protected,
    Directory,
    NotText,
    Large(u64),
    Over,
    /// The file was swapped for another, or its path was made to lead somewhere
    /// else, between being checked and being read.
    Changed,
    /// A name that cannot be written inside the block that carries the file.
    Name,
}

impl Refused {
    fn said(&self) -> String {
        match self {
            Self::Missing => "there is no such file in this workspace".to_owned(),
            Self::Outside => "it is outside this workspace".to_owned(),
            Self::Protected => "the sandbox protects it".to_owned(),
            Self::Directory => "it is a directory".to_owned(),
            Self::NotText => "it is not a text file".to_owned(),
            Self::Large(bytes) => format!(
                "it is {} KiB and a mention reads at most {} KiB",
                bytes.div_ceil(1024),
                FILE_LIMIT / 1024
            ),
            Self::Over => format!(
                "the files this line names are already over {} KiB",
                LINE_LIMIT / 1024
            ),
            Self::Changed => "it changed while it was being read".to_owned(),
            Self::Name => "its name has characters a mention cannot carry".to_owned(),
        }
    }
}

/// One `@` in a line, with the spellings of the path it may be naming.
#[derive(Debug, PartialEq, Eq)]
struct Token {
    /// Where the mention sits in the line, in bytes.
    range: Range<usize>,
    /// The mention as it was written, `@` and quotes included.
    written: String,
    /// The paths it may mean, most likely first: as written, and with the
    /// punctuation a sentence puts after a word taken off it.
    paths: Vec<String>,
}

/// Every mention in what was typed, in order.
///
/// A mention is an `@` that begins a word and was typed: an `@` pasted in is part
/// of what someone else wrote, such as an annotation in code, and means nothing here.
fn tokens(draft: &Draft) -> Vec<Token> {
    let text = draft.text.as_str();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(ch) = text[at..].chars().next() {
        let begins = at == 0
            || text[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        if ch != '@' || !begins || !draft.typed_at(at) {
            at += ch.len_utf8();
            continue;
        }
        let rest = &text[at + 1..];
        // A quoted path holds whitespace, up to the quote that closes it. One that
        // never closes is read as the word it begins, which will not be found.
        if let Some(quoted) = rest.strip_prefix('"')
            && let Some(close) = quoted.find(['"', '\n'])
            && quoted[close..].starts_with('"')
        {
            let end = at + 2 + close + 1;
            found.push(Token {
                range: at..end,
                written: text[at..end].to_owned(),
                paths: vec![quoted[..close].to_owned()],
            });
            at = end;
            continue;
        }
        let word = rest.split(char::is_whitespace).next().unwrap_or_default();
        let end = at + 1 + word.len();
        if !word.is_empty() {
            let mut paths = vec![word.to_owned()];
            let stripped = word.trim_end_matches(TRAILING);
            if stripped.len() < word.len() && !stripped.is_empty() {
                paths.push(stripped.to_owned());
            }
            found.push(Token {
                range: at..end,
                written: text[at..end].to_owned(),
                paths,
            });
        }
        at = end.max(at + 1);
    }
    found
}

/// Where the mentions `draft` contains sit, in order, for drawing them apart.
pub(crate) fn ranges(draft: &Draft) -> Vec<Range<usize>> {
    tokens(draft).into_iter().map(|token| token.range).collect()
}

/// The files `draft` names that can be read, after it, and what to say about the
/// ones that cannot.
///
/// `workspace` is where relative paths are read from and what a path must stay
/// inside, once links are followed: a link in the workspace that points out of it
/// names nothing. `protected` is what the session's sandbox keeps from commands,
/// and a person's `@` does not get around it either. A workspace the surface does
/// not know yet reads nothing.
pub(crate) fn attach(draft: &Draft, workspace: &Path, protected: &[PathBuf]) -> Attachments {
    let mut out = Attachments::default();
    if workspace.as_os_str().is_empty() || draft.text.starts_with(['/', '!']) {
        return out;
    }
    let tokens = tokens(draft);
    if tokens.is_empty() {
        return out;
    }
    let root = workspace.canonicalize().ok();
    let protected: Vec<PathBuf> = protected
        .iter()
        .map(|path| path.canonicalize().unwrap_or_else(|_| path.clone()))
        .collect();
    let mut read: Vec<PathBuf> = Vec::new();
    let mut total = 0usize;
    for token in tokens {
        let mut refused = Refused::Missing;
        let mut taken = None;
        for path in &token.paths {
            let Some(root) = &root else {
                break;
            };
            match open(root, path, &protected) {
                Ok(file) => {
                    taken = Some(file);
                    break;
                }
                // The spelling with its punctuation is tried first, and what it
                // found out is the better answer to give if the next fails too
                // only when it got further than not finding anything.
                Err(why) if refused == Refused::Missing => refused = why,
                Err(_) => {}
            }
        }
        match taken {
            Some((canonical, label, body)) => {
                if read.contains(&canonical) {
                    continue;
                }
                if total + body.len() > LINE_LIMIT {
                    out.warnings.push(unread(&token.written, &Refused::Over));
                    continue;
                }
                total += body.len();
                out.suffix
                    .push_str(&format!("{OPEN}{label}\">\n{}{CLOSE}", escaped(&body)));
                read.push(canonical);
            }
            None => out.warnings.push(unread(&token.written, &refused)),
        }
    }
    out
}

/// `body` with anything that could read as one of the two tags a block is made of
/// turned into text that is not one, whatever case it is written in and whatever
/// follows its name: the model does not read tags the way a parser does, so
/// `<FILE path=` and `</file >` and `<file path = "x">` are as much a forgery of a
/// block as the exact spelling. Any `<file` or `</file` is changed, which also
/// changes the start of a name like `<filename>`: a mark in front of it is a small
/// price against a file that can close its own block.
fn escaped(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let tag = &rest[at..];
        let close = tag
            .get(..6)
            .is_some_and(|head| head.eq_ignore_ascii_case("</file"));
        let open = tag
            .get(..5)
            .is_some_and(|head| head.eq_ignore_ascii_case("<file"));
        match (close, open) {
            (true, _) => out.push_str("<\\/"),
            (_, true) => out.push_str("<\\"),
            _ => {
                out.push('<');
                rest = &tag[1..];
                continue;
            }
        }
        rest = &tag[if close { 2 } else { 1 }..];
    }
    out.push_str(rest);
    out
}

fn unread(written: &str, why: &Refused) -> Warning {
    let hint = match why {
        Refused::Missing => {
            "check the path is relative to this workspace, or attach the file another way"
        }
        Refused::Outside => "name a file inside this workspace, or attach it from outside",
        Refused::Protected => {
            "the sandbox protects this file; mention a file it allows or change the sandbox policy"
        }
        Refused::Directory => "mention a file inside the directory instead of the directory itself",
        Refused::NotText => "attach the file from outside the prompt, or mention a text file",
        Refused::Large(_) => "mention a smaller file, or attach it from outside the prompt",
        Refused::Over => "mention fewer or smaller files in one line, or attach them separately",
        Refused::Changed => "mention the file again once nothing else is writing it",
        Refused::Name => "rename the file to plain path characters, or attach it another way",
    };
    Warning::new(format!("{written} was sent as typed: {}", why.said()), hint)
}

/// Read `path` under `root`, if it may be: its canonical path, how the transcript
/// names it, and what it holds.
///
/// Checking a path and then reading it by name is a race a process that can write
/// in the workspace can win: it swaps the file for a link to a credential after the
/// check and before the read, and the credential is sent to the model. So the file
/// is opened once, without following a link at its end and without waiting on a
/// pipe, everything is asked of what was opened, at most the limit is read, and
/// afterwards the path must still lead to the same file inside the workspace.
///
/// Staying inside the workspace is the only guard, since the file is read on the host
/// and not through the executor. It is the test `contained` makes in the context
/// files plugin, which plugins cannot share.
fn open(
    root: &Path,
    path: &str,
    protected: &[PathBuf],
) -> Result<(PathBuf, String, String), Refused> {
    let canonical = root
        .join(path)
        .canonicalize()
        .map_err(|_| Refused::Missing)?;
    let Ok(relative) = canonical.strip_prefix(root) else {
        return Err(Refused::Outside);
    };
    if protected.iter().any(|kept| canonical.starts_with(kept)) {
        return Err(Refused::Protected);
    }
    // The name is written into an attribute and read back from it, so one that
    // could close it, or start another row, is not carried.
    let label = relative.to_string_lossy().replace('\\', "/");
    if label.contains(['"', '<', '>', '\n', '\r']) {
        return Err(Refused::Name);
    }
    let (file, body) = read(&canonical)?;
    // The path has to lead where it did when it was checked, to the file that was
    // read: a swap that was undone before this point still shows in which file is
    // there now.
    if root.join(path).canonicalize().ok().as_deref() != Some(canonical.as_path())
        || !same_file(&file, &canonical)
    {
        return Err(Refused::Changed);
    }
    Ok((canonical, label, body))
}

/// The text of the file at `canonical`, opened once and bounded.
fn read(canonical: &Path) -> Result<(std::fs::Metadata, String), Refused> {
    use std::io::Read;
    #[cfg(unix)]
    let mut file = pinned(canonical).map_err(|_| Refused::Changed)?;
    #[cfg(not(unix))]
    let mut file = std::fs::File::open(canonical).map_err(|_| Refused::Changed)?;
    let meta = file.metadata().map_err(|_| Refused::Missing)?;
    if meta.is_dir() {
        return Err(Refused::Directory);
    }
    if !meta.is_file() {
        return Err(Refused::NotText);
    }
    if meta.len() > FILE_LIMIT {
        return Err(Refused::Large(meta.len()));
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Refused::Missing)?;
    // A file that grew past its size when it was looked at is over the limit too.
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(Refused::Large(bytes.len() as u64));
    }
    if bytes[..bytes.len().min(SNIFF)].contains(&0) {
        return Err(Refused::NotText);
    }
    let body = String::from_utf8(bytes).map_err(|_| Refused::NotText)?;
    Ok((meta, body))
}

/// Open `canonical` one directory at a time, from the root, each through the one
/// before it and none by following a link.
///
/// The path was resolved a moment ago, so there is no link in it: one now is a swap,
/// and the walk refuses it where it stands. Opening the whole path by name would
/// follow a link in a directory above the file, and `O_NOFOLLOW` on the last name
/// does not look at those. Holding each directory open as the next is looked up in
/// it is what makes the file that is read the one under the directories that were
/// checked, whatever is renamed above them meanwhile. Not waiting for a writer: a
/// pipe would otherwise hold the surface until somebody opened the other end.
#[cfg(unix)]
fn pinned(canonical: &Path) -> std::io::Result<std::fs::File> {
    use nix::fcntl::{OFlag, open, openat};
    use nix::sys::stat::Mode;
    use std::path::Component;

    let refused = || std::io::Error::from(std::io::ErrorKind::InvalidInput);
    let mut names = canonical.components().peekable();
    if names.next() != Some(Component::RootDir) {
        return Err(refused());
    }
    let mut held = open(
        "/",
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
        Mode::empty(),
    )?;
    while let Some(component) = names.next() {
        let Component::Normal(name) = component else {
            return Err(refused());
        };
        let last = names.peek().is_none();
        let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
        let flags = match last {
            true => flags | OFlag::O_NONBLOCK,
            false => flags | OFlag::O_DIRECTORY,
        };
        let opened = openat(&held, name, flags, Mode::empty())?;
        if last {
            return Ok(std::fs::File::from(opened));
        }
        held = opened;
    }
    Err(refused())
}

/// Whether the file at `path` is the one `opened` was taken from.
#[cfg(unix)]
fn same_file(opened: &std::fs::Metadata, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).is_ok_and(|now| now.dev() == opened.dev() && now.ino() == opened.ino())
}

#[cfg(not(unix))]
fn same_file(_opened: &std::fs::Metadata, path: &Path) -> bool {
    path.is_file()
}

/// A sent line read back as the line that was typed and the files it carried, when
/// it is of the shape [`attach`] makes.
///
/// This is the shape of the text and not a record that a mention made it, which the
/// log does not keep: a person who types that whole shape hides their own words from
/// themselves and from no one else, and the model is sent them as written.
pub(crate) fn split(text: &str) -> Option<(Cow<'_, str>, Vec<Mentioned>)> {
    let at = text.find(OPEN)?;
    let (typed, mut rest) = (&text[..at], &text[at + 2..]);
    let mut files = Vec::new();
    loop {
        let after = rest.strip_prefix(&OPEN[2..])?;
        let (path, after) = after.split_once("\">\n")?;
        let (body, after) = after.split_once(CLOSE)?;
        files.push(Mentioned {
            path: path.to_owned(),
            lines: body.lines().count(),
        });
        if after.is_empty() {
            return Some((Cow::Borrowed(typed), files));
        }
        // Host redaction counts what it took out of the message after the last
        // block, and that count is the person's to see: it stays with their words.
        if is_notice(after) {
            let notice = after.trim_start_matches('\n');
            let said = match typed.is_empty() {
                true => notice.to_owned(),
                false => format!("{typed}\n{notice}"),
            };
            return Some((Cow::Owned(said), files));
        }
        rest = after.strip_prefix("\n\n")?;
    }
}

/// Whether `text` is the line host redaction appends: `\n[redacted N secret(s)]`.
fn is_notice(text: &str) -> bool {
    text.strip_prefix("\n[redacted ")
        .and_then(|rest| rest.strip_suffix(" secret(s)]"))
        .is_some_and(|count| !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(test)]
mod tests;
