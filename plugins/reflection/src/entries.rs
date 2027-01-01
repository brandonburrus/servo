//! A Markdown file as the entries that it tells an agent: items of lists, and paragraphs.
//!
//! Only what can be taken out as a whole is one that can go. Headings, code, tables, comments,
//! and front matter are none.

use std::ops::Range;

use servo_agent_plugin_sdk::helpers::front_matter;

/// One item, or one paragraph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    /// Its words on one line, without the mark of an item.
    pub(crate) text: String,
    /// The heading that it stands under.
    pub(crate) under: String,
    /// Whether nothing else hangs on it, such as items below it.
    pub(crate) can_go: bool,
    lines: Range<usize>,
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The mark of an item at the start of `line`, with the space after it.
fn mark(line: &str) -> Option<&str> {
    let bare = line.trim_start();
    let digits = bare.bytes().take_while(u8::is_ascii_digit).count();
    let end = match (digits, bare.as_bytes().get(digits)) {
        (0, Some(b'-' | b'*' | b'+')) => 1,
        (1..=9, Some(b'.' | b')')) => digits + 1,
        _ => return None,
    };
    let rest = &bare[end..];
    let space = rest.len() - rest.trim_start().len();
    (space > 0 && space < rest.len()).then(|| &bare[..end + space])
}

/// The entries of `text`, in its order.
pub(crate) fn entries(text: &str) -> Vec<Entry> {
    let mut found: Vec<Entry> = Vec::new();
    let mut under = String::new();
    // The items that the next line can belong to, with how far each is in.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut goes_on = false;
    let mut fence: Option<&str> = None;
    let mut in_comment = false;
    let matter = match front_matter::split(text) {
        Ok(matter) => matter.map_or(0, |matter| matter.body_line() - 1),
        // It does not end, so nothing is known to come after it.
        Err(_) => return found,
    };
    for (at, line) in text.lines().enumerate().skip(matter) {
        let bare = line.trim();
        if let Some(mark) = fence {
            if bare.starts_with(mark) {
                fence = None;
            }
            continue;
        }
        if in_comment || bare.starts_with("<!--") {
            in_comment = !bare.contains("-->");
            goes_on = false;
            continue;
        }
        if bare.is_empty() {
            goes_on = false;
            continue;
        }
        let far = indent(line);
        let starts = ["```", "~~~"]
            .into_iter()
            .find(|mark| bare.starts_with(mark));
        let is_heading = bare.starts_with('#') && far < 4;
        let mark = mark(line);
        if goes_on && starts.is_none() && !is_heading && mark.is_none() && !bare.starts_with('|') {
            if let Some(entry) = found.last_mut() {
                entry.text.push(' ');
                entry.text.push_str(bare);
                entry.lines.end = at + 1;
            }
            continue;
        }
        goes_on = false;
        // Whatever is further in hangs on the item over it.
        open.retain(|(_, item)| far > *item);
        if let Some((entry, _)) = open.last() {
            found[*entry].can_go = false;
        }
        if is_heading {
            under = bare.trim_start_matches('#').trim().to_owned();
            open.clear();
        } else if starts.is_some() {
            fence = starts;
        } else if !bare.starts_with('|') {
            if mark.is_some() {
                open.push((found.len(), far));
            }
            found.push(Entry {
                text: bare[mark.map_or(0, str::len)..].trim().to_owned(),
                under: under.clone(),
                can_go: true,
                lines: at..at + 1,
            });
            goes_on = true;
        }
    }
    found
}

/// The one entry of `text` that says `wanted` and can go.
fn only(text: &str, wanted: &str) -> Option<Entry> {
    let mut same = entries(text).into_iter().filter(|it| it.text == wanted);
    let entry = same.next().filter(|entry| entry.can_go)?;
    same.next().is_none().then_some(entry)
}

/// `text` without the entry that says `wanted`. `None` when there is not just one.
pub(crate) fn without(text: &str, wanted: &str) -> Option<String> {
    let mut gone = only(text, wanted)?.lines;
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let is_blank = |at: usize| lines.get(at).is_none_or(|line| line.trim().is_empty());
    // One empty line is enough where it stood.
    if is_blank(gone.end) && (gone.start == 0 || is_blank(gone.start - 1)) {
        gone.end = (gone.end + 1).min(lines.len());
    }
    Some([&lines[..gone.start], &lines[gone.end..]].concat().concat())
}

/// `text` with `new` in place of the entry that says `wanted`, with its mark.
pub(crate) fn with(text: &str, wanted: &str, new: &str) -> Option<String> {
    let at = only(text, wanted)?.lines;
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let (first, last) = (lines[at.start], lines[at.end - 1]);
    let start = &first[..indent(first)];
    let mark = mark(first).unwrap_or_default();
    let ending = &last[last.trim_end_matches(['\r', '\n']).len()..];
    let new = format!("{start}{mark}{new}{ending}");
    Some(
        [&lines[..at.start], &[new.as_str()], &lines[at.end..]]
            .concat()
            .concat(),
    )
}

#[cfg(test)]
mod tests;
