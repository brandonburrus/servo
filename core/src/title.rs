//! The title a listing shows for a session.
//!
//! A session's title is the first line of its first message until a person names
//! it. Both end up the same shape, so a listing never has to know which it is
//! showing: one line, no longer than [`TITLE_CHARS`].

use std::fmt;

use servo_agent_sdk::{ContentPart, EventPayload, display_safe, outside_words, safe_string};

/// The longest title a listing shows, in characters.
pub(crate) const TITLE_CHARS: usize = 60;

/// Why a name cannot become a session's title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameRefusal {
    /// Nothing is left of it once the spaces around it are gone.
    Empty,
    /// It holds a control character, which is a line break or an escape rather
    /// than a name: a listing prints one title to a line.
    Control,
}

impl fmt::Display for NameRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("a name needs at least one character besides spaces"),
            Self::Control => {
                f.write_str("a name cannot hold a control character, such as a line break")
            }
        }
    }
}

/// A line of text cut to the length a title is shown at.
pub(crate) fn shorten(line: &str) -> String {
    cut(line, TITLE_CHARS)
}

/// A line of text cut to `limit` characters.
pub(crate) fn cut(line: &str, limit: usize) -> String {
    if line.chars().count() <= limit {
        return line.to_owned();
    }
    // An ellipsis says the text goes on; a bare cut looks like a short line.
    let mut kept: String = line.chars().take(limit - 1).collect();
    kept.push('…');
    kept
}

/// A name a person typed, as a listing will show it.
///
/// It is trimmed and cut like a title taken from a message is, and not refused
/// for being long: the person chose a name, and the listing has to fit it. What
/// is refused is a name that is nothing, or that is not one line.
pub(crate) fn chosen_title(name: &str) -> Result<String, NameRefusal> {
    let name = name.trim();
    if name.is_empty() {
        return Err(NameRefusal::Empty);
    }
    if name.chars().any(char::is_control) {
        return Err(NameRefusal::Control);
    }
    Ok(shorten(name))
}

/// The first line of a message, shortened, or nothing if it is empty.
pub(crate) fn first_text(content: &[ContentPart]) -> Option<String> {
    let text = content.iter().find_map(|part| match part {
        ContentPart::Text { text } => Some(text.as_str()),
        _ => None,
    })?;
    // Cleaned before a line is picked: one that draws as nothing is not a title.
    let text = display_safe(text);
    let first = text.lines().find(|line| !line.trim().is_empty())?.trim();
    Some(shorten(first))
}

/// Take in what an event says about the title. `named` is whether a person chose the
/// one in force, which a generated name never replaces, whichever landed first.
pub(crate) fn retitle(title: &mut Option<String>, named: &mut bool, payload: &EventPayload) {
    match payload {
        EventPayload::UserMessage { content, .. } if title.is_none() => {
            *title = first_text(content);
        }
        // Wherever it is shown, it says that these are not the owner's words.
        EventPayload::OutsideMessage { content, from, .. } if title.is_none() => {
            let from = display_safe(from);
            let named = match first_text(outside_words(content)) {
                Some(text) => format!("from {from}: {text}"),
                None => format!("from {from}"),
            };
            *title = Some(shorten(&named));
        }
        EventPayload::SessionRenamed {
            title: name,
            generated,
        } => {
            if !*generated || !*named {
                *title = Some(safe_string(name.clone()));
            }
            *named |= !*generated;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
