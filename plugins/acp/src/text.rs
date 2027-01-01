//! Text for an editor, which reads all of it as Markdown.

use std::path::Path;

use servo_agent_plugin_sdk::{RpcError, is_hidden};

use crate::acp::INTERNAL;

/// `text` with each character spelled out that a reader could not see, or that would turn the
/// words around it. A line break stays one.
pub(crate) fn spelled(text: &str) -> String {
    text.chars().fold(String::new(), |mut out, character| {
        if character != '\n' && is_hidden(character) {
            out.extend(character.escape_default());
        } else {
            out.push(character);
        }
        out
    })
}

/// A code block that holds `text`, whatever is in it.
pub(crate) fn block(text: &str, language: &str) -> String {
    let fence = "`".repeat(longest_run(text).max(2) + 1);
    let text = text.trim_end_matches('\n');
    format!("{fence}{language}\n{text}\n{fence}")
}

/// `text` as code within a line, with nothing in it hidden.
pub(crate) fn code(text: &str) -> String {
    let text = spelled(text).replace('\n', " ");
    let fence = "`".repeat(longest_run(&text) + 1);
    // One that starts or ends with a backtick needs room, and one that is blank keeps it.
    let room = match text.starts_with('`') || text.ends_with('`') || text.trim().is_empty() {
        true => " ",
        false => "",
    };
    format!("{fence}{room}{text}{room}{fence}")
}

fn longest_run(text: &str) -> usize {
    let runs = text.split(|character| character != '`');
    runs.map(str::len).max().unwrap_or_default()
}

/// A sentence with nothing in it that Markdown would read as anything else.
pub(crate) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in spelled(text).chars() {
        if matches!(
            character,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '|' | '~' | '!' | '&'
        ) {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

/// What is said and what can be done about it, in one go.
pub(crate) fn with_hint(message: &str, hint: Option<&str>) -> String {
    let message = message.trim_end();
    match hint.map(str::trim).filter(|hint| !hint.is_empty()) {
        None => message.to_owned(),
        Some(hint) => {
            let ends = message.ends_with(['.', '!', '?', ':']);
            let stop = if ends { "" } else { "." };
            let mut hint = hint.to_owned();
            if let Some(first) = hint.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            format!("{message}{stop} {hint}")
        }
    }
}

/// `error` as an editor shows it: it has no place for a hint, and gives its own meaning to
/// the numbers that Servo uses.
pub(crate) fn for_editor(error: &RpcError) -> RpcError {
    let hint = error.data.as_ref().and_then(|data| data.hint.as_deref());
    RpcError::with_code(INTERNAL, with_hint(&error.message, hint))
}

/// `path` as a person writes it, with `~` for the home folder.
pub(crate) fn short(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let below = home
        .as_deref()
        .filter(|home| home.parent().is_some())
        .and_then(|home| path.strip_prefix(home).ok());
    match below {
        Some(below) if below.as_os_str().is_empty() => "~".to_owned(),
        Some(below) => format!("~/{}", below.display()),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests;
