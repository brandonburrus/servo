//! How a person names one place in the config, and the value they put there.
//!
//! A key is dot-separated (`tui.bash_verbosity`), but a provider or model id can
//! itself hold a dot (`gpt-4.1`), so a segment can be written whole two ways: as a
//! JSON string (`models."gpt-4.1".context_window`, the way TOML quotes a dotted
//! key) or in brackets (`models[gpt-4.1].context_window`). Both name the same
//! path; a listing prints the quoted form, and only where a segment needs it.

use serde_json::Value;
use servo_agent_plugin_sdk::json::sorted;

/// Parse a key such as `providers.openai.models."gpt-4.1".context_window`.
///
/// The error is the problem alone, for the caller to attach its source.
pub(super) fn parse(text: &str) -> Result<Vec<String>, String> {
    let (path, rest) = parse_prefix(text)?;
    if !rest.is_empty() {
        return Err(format!("{text} has {rest} after the key"));
    }
    Ok(path)
}

/// Split `key=value` at the first `=` that is not inside a quoted or bracketed
/// segment, so a model id holding `=` can still be named.
pub(super) fn split_assignment(text: &str) -> Result<(Vec<String>, &str), String> {
    let (path, rest) = parse_prefix(text)?;
    match rest.strip_prefix('=') {
        Some(value) => Ok((path, value)),
        None if rest.is_empty() => Err(format!("{text} has no =value")),
        None => Err(format!("{text} has {rest} after the key")),
    }
}

/// The key as a person would type it: bare segments joined by dots, and a
/// segment that could not be read back bare written as a JSON string.
pub fn display(path: &[String]) -> String {
    let mut text = String::new();
    for (index, segment) in path.iter().enumerate() {
        if index > 0 {
            text.push('.');
        }
        if is_bare(segment) {
            text.push_str(segment);
        } else {
            text.push_str(&Value::String(segment.clone()).to_string());
        }
    }
    text
}

/// A value typed on a command line: JSON when it parses as JSON, the text itself
/// as a string otherwise.
///
/// `output` is a string and `5000` a number without quoting either; a string
/// that would parse as something else is written quoted, `'"true"'`.
pub fn parse_value(text: &str) -> Value {
    serde_json::from_str(text).map_or_else(|_| Value::String(text.to_owned()), sorted)
}

/// Whether `segment` reads back as itself without quoting.
fn is_bare(segment: &str) -> bool {
    !segment.is_empty() && segment.chars().all(|c| !ends_bare(c))
}

/// A character that ends a bare segment.
fn ends_bare(c: char) -> bool {
    matches!(c, '.' | '[' | ']' | '"' | '=') || c.is_whitespace()
}

/// Read one key from the front of `text`, returning the rest unread.
fn parse_prefix(text: &str) -> Result<(Vec<String>, &str), String> {
    let mut path = Vec::new();
    let mut rest = text;
    // Whether the next thing must be a segment: at the start and after a dot.
    let mut need_segment = true;
    loop {
        if let Some(after) = rest.strip_prefix('[') {
            let Some(end) = after.find(']') else {
                return Err(format!("{text} opens a [ it does not close"));
            };
            let segment = &after[..end];
            if segment.is_empty() {
                return Err(format!("{text} has an empty [] segment"));
            }
            path.push(segment.to_owned());
            rest = &after[end + 1..];
            need_segment = false;
        } else if need_segment {
            let (segment, after) = segment(text, rest)?;
            path.push(segment);
            rest = after;
            need_segment = false;
        } else if let Some(after) = rest.strip_prefix('.') {
            rest = after;
            need_segment = true;
        } else {
            return Ok((path, rest));
        }
    }
}

/// Read one bare or quoted segment from the front of `rest`.
fn segment<'a>(text: &str, rest: &'a str) -> Result<(String, &'a str), String> {
    if rest.starts_with('"') {
        // The shortest prefix that is a whole JSON string is the segment, so an
        // escaped quote inside it does not end it.
        let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        return match stream.next() {
            Some(Ok(segment)) if !segment.is_empty() => {
                Ok((segment, &rest[stream.byte_offset()..]))
            }
            Some(Ok(_)) => Err(format!("{text} has an empty quoted segment")),
            _ => Err(format!("{text} opens a quoted segment it does not close")),
        };
    }
    let end = rest.find(ends_bare).unwrap_or(rest.len());
    if end == 0 {
        return Err(if rest.is_empty() {
            format!("{text} ends where a key segment should be")
        } else {
            format!("{text} has an empty key segment")
        });
    }
    Ok((rest[..end].to_owned(), &rest[end..]))
}

#[cfg(test)]
mod tests;
