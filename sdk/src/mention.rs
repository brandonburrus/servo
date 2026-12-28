//! The text files, resources, and issues a message carries because the person named them in it.
//!
//! The log records no mention, only the message that was made of it, so a surface reads
//! the files back from its text. What writes the text and what reads it are here
//! together, because stored sessions depend on the spelling.

use std::borrow::Cow;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::name_source::Reference;
use crate::protocol::transcript::{BLOCK_TAGS, neutralised, without_tags};
use crate::theme::Role;

/// The tags of the block a file is sent in.
const OPEN: &str = "\n\n<file path=\"";
const CLOSE: &str = "\n</file>";
/// How the block of a resource begins.
const RESOURCE: &str = "\n\n<resource ";
/// How the block of an issue or a pull request begins.
const GITHUB: &str = "\n\n<github-reference ";

/// What a [`MentionedFile`] is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MentionKind {
    #[default]
    File,
    Resource,
    Issue,
    PullRequest,
}

/// How an issue or a pull request stands on GitHub.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GithubState {
    Open,
    /// A pull request that is not ready for review.
    Draft,
    Merged,
    /// A pull request that was closed and not merged.
    Closed,
    /// An issue that was closed because it is done.
    Completed,
    /// An issue that was closed for another reason.
    NotPlanned,
}

impl GithubState {
    const ALL: [Self; 6] = [
        Self::Open,
        Self::Draft,
        Self::Merged,
        Self::Closed,
        Self::Completed,
        Self::NotPlanned,
    ];

    /// Its name, as the block of an issue says it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Draft => "draft",
            Self::Merged => "merged",
            Self::Closed => "closed",
            Self::Completed => "completed",
            Self::NotPlanned => "not_planned",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.name() == name)
    }

    /// The role its number is drawn in, which has the color that GitHub gives it.
    #[must_use]
    pub fn role(self) -> Role {
        match self {
            Self::Open => Role::GithubOpen,
            Self::Draft | Self::NotPlanned => Role::Dim,
            Self::Merged | Self::Completed => Role::GithubMerged,
            Self::Closed => Role::GithubClosed,
        }
    }
}

/// Something that a message carried, as a transcript says it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MentionedFile {
    pub kind: MentionKind,
    /// Where it is in the workspace, or the server and the address of a resource, as they
    /// are typed after an `@`. The number of an issue, with its `#`.
    pub path: String,
    /// How many lines it had, or none when it was only named.
    pub lines: usize,
    /// What a resource or an issue is called.
    pub title: Option<String>,
    /// How an issue or a pull request stood when the message was sent.
    pub state: Option<GithubState>,
}

impl MentionedFile {
    /// The file at `path`, `lines` long.
    #[must_use]
    pub fn new(path: impl Into<String>, lines: usize) -> Self {
        Self {
            kind: MentionKind::File,
            path: path.into(),
            lines,
            title: None,
            state: None,
        }
    }

    with_fields!(
        with_kind => kind: MentionKind,
        with_title => title: Option<String>,
        with_state => state: Option<GithubState>,
    );
}

/// What follows the words of a message for the file at `path` that holds `body`.
///
/// `path` is written as it is, so it may hold no quote, angle bracket, or line break.
#[must_use]
pub fn mention_block(path: &str, body: &str) -> String {
    format!("{OPEN}{path}\">\n{}{CLOSE}", neutralised(body))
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
            let body = without_tags(body, &[&BLOCK_TAGS[..], &[tag.as_str()]].concat());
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
    let at = [OPEN, RESOURCE, GITHUB]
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
    if let Some(after) = text.strip_prefix(&GITHUB[2..]) {
        let (said, lines, after) = attributes(after, "\n</github-reference>")?;
        let kind = match said.get("kind")?.as_str() {
            "pull_request" => MentionKind::PullRequest,
            _ => MentionKind::Issue,
        };
        let path = format!("#{}", said.get("number")?);
        let state = said.get("state").and_then(|name| GithubState::named(name));
        let file = MentionedFile::new(path, lines).with_kind(kind);
        let file = file.with_state(state);
        return Some((file.with_title(said.get("title").cloned()), after));
    }
    let (said, lines, after) = attributes(text.strip_prefix(&RESOURCE[2..])?, "\n</resource>")?;
    let path = format!("{}:{}", said.get("server")?, said.get("uri")?);
    let file = MentionedFile::new(path, lines).with_kind(MentionKind::Resource);
    Some((file.with_title(said.get("title").cloned()), after))
}

/// The attributes that `rest` begins with, how many lines the body after them has, up to
/// `close`, and what comes after the block. A block without a body is a single tag.
fn attributes<'a>(
    mut rest: &'a str,
    close: &str,
) -> Option<(HashMap<&'a str, String>, usize, &'a str)> {
    let mut said = HashMap::new();
    loop {
        if let Some(after) = rest.strip_prefix("/>") {
            return Some((said, 0, after));
        }
        if let Some(after) = rest.strip_prefix(">\n") {
            let (body, after) = after.split_once(close)?;
            return Some((said, body.lines().count(), after));
        }
        let (name, after) = rest.trim_start_matches(' ').split_once("=\"")?;
        let (value, after) = after.split_once('"')?;
        said.insert(name, unquoted(value));
        rest = after;
    }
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

#[cfg(test)]
mod tests;
