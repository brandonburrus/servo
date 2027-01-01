//! The words of a search, and how they match.

/// How long the text around a match is, in characters.
const AROUND: usize = 160;

/// How much of it comes before the match.
const BEFORE: usize = 40;

/// Every character outside ASCII that matches a plain letter when case is ignored. A line
/// that holds one can match a plain word that its bytes do not hold.
pub(super) const LIKE_ASCII: [char; 19] = [
    'ß', 'İ', 'ŉ', 'ſ', 'ǰ', 'ẖ', 'ẗ', 'ẘ', 'ẙ', 'ẚ', 'ẞ', '\u{212a}', 'ﬀ', 'ﬁ', 'ﬂ', 'ﬃ', 'ﬄ',
    'ﬅ', 'ﬆ',
];

/// What a message has to hold to be found.
#[derive(Clone, Debug)]
pub(super) struct Words {
    /// Each word, or words that stay together, with case and the kind of space gone.
    all: Vec<String>,
    /// How the plain ones are written in a log, in small letters.
    written: Vec<Vec<u8>>,
}

impl Words {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let mut all = Vec::new();
        let mut word = String::new();
        let mut quoted = false;
        let mut chars = text.chars().peekable();
        while let Some(char) = chars.next() {
            match char {
                '\\' if chars.peek() == Some(&'"') => word.extend(chars.next()),
                '"' => {
                    all.push(std::mem::take(&mut word));
                    quoted = !quoted;
                }
                char if char.is_whitespace() && !quoted => all.push(std::mem::take(&mut word)),
                char => word.push(char),
            }
        }
        all.push(word);
        let mut all: Vec<String> = all
            .iter()
            .map(|word| word.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|word| !word.is_empty())
            .map(|word| word.chars().flat_map(folded).collect())
            .collect();
        all.sort();
        all.dedup();
        let written = all
            .iter()
            // Two words can have a line break between them.
            .flat_map(|word| word.split(' '))
            .filter(|part| part.is_ascii())
            .filter_map(|part| {
                let written = serde_json::to_string(part).ok()?;
                let written = written.strip_prefix('"')?.strip_suffix('"')?;
                Some(written.as_bytes().to_vec())
            })
            .collect();
        (!all.is_empty()).then_some(Self { all, written })
    }

    /// Whether an event that is written as `line` can match, going by its bytes.
    pub(super) fn can_be_in(&self, line: &[u8]) -> bool {
        self.written.iter().all(|part| holds(line, part)) || differs(line)
    }

    /// The part of `text`, which is one line, around the first match, if every word is in it.
    pub(super) fn around(&self, text: &str) -> Option<String> {
        self.around_any(std::slice::from_ref(&text))
    }

    /// The same of the first of `texts` that holds a word, if every word is in one of them.
    pub(super) fn around_any(&self, texts: &[impl AsRef<str>]) -> Option<String> {
        let folds: Vec<Folded> = texts
            .iter()
            .map(|text| Folded::new(text.as_ref()))
            .collect();
        let is_in_one = |word: &String| folds.iter().any(|fold| fold.text.contains(word.as_str()));
        if !self.all.iter().all(is_in_one) {
            return None;
        }
        texts.iter().zip(&folds).find_map(|(text, fold)| {
            let at = self.all.iter().filter_map(|word| fold.text.find(word));
            Some(excerpt(text.as_ref(), fold.origin(at.min()?)))
        })
    }
}

/// A text without case, and where each part of it comes from.
struct Folded {
    text: String,
    /// The character that each byte belongs to.
    chars: Vec<u32>,
}

impl Folded {
    fn new(text: &str) -> Self {
        let mut out = Self {
            text: String::with_capacity(text.len()),
            chars: Vec::with_capacity(text.len()),
        };
        for (number, char) in (0..).zip(text.chars()) {
            out.text.extend(folded(char));
            out.chars.resize(out.text.len(), number);
        }
        out
    }

    fn origin(&self, at: usize) -> usize {
        self.chars.get(at).map_or(0, |number| *number as usize)
    }
}

/// `char` as it compares when case is ignored.
///
/// By way of the capital letter, because some small letters have only that in common, such
/// as `ß` and `ss`. The dotless `ı` is a letter of its own, though its capital is `I`.
fn folded(char: char) -> impl Iterator<Item = char> {
    let own = (char == 'ı').then_some(char);
    let folds = char
        .to_lowercase()
        .filter(|small| *small != 'ı')
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase);
    own.into_iter().chain(folds)
}

/// The words of `text` around its character `at`.
fn excerpt(text: &str, at: usize) -> String {
    let total = text.chars().count();
    if total <= AROUND {
        return text.to_owned();
    }
    let mut start = at.saturating_sub(BEFORE).min(total - AROUND);
    let chars: Vec<char> = text.chars().skip(start).take(AROUND).collect();
    let mut shown = chars.as_slice();
    if start > 0
        && let Some(space) = shown[..at - start].iter().position(|char| *char == ' ')
    {
        shown = &shown[space + 1..];
        start += space + 1;
    }
    let ends = start + shown.len() == total;
    let mut out: String = shown.iter().collect();
    if start > 0 {
        out.insert(0, '…');
    }
    if !ends {
        out.truncate(out.trim_end().len());
        out.push('…');
    }
    out
}

/// Whether `part`, which is in small letters, is in `line` in any case.
fn holds(line: &[u8], part: &[u8]) -> bool {
    let Some(first) = part.first() else {
        return true;
    };
    memchr::memchr2_iter(*first, first.to_ascii_uppercase(), line).any(|at| {
        line[at..]
            .get(..part.len())
            .is_some_and(|found| found.eq_ignore_ascii_case(part))
    })
}

/// Whether the text in `line` can match where its bytes do not: it has a character that is
/// like a plain letter, or one that is taken out before the text is compared, or it is a
/// skill, which is found by the `/name` that asked for it.
fn differs(line: &[u8]) -> bool {
    if holds(line, b"\\u00") || holds(line, b"<skill name=") {
        return true;
    }
    if line.is_ascii() {
        return false;
    }
    String::from_utf8_lossy(line)
        .chars()
        .any(|char| LIKE_ASCII.contains(&char) || is_direction(char))
}

/// Whether `display_safe` takes `char` out.
fn is_direction(char: char) -> bool {
    !char.is_ascii()
        && servo_agent_plugin_sdk::display_safe(char.encode_utf8(&mut [0; 4])).is_empty()
}

#[cfg(test)]
mod tests;
