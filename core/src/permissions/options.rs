//! Telling a command's options from what follows them.

use super::line::{Text, Word};

/// The options a program takes. One it does not name makes everything after it
/// uncertain, because it may take the next word for its value.
pub(super) struct Grammar {
    /// Letters that take no value.
    pub(super) flags: &'static str,
    /// Letters that take one, attached or as the next word.
    pub(super) valued: &'static str,
    /// Letters that take one only when it is attached.
    pub(super) attached: &'static str,
    /// Long names, with spaces between. One ending in `=` takes a value, one ending
    /// in `==` takes two, and one ending in `?` takes one only when it is attached.
    pub(super) long: &'static str,
    /// It takes a number as an option, as in `head -5`.
    pub(super) digits: bool,
}

impl Grammar {
    pub(super) const NONE: Self = Self {
        flags: "",
        valued: "",
        attached: "",
        long: "",
        digits: false,
    };
}

/// An option that was given, without its dashes.
pub(super) struct Given {
    pub(super) name: String,
    pub(super) value: Option<Word>,
}

pub(super) struct Scanned<'a> {
    pub(super) options: Vec<Given>,
    pub(super) operands: Vec<&'a Word>,
}

impl Scanned<'_> {
    pub(super) fn has(&self, names: &[&str]) -> bool {
        self.options
            .iter()
            .any(|given| names.contains(&given.name.as_str()))
    }
}

/// Read options up to the first operand, and say where that is. `None` when an
/// option is not known, or a word might be one.
pub(super) fn leading(words: &[Word], grammar: &Grammar) -> Option<(Vec<Given>, usize)> {
    let mut options = Vec::new();
    let mut at = 0;
    while at < words.len() {
        match next(words, at, grammar, &mut options)? {
            Step::Operand => return Some((options, at)),
            Step::Ended => return Some((options, at + 1)),
            Step::Options(taken) => at += taken,
        }
    }
    Some((options, words.len()))
}

/// Read options wherever they stand, as most tools do.
pub(super) fn all<'a>(words: &'a [Word], grammar: &Grammar) -> Option<Scanned<'a>> {
    let mut options = Vec::new();
    let mut operands = Vec::new();
    let mut at = 0;
    while at < words.len() {
        match next(words, at, grammar, &mut options)? {
            Step::Operand => {
                operands.push(&words[at]);
                at += 1;
            }
            Step::Ended => {
                operands.extend(&words[at + 1..]);
                break;
            }
            Step::Options(taken) => at += taken,
        }
    }
    Some(Scanned { options, operands })
}

enum Step {
    Operand,
    /// `--` stands here.
    Ended,
    /// An option that takes this many words.
    Options(usize),
}

fn next(words: &[Word], at: usize, grammar: &Grammar, options: &mut Vec<Given>) -> Option<Step> {
    let word = &words[at];
    let (text, whole) = match &word.text {
        Text::Known(text) => (text.as_str(), true),
        // `--include="$x"` is one option whatever `$x` holds.
        Text::One(lead) if lead.starts_with("--") && lead.contains('=') => (lead.as_str(), false),
        // At worst a negative number, which is no option that does anything.
        Text::Number => return Some(Step::Operand),
        _ => return word.is_operand().then_some(Step::Operand),
    };
    if text == "--" {
        return Some(Step::Ended);
    }
    if text == "-" || !text.starts_with('-') {
        return Some(Step::Operand);
    }
    let separate = || words.get(at + 1).filter(|value| value.is_one()).cloned();
    if let Some(long) = text.strip_prefix("--") {
        let (name, attached) = match long.split_once('=') {
            Some((name, value)) => {
                let value = if whole {
                    Text::Known(value.to_owned())
                } else {
                    Text::One(value.to_owned())
                };
                (name, Some(Word::new(value, word.at)))
            }
            None => (long, None),
        };
        let kind = grammar.long.split_whitespace().find_map(|option| {
            option
                .strip_prefix(name)
                .filter(|kind| matches!(*kind, "" | "=" | "?" | "=="))
        })?;
        let (value, taken) = match (kind, attached) {
            ("" | "?", None) => (None, 1),
            ("=" | "?", Some(value)) => (Some(value), 1),
            ("=", None) => (Some(separate()?), 2),
            ("==", None) if words.get(at + 2).is_some_and(Word::is_one) => (Some(separate()?), 3),
            _ => return None,
        };
        options.push(Given {
            name: name.to_owned(),
            value,
        });
        return Some(Step::Options(taken));
    }
    let letters = &text[1..];
    for (index, letter) in letters.char_indices() {
        let rest = &letters[index + letter.len_utf8()..];
        let attached = (!rest.is_empty()).then(|| Word::new(Text::Known(rest.to_owned()), word.at));
        let mut give = |value| {
            options.push(Given {
                name: letter.to_string(),
                value,
            });
        };
        if grammar.flags.contains(letter) {
            give(None);
        } else if grammar.valued.contains(letter) {
            let taken = if attached.is_some() { 1 } else { 2 };
            give(Some(attached.or_else(separate)?));
            return Some(Step::Options(taken));
        } else if grammar.attached.contains(letter) {
            give(attached);
            return Some(Step::Options(1));
        } else if grammar.digits
            && index == 0
            && letters.bytes().all(|digit| digit.is_ascii_digit())
        {
            give(Some(Word::new(Text::Known(letters.to_owned()), word.at)));
            return Some(Step::Options(1));
        } else {
            return None;
        }
    }
    Some(Step::Options(1))
}
