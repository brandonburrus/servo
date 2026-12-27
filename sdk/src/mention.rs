//! The text files and the resources a message carries because the person named them in it.
//!
//! The log records no mention, only the message that was made of it, so a surface reads
//! the files back from its text. What writes the text and what reads it are here
//! together, because stored sessions depend on the spelling.

use std::borrow::Cow;

use crate::name_source::Reference;

/// The tags of the block a file is sent in.
const OPEN: &str = "\n\n<file path=\"";
const CLOSE: &str = "\n</file>";
/// How the block of a resource begins.
const RESOURCE: &str = "\n\n<resource ";

/// A file or a resource that a message carried, as a transcript says it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MentionedFile {
    /// Where it is in the workspace, or the server and the address of a resource, as they
    /// are typed after an `@`.
    pub path: String,
    /// How many lines it had, or none when it was only named.
    pub lines: usize,
    /// What a resource is called.
    pub title: Option<String>,
}

impl MentionedFile {
    /// The file at `path`, `lines` long.
    #[must_use]
    pub fn new(path: impl Into<String>, lines: usize) -> Self {
        Self {
            path: path.into(),
            lines,
            title: None,
        }
    }

    with_fields!(with_title => title: Option<String>);
}

/// What follows the words of a message for the file at `path` that holds `body`.
///
/// `path` is written as it is, so it may hold no quote, angle bracket, or line break.
#[must_use]
pub fn mention_block(path: &str, body: &str) -> String {
    format!("{OPEN}{path}\">\n{}{CLOSE}", without(body, "file"))
}

/// What follows the words of a message for something other than a file that it names.
///
/// Its attributes are escaped as in XML, and its text as that of a file is. One without
/// text is a single tag.
#[must_use]
pub fn reference_block(reference: &Reference) -> String {
    let tag = &reference.tag;
    let mut out = format!("\n\n<{tag}");
    for (name, value) in &reference.attributes {
        out.push_str(&format!(" {name}=\"{}\"", quoted(value)));
    }
    match &reference.body {
        Some(body) => {
            let body = without(&without(body, "file"), tag);
            out.push_str(&format!(">\n{body}\n</{tag}>"));
        }
        None => out.push_str("/>"),
    }
    out
}

/// The words of a message and what it carried, when files and resources follow its words
/// as [`mention_block`] and [`reference_block`] write them.
///
/// This is the shape of the text and not a record that a mention made it, which the
/// log does not keep: a person who types that whole shape hides their own words from
/// themselves and from no one else, and the model is sent them as written.
#[must_use]
pub fn split_mentions(text: &str) -> Option<(Cow<'_, str>, Vec<MentionedFile>)> {
    let at = [OPEN, RESOURCE]
        .iter()
        .filter_map(|open| text.find(open))
        .min()?;
    let (typed, mut rest) = (&text[..at], &text[at + 2..]);
    let mut files = Vec::new();
    loop {
        let (file, after) = carried(rest)?;
        files.push(file);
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

/// What the block that `text` begins with carries, and what comes after it.
fn carried(text: &str) -> Option<(MentionedFile, &str)> {
    if let Some(after) = text.strip_prefix(&OPEN[2..]) {
        let (path, after) = after.split_once("\">\n")?;
        let (body, after) = after.split_once(CLOSE)?;
        return Some((MentionedFile::new(path, body.lines().count()), after));
    }
    let mut rest = text.strip_prefix(&RESOURCE[2..])?;
    let (mut server, mut uri, mut title) = (None, None, None);
    let lines = loop {
        if let Some(after) = rest.strip_prefix("/>") {
            rest = after;
            break 0;
        }
        if let Some(after) = rest.strip_prefix(">\n") {
            let (body, after) = after.split_once("\n</resource>")?;
            rest = after;
            break body.lines().count();
        }
        let (name, after) = rest.trim_start_matches(' ').split_once("=\"")?;
        let (value, after) = after.split_once('"')?;
        match name {
            "server" => server = Some(unquoted(value)),
            "uri" => uri = Some(unquoted(value)),
            "title" => title = Some(unquoted(value)),
            _ => {}
        }
        rest = after;
    };
    let mut file = MentionedFile::new(format!("{}:{}", server?, uri?), lines);
    file.title = title;
    Some((file, rest))
}

/// `value` as it is written between the quotes of an attribute.
fn quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            ch if ch.is_control() => out.push(' '),
            ch => out.push(ch),
        }
    }
    out
}

fn unquoted(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Whether `text` is the line host redaction appends: `\n[redacted N secret(s)]`.
fn is_notice(text: &str) -> bool {
    text.strip_prefix("\n[redacted ")
        .and_then(|rest| rest.strip_suffix(" secret(s)]"))
        .is_some_and(|count| !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit()))
}

/// `body` with anything that could read as one of the two tags a `tag` block is made of
/// turned into text that is not one, whatever case it is written in and whatever
/// follows its name: the model does not read tags the way a parser does, so
/// `<FILE path=` and `</file >` and `<file path = "x">` are as much a forgery of a
/// block as the exact spelling. Any `<file` or `</file` is changed, which also
/// changes the start of a name like `<filename>`: a mark in front of it is a small
/// price against a file that can close its own block.
fn without(body: &str, tag: &str) -> String {
    let named = |rest: &str| {
        rest.get(..tag.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(tag))
    };
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..=at]);
        rest = &rest[at + 1..];
        if named(rest.strip_prefix('/').unwrap_or(rest)) {
            out.push('\\');
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests;
