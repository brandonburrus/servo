//! Text that stays within its own part of a Markdown page, whatever it says.
//!
//! What a session holds was written by people, models and programs. On a page it must not
//! read as a heading of the page, nor swallow what comes after it.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

/// How often a text is looked through. What one pass escapes can turn what is behind it into
/// something else, which the next pass then sees.
const PASSES: usize = 8;

/// What a page must not hold unescaped where a text goes into a line.
const MARKS: &[char] = &['\\', '`', '*', '_', '[', ']', '<', '>'];

/// `text` as Markdown, without a heading, without HTML, and closed at its end.
pub(super) fn contained(text: &str) -> String {
    let mut text = text.trim_matches(['\n', '\r']).trim_end().to_owned();
    for _ in 0..PASSES {
        let marks = poses(&text);
        if marks.is_empty() {
            return match open_fence(&text) {
                None => text,
                Some(fence) => format!("{text}\n{fence}"),
            };
        }
        for at in marks.into_iter().rev() {
            text.insert(at, '\\');
        }
    }
    fenced(&text, "")
}

/// Where in `text` a backslash keeps it from being more than text, in order.
fn poses(text: &str) -> Vec<usize> {
    let mut marks = Vec::new();
    for (event, range) in Parser::new_ext(text, Options::ENABLE_TABLES).into_offset_iter() {
        let part = &text[range.clone()];
        match event {
            Event::Start(Tag::Heading { .. }) => {
                let hashes = part.len() - part.trim_start_matches('#').len();
                let after = part[hashes..].chars().next();
                if hashes > 0 && after.is_none_or(char::is_whitespace) {
                    marks.push(range.start);
                } else if let Some(at) = part.trim_end().rfind('\n').and_then(|line| {
                    // Its last line is what makes a heading of the ones above it.
                    Some(line + part[line..].find(['=', '-'])?)
                }) {
                    marks.push(range.start + at);
                }
            }
            Event::Html(_) | Event::InlineHtml(_) => {
                let tags = part.match_indices('<').filter(|(at, _)| {
                    let next = part[at + 1..].chars().next();
                    next.is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'))
                });
                marks.extend(tags.map(|(at, _)| range.start + at));
            }
            _ => {}
        }
    }
    marks.sort_unstable();
    marks.dedup();
    marks
}

/// The fence that ends the code `text` leaves open, if it does.
fn open_fence(text: &str) -> Option<String> {
    let probed = format!("{text}\n\n# x");
    let probe = probed.len() - 3;
    let mut fence = None;
    for (event, range) in Parser::new(&probed).into_offset_iter() {
        match event {
            Event::End(TagEnd::Heading(_)) if range.start == probe => return None,
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_))) => {
                let part = probed[range].trim_start();
                let mark = part.chars().next()?;
                fence = Some(part.chars().take_while(|c| *c == mark).collect());
            }
            _ => {}
        }
    }
    fence
}

/// `text` as it is, in a fence that nothing in it closes.
pub(super) fn fenced(text: &str, language: &str) -> String {
    let fence = "`".repeat(ticks_in(text).max(2) + 1);
    let text = text.trim_end_matches('\n');
    format!("{fence}{language}\n{text}\n{fence}")
}

/// `text` within a line, with nothing in it that means anything there.
pub(super) fn inline(text: &str) -> String {
    let mut line = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !line.is_empty() {
            line.push(' ');
        }
        for c in word.chars() {
            if MARKS.contains(&c) {
                line.push('\\');
            }
            line.push(c);
        }
    }
    line
}

/// `text` as code within a line.
pub(super) fn code(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let ticks = "`".repeat(ticks_in(&text) + 1);
    match text.starts_with('`') || text.ends_with('`') {
        true => format!("{ticks} {text} {ticks}"),
        false => format!("{ticks}{text}{ticks}"),
    }
}

/// `text` as a quote.
pub(super) fn quoted(text: &str) -> String {
    let lines = text
        .lines()
        .map(|line| format!("> {line}").trim_end().to_owned());
    lines.collect::<Vec<_>>().join("\n")
}

/// The longest row of backticks in `text`.
fn ticks_in(text: &str) -> usize {
    let runs = text.split(|c| c != '`').map(str::len);
    runs.max().unwrap_or(0)
}

#[cfg(test)]
mod tests;
