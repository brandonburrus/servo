//! Reading a command line and writing a table cell.

use servo_agent_plugin_sdk::display_safe;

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

/// `text` with room after it, so that what follows starts `wide` columns in.
pub(crate) fn padded(text: &str, wide: usize) -> String {
    format!("{text:<width$}  ", width = wide.saturating_sub(2))
}

/// `count` of `one`.
pub(crate) fn many<N>(count: N, one: &str) -> String
where
    N: std::fmt::Display + PartialEq + From<u8>,
{
    match count == N::from(1) {
        true => format!("1 {one}"),
        false => format!("{count} {one}s"),
    }
}

/// The items as a sentence names them: `a`, `a and b`, `a, b and c`.
pub(crate) fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [before @ .., last] => format!("{} and {last}", before.join(", ")),
    }
}
