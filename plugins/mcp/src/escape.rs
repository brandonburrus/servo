//! Escaping for text an MCP server controls.
//!
//! A server's names, descriptions, schema labels, results, and error details all
//! reach a terminal. Controls other than newline and tab are spelled visibly so
//! they cannot drive the terminal, and the same goes for the bidirectional
//! formatting characters that only reorder what is drawn.

use std::borrow::Cow;
use std::fmt::Write as _;

/// Text from a server, safe to print while keeping paragraph and tab layout.
///
/// Returns the input borrowed when it holds nothing unsafe. Control characters
/// other than newline and tab, and bidirectional formatting characters
/// U+202A–U+202E and U+2066–U+2069, are spelled `\u{...}`.
pub(crate) fn escape(text: &str) -> Cow<'_, str> {
    let unsafe_char = |ch: char| {
        (ch.is_control() && !matches!(ch, '\n' | '\t'))
            || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    if !text.chars().any(unsafe_char) {
        return Cow::Borrowed(text);
    }
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if unsafe_char(ch) {
            let _ = write!(escaped, "\\u{{{:x}}}", ch as u32);
        } else {
            escaped.push(ch);
        }
    }
    Cow::Owned(escaped)
}

/// A serialized JSON document, safe to print while staying valid JSON.
///
/// Controls, DEL, C1 controls, and bidirectional formatting characters are written
/// as JSON `\uXXXX` escapes instead of literal characters, so a parser reads the
/// same values and a terminal draws nothing they can act on.
pub fn escape_json(json: &str) -> Cow<'_, str> {
    let unsafe_char = |ch: char| {
        (ch.is_control() && !matches!(ch, '\n' | '\t'))
            || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    if !json.chars().any(unsafe_char) {
        return Cow::Borrowed(json);
    }
    let mut escaped = String::with_capacity(json.len());
    for ch in json.chars() {
        if unsafe_char(ch) {
            let _ = write!(escaped, "\\u{:04x}", ch as u32);
        } else {
            escaped.push(ch);
        }
    }
    Cow::Owned(escaped)
}

/// Fold all whitespace to single spaces; for fields that must stay on one line.
pub(crate) fn flatten(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// [`flatten`] then [`escape`], for a one-line field or message.
pub(crate) fn escape_line(text: &str) -> String {
    escape(&flatten(text)).into_owned()
}

#[cfg(test)]
mod tests;
