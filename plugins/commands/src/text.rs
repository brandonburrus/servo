//! Reading a command line and writing a table cell.

use servo_agent_sdk::display_safe;

/// The first whitespace-separated word of `text` and the rest of it, trimmed.
pub(crate) fn first_word(text: &str) -> (&str, &str) {
    let text = text.trim();
    text.split_once(char::is_whitespace)
        .map_or((text, ""), |(word, rest)| (word, rest.trim()))
}

/// Text as one Markdown table cell. An unescaped `|` ends the cell, even inside
/// a code span, so a value that holds one would otherwise split across the columns.
pub(crate) fn cell(text: &str) -> String {
    text.replace('|', "\\|")
}

/// `text` on one line, with nothing in it a terminal would act on and no run of
/// spaces to push what follows onto a row of its own.
pub(crate) fn plain(text: &str) -> String {
    display_safe(text)
        .replace('`', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
