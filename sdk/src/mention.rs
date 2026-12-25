//! The text files a message carries because the person named them in it.
//!
//! The log records no mention, only the message that was made of it, so a surface reads
//! the files back from its text. What writes the text and what reads it are here
//! together, because stored sessions depend on the spelling.

use std::borrow::Cow;

/// The tags of the block a file is sent in.
const OPEN: &str = "\n\n<file path=\"";
const CLOSE: &str = "\n</file>";

/// A file that a message carried, as a transcript says it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MentionedFile {
    /// Where it is in the workspace.
    pub path: String,
    /// How many lines it had.
    pub lines: usize,
}

impl MentionedFile {
    /// The file at `path`, `lines` long.
    #[must_use]
    pub fn new(path: impl Into<String>, lines: usize) -> Self {
        Self {
            path: path.into(),
            lines,
        }
    }
}

/// What follows the words of a message for the file at `path` that holds `body`.
///
/// `path` is written as it is, so it may hold no quote, angle bracket, or line break.
#[must_use]
pub fn mention_block(path: &str, body: &str) -> String {
    format!("{OPEN}{path}\">\n{}{CLOSE}", escaped(body))
}

/// The words of a message and the files it carried, when files follow its words as
/// [`mention_block`] writes them.
///
/// This is the shape of the text and not a record that a mention made it, which the
/// log does not keep: a person who types that whole shape hides their own words from
/// themselves and from no one else, and the model is sent them as written.
#[must_use]
pub fn split_mentions(text: &str) -> Option<(Cow<'_, str>, Vec<MentionedFile>)> {
    let at = text.find(OPEN)?;
    let (typed, mut rest) = (&text[..at], &text[at + 2..]);
    let mut files = Vec::new();
    loop {
        let after = rest.strip_prefix(&OPEN[2..])?;
        let (path, after) = after.split_once("\">\n")?;
        let (body, after) = after.split_once(CLOSE)?;
        files.push(MentionedFile::new(path, body.lines().count()));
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

#[cfg(test)]
mod tests;
