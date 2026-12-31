//! Finding the matches of the rules whose secret stands after a `:` or a `=`.
//!
//! These patterns begin with something a regex cannot look for quickly, and reading
//! a long conversation with them took fifty times as long as with all the other rules
//! together. Every match has its separator in it, with the name right before it, so
//! the separators are looked for instead, and the regex reads only the few bytes
//! around one that a match could be at. What it finds there is what it would have found
//! by reading the whole text.

use memchr::memchr2_iter;
use regex::{Captures, Regex};

/// What a rule's match holds around its separator.
#[derive(Clone, Copy, Debug)]
pub(super) enum Around {
    /// The name of a credential, and a quoted value after a `:` or a `=`.
    Quoted,
    /// The name of a credential, and a bare value after this separator.
    Bare(u8),
    /// The name of a credential, and a quote if there is one after a `:` or a `=`.
    Opening,
    /// `authorization`, and a scheme and a token after a `:` or a `=`.
    Authorization,
}

/// How the name of a credential can end: each of the names in `CREDENTIALS` does.
pub(super) const NAMES: [&str; 5] = ["key", "token", "secret", "password", "passwd"];

/// The two characters outside ASCII that a pattern without case takes for a letter
/// in it: the long `s` and the Kelvin sign.
const FOLDED: [char; 2] = ['\u{17f}', '\u{212a}'];

/// More bytes than any of [`NAMES`] takes with the longest characters it can have.
const LONGEST: usize = 24;

/// Call `found` with every match of `regex` in `text`, in order, none in another: those of
/// `regex.captures_iter(text)`.
pub(super) fn matches<'t>(
    regex: &Regex,
    around: Around,
    text: &'t str,
    mut found: impl FnMut(&Captures<'t>),
) {
    let (one, other) = match around {
        Around::Quoted | Around::Opening | Around::Authorization => (b':', b'='),
        Around::Bare(separator) => (separator, separator),
    };
    // Where the last match ended, which the next one does not start before.
    let mut from = 0;
    // Up to where the text was read without finding more.
    let mut read = 0;
    // Where the bare value read last ends.
    let mut value_end = 0;
    for at in memchr2_iter(one, other, text.as_bytes()) {
        if at < from {
            continue;
        }
        let Some(begins) = begins(around, &text[from..at]) else {
            continue;
        };
        let after = at + 1;
        // A value with separators of its own is measured once.
        let within = matches!(around, Around::Bare(_)) && after < value_end;
        let ends = if within {
            value_end
        } else {
            match value_len(around, &text[after..]) {
                Some(length) => after + length,
                None => continue,
            }
        };
        value_end = ends;
        if ends <= read {
            continue;
        }
        // No pattern looks at what comes after its match, so the text can end there.
        read = ends;
        if let Some(captures) = regex.captures_at(&text[..ends], from + begins) {
            from = captures.get(0).map_or(from, |all| all.end());
            read = from;
            found(&captures);
        }
    }
}

/// The first place a match can start whose separator comes right after `before`, or
/// nothing when no name is there.
fn begins(around: Around, before: &str) -> Option<usize> {
    let spaced = before.trim_end();
    let name = spaced.strip_suffix(['"', '\'']).unwrap_or(spaced);
    if let Around::Authorization = around {
        return ends_with(name, "authorization").then(|| name.len() - "authorization".len());
    }
    // A name spelled with one of the folded characters is left to the regex.
    let tail = &name.as_bytes()[name.len().saturating_sub(LONGEST)..];
    if tail.is_ascii() && !NAMES.iter().any(|ending| ends_with(name, ending)) {
        return None;
    }
    let start = name.trim_end_matches(is_name_char).len();
    let quoted = before[..start].ends_with(['"', '\'']);
    Some(start - usize::from(quoted))
}

/// How much of `after`, the text behind a separator, a match can take, or nothing when no
/// value is there.
fn value_len(around: Around, after: &str) -> Option<usize> {
    let value = after.trim_start();
    let skipped = after.len() - value.len();
    let length = match around {
        Around::Quoted => {
            let quote = value.chars().next().filter(|ch| matches!(ch, '"' | '\''))?;
            quoted_len(value, quote)?
        }
        Around::Bare(_) => value
            .find(|ch: char| super::is_named_value_delimiter(ch))
            .unwrap_or(value.len()),
        Around::Opening => {
            return Some(skipped + usize::from(value.starts_with(['"', '\''])));
        }
        Around::Authorization => {
            // A quote and `bearer` at most, so a long word is not read to its end.
            let mut scheme = value.char_indices().take(8);
            let (space, _) = scheme.find(|(_, ch)| ch.is_whitespace())?;
            let token = value[space..].trim_start();
            let length = token
                .find(|ch| !super::is_auth_token_char(ch) && !FOLDED.contains(&ch))
                .unwrap_or(token.len());
            value.len() - token.len() + length
        }
    };
    (length > 0).then_some(skipped + length)
}

/// The length of the quoted string that `value` starts with, its quotes included.
fn quoted_len(value: &str, quote: char) -> Option<usize> {
    let mut chars = value.char_indices().skip(1);
    while let Some((at, ch)) = chars.next() {
        if ch == '\\' {
            // A pattern's `.` is no line break, so an escaped one ends the search.
            chars.next().filter(|&(_, escaped)| escaped != '\n')?;
        } else if ch == quote {
            return Some(at + 1);
        }
    }
    None
}

fn is_name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') || FOLDED.contains(&ch)
}

fn ends_with(text: &str, ending: &str) -> bool {
    text.len()
        .checked_sub(ending.len())
        .and_then(|at| text.as_bytes().get(at..))
        .is_some_and(|tail| tail.eq_ignore_ascii_case(ending.as_bytes()))
}
