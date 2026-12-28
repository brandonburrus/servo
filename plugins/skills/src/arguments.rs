//! The places in a text of an Agent Plugin that take what the person typed after its name.
//!
//! They are those of Claude Code: `$ARGUMENTS` for all of it, `$ARGUMENTS[0]` for the first
//! word, and `$1`. That one is the first word too, as it is in most commands, unless the text
//! also has `$0`, which is how the newer way of counting from zero shows.

/// `text` with `args` in every place that takes them, or after it when no place does.
///
/// A place whose word was not typed stays as it is written, and so does one with a backslash
/// before it, without the backslash. What is put in is never read for places of its own.
pub(crate) fn filled_in(text: &str, args: &str) -> String {
    let args = args.trim();
    let words = words(args);
    let first = usize::from(!places(text).any(|place| place.which == Which::Number(0)));
    let mut out = String::with_capacity(text.len() + args.len());
    let mut taken = false;
    let mut at = 0;
    for place in places(text) {
        let value = match place.which {
            Which::All => Some(args),
            Which::Index(index) => words.get(index).map(String::as_str),
            Which::Number(number) => number
                .checked_sub(first)
                .and_then(|index| words.get(index))
                .map(String::as_str),
        };
        if place.escaped {
            out.push_str(&text[at..place.from - 1]);
            out.push_str(&text[place.from..place.to]);
        } else if let Some(value) = value {
            out.push_str(&text[at..place.from]);
            out.push_str(value);
            taken = true;
        } else {
            out.push_str(&text[at..place.to]);
        }
        at = place.to;
    }
    out.push_str(&text[at..]);
    if !taken && !args.is_empty() {
        out.truncate(out.trim_end().len());
        out.push_str("\n\nARGUMENTS: ");
        out.push_str(args);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    All,
    Index(usize),
    Number(usize),
}

struct Place {
    which: Which,
    from: usize,
    to: usize,
    escaped: bool,
}

/// The places in `text`, in order.
fn places(text: &str) -> impl Iterator<Item = Place> + '_ {
    text.match_indices('$').filter_map(|(from, _)| {
        let rest = &text[from + 1..];
        let (which, length) = match rest.strip_prefix("ARGUMENTS") {
            Some(after) => match index(after) {
                Some((index, length)) => (Which::Index(index), "ARGUMENTS".len() + length),
                None => (Which::All, "ARGUMENTS".len()),
            },
            None => {
                let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                (Which::Number(rest[..digits].parse().ok()?), digits)
            }
        };
        let before = &text.as_bytes()[..from];
        let slashes = before
            .iter()
            .rev()
            .take_while(|byte| **byte == b'\\')
            .count();
        Some(Place {
            which,
            from,
            to: from + 1 + length,
            escaped: slashes == 1,
        })
    })
}

/// `[3]` at the start of `text`, and how long it is.
fn index(text: &str) -> Option<(usize, usize)> {
    let inner = text.strip_prefix('[')?;
    let end = inner.find(']')?;
    Some((inner[..end].parse().ok()?, end + 2))
}

/// `args` cut at its spaces, except within quotes.
fn words(args: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in args.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            None if (c == '"' || c == '\'') && word.is_none() => {
                quote = Some(c);
                word = Some(String::new());
            }
            None if c.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

#[cfg(test)]
mod tests {
    use super::filled_in;

    #[test]
    fn what_was_typed_goes_where_the_text_wants_it() {
        for (text, args, expected) in [
            ("Fix $ARGUMENTS now", " a b ", "Fix a b now"),
            ("$1 then $2", "'a b' c", "a b then c"),
            ("$0 then $1", "a b", "a then b"),
            ("$ARGUMENTS[1] $ARGUMENTS[0]", "a b", "b a"),
            ("$1 and $2", "a", "a and $2"),
            ("costs \\$1, not $1", "a", "costs $1, not a"),
            ("a\\\\$1", "b", "a\\\\b"),
            ("$1 $2", "$2 b", "$2 b"),
            ("Go", "a b", "Go\n\nARGUMENTS: a b"),
            ("Go $3\n", "a", "Go $3\n\nARGUMENTS: a"),
            ("Go", "", "Go"),
            ("on $ARGUMENTS.", "", "on ."),
            ("$HOME $ $ARGUMENTS[x]", "a", "$HOME $ a[x]"),
            ("$1|$2|$3", "it's \"b c\" d", "it's|b c|d"),
            ("$99999999999999999999", "", "$99999999999999999999"),
        ] {
            assert_eq!(filled_in(text, args), expected, "{text} with {args}");
        }
    }
}
