//! One note: its name, what it says, and the file it is kept in.

use std::fmt::Write as _;

use servo_agent_sdk::is_invisible;
use sha2::{Digest as _, Sha256};

/// The most characters of a name.
pub(crate) const NAME_CHARS: usize = 64;
/// The most characters of the line that says the fact.
pub(crate) const ABOUT_CHARS: usize = 150;
/// The most bytes of the details.
pub(crate) const DETAILS_BYTES: usize = 4 * 1024;

const FENCE: &str = "---";

/// Who a note is by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    Owner,
    Model,
    Reflection,
}

impl By {
    /// How it is written in a file.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Model => "model",
            Self::Reflection => "reflection",
        }
    }

    /// How a person and the model are told.
    pub(crate) fn said(self) -> &'static str {
        match self {
            Self::Owner => "the user",
            Self::Model => "the model",
            Self::Reflection => "Reflection",
        }
    }
}

/// Who said whether a note is important.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Important {
    /// Nobody said.
    #[default]
    Unsaid,
    Owner,
    Reflection,
    /// The owner said that it is not.
    No,
}

impl Important {
    pub(crate) fn is(self) -> bool {
        matches!(self, Self::Owner | Self::Reflection)
    }
}

/// One note, without its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Note {
    /// The fact itself, in one line.
    pub(crate) about: String,
    pub(crate) details: String,
    /// The day it was saved, as it is written.
    pub(crate) saved: Option<String>,
    pub(crate) by: By,
    pub(crate) session: Option<String>,
    pub(crate) branch: Option<String>,
    /// The name of the project a note for every project was saved in.
    pub(crate) project: Option<String>,
    pub(crate) important: Important,
}

/// Whether `name` can name a note. Nothing else ever becomes a part of a path.
pub(crate) fn is_name(name: &str) -> bool {
    (1..=NAME_CHARS).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !name.starts_with('-')
}

/// `text` without what a reader could not see and a terminal would act on.
pub(crate) fn visible(text: &str) -> String {
    text.chars()
        .filter(|c| matches!(c, '\n' | '\t') || !(c.is_control() || is_invisible(*c)))
        .collect()
}

/// `text` as one line of at most [`ABOUT_CHARS`].
fn line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").chars().take(ABOUT_CHARS).collect()
}

impl Note {
    pub(crate) fn new(about: &str, details: &str, by: By) -> Self {
        Self {
            about: line(&visible(about)),
            details: visible(details).trim().to_owned(),
            saved: None,
            by,
            session: None,
            branch: None,
            project: None,
            important: Important::Unsaid,
        }
    }

    /// Read a file, whoever wrote it. One without front matter, or with a broken one, is
    /// the owner's, and its first line says what it is about.
    pub(crate) fn read(file: &str) -> Self {
        let file = visible(&file.replace("\r\n", "\n"));
        let Some((head, body)) = front_matter(&file) else {
            let body = file.trim();
            let (first, rest) = body.split_once('\n').unwrap_or((body, ""));
            return Self::new(first.trim_start_matches(['#', ' ', '-']), rest, By::Owner);
        };
        let mut note = Self::new("", body, By::Owner);
        for field in head.lines() {
            let Some((key, value)) = field.split_once(':') else {
                continue;
            };
            let value = unquoted(value);
            let some = (!value.is_empty()).then(|| line(&value));
            match key.trim() {
                "about" => note.about = line(&value),
                "saved" => note.saved = some,
                "session" => note.session = some,
                "branch" => note.branch = some,
                "project" => note.project = some,
                "by" => {
                    note.by = match value.as_str() {
                        "model" => By::Model,
                        "reflection" => By::Reflection,
                        _ => By::Owner,
                    }
                }
                "important" => {
                    note.important = match value.as_str() {
                        "reflection" => Important::Reflection,
                        "no" | "false" => Important::No,
                        "" => Important::Unsaid,
                        _ => Important::Owner,
                    }
                }
                _ => {}
            }
        }
        if note.about.is_empty() {
            let first = note.details.lines().next().unwrap_or_default();
            note.about = line(first.trim_start_matches(['#', ' ', '-']));
        }
        note
    }

    /// The file it is kept in.
    pub(crate) fn file(&self) -> String {
        let mut file = format!("{FENCE}\nabout: {}\n", quoted(&self.about));
        let mut field = |key: &str, value: &Option<String>| {
            if let Some(value) = value {
                let _ = writeln!(file, "{key}: {}", quoted(value));
            }
        };
        field("saved", &self.saved);
        field("by", &Some(self.by.word().to_owned()));
        field("session", &self.session);
        field("branch", &self.branch);
        field("project", &self.project);
        let important = match self.important {
            Important::Unsaid => None,
            Important::Owner => Some("owner"),
            Important::Reflection => Some("reflection"),
            Important::No => Some("no"),
        };
        field("important", &important.map(str::to_owned));
        file.push_str(FENCE);
        file.push('\n');
        if !self.details.is_empty() {
            file.push_str(&self.details);
            file.push('\n');
        }
        file
    }

    /// Whether both say the same, whoever wrote them and whenever.
    pub(crate) fn says_same(&self, other: &Self) -> bool {
        self.about == other.about && self.details == other.details
    }

    /// What tells one text from another.
    pub(crate) fn digest(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.about.as_bytes());
        hasher.update([0]);
        hasher.update(self.details.as_bytes());
        hex(&hasher.finalize())
    }
}

/// The front matter and what follows it.
fn front_matter(file: &str) -> Option<(&str, &str)> {
    let rest = file.trim_start_matches('\n').strip_prefix("---\n")?;
    if let Some(body) = rest.strip_prefix("---\n") {
        return Some(("", body));
    }
    match rest.split_once("\n---\n") {
        Some(parts) => Some(parts),
        None => rest.strip_suffix("\n---").map(|head| (head, "")),
    }
}

/// `value` as YAML reads it back: in quotes when it holds anything that means something.
fn quoted(value: &str) -> String {
    let plain = value.starts_with(|c: char| c.is_alphanumeric())
        && !value.contains(": ")
        && !value.contains(" #")
        && !value.ends_with(':')
        && !matches!(
            value,
            "true" | "false" | "null" | "yes" | "no" | "on" | "off"
        );
    match plain || value == "no" {
        true => value.to_owned(),
        false => serde_json::Value::from(value).to_string(),
    }
}

fn unquoted(value: &str) -> String {
    let value = value.trim();
    if value.starts_with('"')
        && let Ok(text) = serde_json::from_str::<String>(value)
    {
        return text;
    }
    match value
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        Some(text) => text.replace("''", "'"),
        None => value.to_owned(),
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
mod tests;
