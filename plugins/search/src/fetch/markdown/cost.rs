//! Whether HTML can be parsed at a sensible price.
//!
//! A few megabytes of elements that are never closed keep a parser busy for hours, and a few
//! hundred unclosed `<b>`s are written out again in every paragraph after them, which fills
//! the memory. Real pages come nowhere near either limit.

use std::collections::HashMap;

/// The elements that a parser opens again in each block after them.
const FORMATTING: &[&str] = &[
    "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt", "u",
];
/// The elements that are closed as soon as they are opened, or by the next one like them.
const SHORT: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr", "p", "li", "dt", "dd", "tr", "td", "th", "option", "html", "head", "body",
];
/// The elements whose content is text and not HTML.
const RAW: &[&str] = &["script", "style", "textarea", "title", "noscript", "iframe"];

/// The most open elements that are looked through, summed over all elements that are opened.
const MOST_STEPS: u64 = 200_000_000;
/// The most elements that are made again, counted the same way.
const MOST_AGAIN: u64 = 2_000_000;

/// Whether `html` costs no more to parse than a real page does.
pub(super) fn is_affordable(html: &str) -> bool {
    let bytes = html.as_bytes();
    let mut open: HashMap<String, u64> = HashMap::new();
    let (mut deep, mut formatting) = (0_u64, 0_u64);
    let (mut steps, mut again) = (0_u64, 0_u64);
    let mut at = 0;
    while let Some(start) = find(bytes, at, b"<") {
        at = start + 1;
        let is_end = bytes.get(at) == Some(&b'/');
        let from = at + usize::from(is_end);
        if bytes[at..].starts_with(b"!--") {
            at = comment_end(bytes, at + 3);
            continue;
        }
        if !bytes.get(from).is_some_and(u8::is_ascii_alphabetic) {
            continue;
        }
        let length = bytes[from..]
            .iter()
            .take_while(|&&byte| !byte.is_ascii_whitespace() && byte != b'/' && byte != b'>')
            .count();
        let name = String::from_utf8_lossy(&bytes[from..from + length]).to_ascii_lowercase();
        at = tag_end(bytes, from + length);
        let is_formatting = FORMATTING.contains(&name.as_str());
        if is_end {
            if let Some(count) = open.get_mut(&name).filter(|count| **count > 0) {
                *count -= 1;
                deep -= 1;
                formatting -= u64::from(is_formatting);
            }
            continue;
        }
        steps += deep;
        again += formatting;
        if steps > MOST_STEPS || again > MOST_AGAIN {
            return false;
        }
        let is_foreign = ["svg", "math"]
            .iter()
            .any(|name| open.get(*name).is_some_and(|count| *count > 0));
        if RAW.contains(&name.as_str()) && !is_foreign {
            at = raw_end(bytes, at, name.as_bytes());
        } else if !SHORT.contains(&name.as_str()) {
            *open.entry(name).or_default() += 1;
            deep += 1;
            formatting += u64::from(is_formatting);
        }
    }
    true
}

fn find(bytes: &[u8], from: usize, what: &[u8]) -> Option<usize> {
    let rest = bytes.get(from..)?;
    let found = match what {
        [one] => rest.iter().position(|byte| byte == one),
        _ => rest.windows(what.len()).position(|window| window == what),
    };
    found.map(|index| from + index)
}

/// Where a comment that starts at `from` is over.
fn comment_end(bytes: &[u8], from: usize) -> usize {
    let rest = &bytes[from.min(bytes.len())..];
    if rest.starts_with(b">") {
        return from + 1;
    }
    if rest.starts_with(b"->") {
        return from + 2;
    }
    let mut at = from;
    while let Some(found) = find(bytes, at, b"--") {
        match &bytes[found + 2..] {
            [b'>', ..] => return found + 3,
            [b'!', b'>', ..] => return found + 4,
            _ => at = found + 1,
        }
    }
    bytes.len()
}

/// Where a tag is over whose name ends at `from`. A `>` in a quoted value does not end it.
fn tag_end(bytes: &[u8], from: usize) -> usize {
    let mut quote = None;
    let mut before = b' ';
    for (index, &byte) in bytes.iter().enumerate().skip(from) {
        match quote {
            Some(open) if byte == open => quote = None,
            Some(_) => {}
            None if byte == b'>' => return index + 1,
            None if matches!(byte, b'"' | b'\'') && before == b'=' => quote = Some(byte),
            None => {}
        }
        if !byte.is_ascii_whitespace() {
            before = byte;
        }
    }
    bytes.len()
}

/// Where the text of a raw element ends that starts at `from`.
fn raw_end(bytes: &[u8], from: usize, name: &[u8]) -> usize {
    let mut at = from;
    while let Some(found) = find(bytes, at, b"</") {
        let rest = &bytes[found + 2..];
        if rest.len() >= name.len() && rest[..name.len()].eq_ignore_ascii_case(name) {
            return found;
        }
        at = found + 2;
    }
    bytes.len()
}
