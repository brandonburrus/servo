//! Text as the terminal draws it: what may be drawn, what a tab is, and how many
//! cells a piece of text takes. One place for all three, so that what is laid out
//! is what ends up on screen.

use std::borrow::Cow;

use servo_agent_plugin_sdk::display_safe;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// What a tab becomes. A terminal's own tab stop is its business and not the
/// page's, so the width a tab takes is the same everywhere and a wrapped line is
/// the width it was measured at.
pub(crate) const TAB: &str = "    ";

/// The most characters that follow a base in one cluster: a run of combining marks
/// longer than this is not one symbol, and measuring it as one would be quadratic in
/// the length of a line of nothing else.
const CLUSTER: usize = 32;

/// `text` as it may be drawn: nothing a terminal would act on or that turns the
/// direction of the words, and tabs as spaces.
///
/// For text that was decoded after it was first cleaned, as a character reference in
/// Markdown is.
pub(crate) fn drawn(text: &str) -> Cow<'_, str> {
    let safe = display_safe(text);
    if !safe.contains('\t') {
        return safe;
    }
    Cow::Owned(safe.replace('\t', TAB))
}

/// `line` as the pieces it can be broken between: each character that takes a cell
/// with what belongs to it, such as a variation selector, a combining mark, or the
/// rest of an emoji sequence. A control character stands alone.
pub(crate) fn clusters(line: &str) -> impl Iterator<Item = &str> {
    let mut start = 0;
    let mut chars = line.char_indices().peekable();
    std::iter::from_fn(move || {
        let (_, first) = chars.next()?;
        let mut end = start + first.len_utf8();
        let mut last = first;
        let mut followers = 0;
        // Regional indicators pair up into a flag.
        let mut flag = is_regional(first);
        while let Some(&(at, next)) = chars.peek() {
            let joins = !first.is_control()
                && !next.is_control()
                && (UnicodeWidthChar::width(next) == Some(0)
                    || last == '\u{200d}'
                    || matches!(next, '\u{1f3fb}'..='\u{1f3ff}')
                    || (flag && is_regional(next)));
            if !joins || followers == CLUSTER {
                break;
            }
            flag &= !is_regional(next);
            chars.next();
            end = at + next.len_utf8();
            last = next;
            followers += 1;
        }
        let cluster = &line[start..end];
        start = end;
        Some(cluster)
    })
}

fn is_regional(c: char) -> bool {
    matches!(c, '\u{1f1e6}'..='\u{1f1ff}')
}

/// The cells one cluster takes, which is what the renderer gives it.
fn cluster_width(cluster: &str) -> usize {
    match cluster.chars().next() {
        Some('\t') => TAB.len(),
        Some(first) if first.is_control() => 0,
        _ => UnicodeWidthStr::width(cluster),
    }
}

/// The cells `text` takes.
pub(crate) fn width(text: &str) -> usize {
    clusters(text).map(cluster_width).sum()
}

/// Each character of `text` with the cells it adds: a cluster's are all its first
/// character's, so a row is never broken inside one.
pub(crate) fn steps(text: &str) -> impl Iterator<Item = (char, usize)> + '_ {
    clusters(text).flat_map(|cluster| {
        let wide = cluster_width(cluster);
        let each = cluster.chars().enumerate();
        each.map(move |(at, ch)| (ch, if at == 0 { wide } else { 0 }))
    })
}

#[cfg(test)]
mod tests;
