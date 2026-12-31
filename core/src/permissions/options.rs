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

/// Whether one of the words before a `--` is an option, by its letter or its long name with
/// its dashes. This is for finding what a command could do, and not for allowing it: it
/// takes the letter anywhere in a word, and a long name that is cut short.
pub(super) fn mentions(words: &[Word], letter: char, long: &str) -> bool {
    words
        .iter()
        .filter_map(Word::known)
        .take_while(|word| *word != "--")
        .any(|word| {
            if word.starts_with("--") {
                is_long(word, long)
            } else {
                word.starts_with('-') && word.contains(letter)
            }
        })
}

/// Whether `word` is the option `long`, both with their dashes. Most tools take a long name
/// that is cut short, and a value after `=`.
pub(super) fn is_long(word: &str, long: &str) -> bool {
    let name = word.split_once('=').map_or(word, |(name, _)| name);
    name.len() > 2 && long.starts_with(name)
}

/// An option that was given, without its dashes.
pub(super) struct Given {
    pub(super) name: String,
    pub(super) value: Option<Word>,
    /// The value is a word of its own.
    pub(super) apart: bool,
}

impl Given {
    /// Whether the value could be an option itself, to a program that takes no word of its
    /// own there. A negative number is none.
    pub(super) fn value_reads_as_option(&self) -> bool {
        let Some(value) = self.value.as_ref().filter(|_| self.apart) else {
            return false;
        };
        value.lead().strip_prefix('-').is_some_and(|rest| {
            value.known().is_none() || !rest.bytes().all(|byte| byte.is_ascii_digit())
        })
    }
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
        match next(words, at, grammar, &mut options).ok()? {
            Step::Operand => return Some((options, at)),
            Step::Ended => return Some((options, at + 1)),
            Step::Options(taken) => at += taken,
        }
    }
    Some((options, words.len()))
}

/// Where [`leading`] stops being certain, which is after the last word when one is
/// missing.
pub(super) fn unclear_at(words: &[Word], grammar: &Grammar) -> usize {
    let mut at = 0;
    while at < words.len() {
        match next(words, at, grammar, &mut Vec::new()) {
            Ok(Step::Options(taken)) => at += taken,
            Ok(_) => break,
            Err(unclear) => return unclear,
        }
    }
    at
}

/// Read options wherever they stand, as most tools do.
pub(super) fn all<'a>(words: &'a [Word], grammar: &Grammar) -> Option<Scanned<'a>> {
    let mut options = Vec::new();
    let mut operands = Vec::new();
    let mut at = 0;
    while at < words.len() {
        match next(words, at, grammar, &mut options).ok()? {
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

/// The next step, or the place of the word that leaves it open.
fn next(
    words: &[Word],
    at: usize,
    grammar: &Grammar,
    options: &mut Vec<Given>,
) -> Result<Step, usize> {
    let word = &words[at];
    let (text, whole) = match &word.text {
        Text::Known(text) => (text.as_str(), true),
        // `--include="$x"` is one option whatever `$x` holds.
        Text::One(lead) if lead.starts_with("--") && lead.contains('=') => (lead.as_str(), false),
        // At worst a negative number, which is no option that does anything.
        Text::Number => return Ok(Step::Operand),
        _ if word.is_operand() => return Ok(Step::Operand),
        _ => return Err(at),
    };
    if text == "--" {
        return Ok(Step::Ended);
    }
    if text == "-" || !text.starts_with('-') {
        return Ok(Step::Operand);
    }
    let separate = || {
        let value = words.get(at + 1).filter(|value| value.is_one());
        value.cloned().ok_or(at + 1)
    };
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
        });
        let kind = kind.ok_or(at)?;
        let (value, taken) = match (kind, attached) {
            ("" | "?", None) => (None, 1),
            ("=" | "?", Some(value)) => (Some(value), 1),
            ("=", None) => (Some(separate()?), 2),
            ("==", None) if words.get(at + 2).is_some_and(Word::is_one) => (Some(separate()?), 3),
            ("==", None) => return Err(at + 2),
            _ => return Err(at),
        };
        options.push(Given {
            name: name.to_owned(),
            value,
            apart: taken > 1,
        });
        return Ok(Step::Options(taken));
    }
    let letters = &text[1..];
    for (index, letter) in letters.char_indices() {
        let rest = &letters[index + letter.len_utf8()..];
        let attached = (!rest.is_empty()).then(|| Word::new(Text::Known(rest.to_owned()), word.at));
        let mut give = |value, apart| {
            options.push(Given {
                name: letter.to_string(),
                value,
                apart,
            });
        };
        if grammar.flags.contains(letter) {
            give(None, false);
        } else if grammar.valued.contains(letter) {
            let apart = attached.is_none();
            give(Some(attached.map_or_else(separate, Ok)?), apart);
            return Ok(Step::Options(if apart { 2 } else { 1 }));
        } else if grammar.attached.contains(letter) {
            give(attached, false);
            return Ok(Step::Options(1));
        } else if grammar.digits
            && index == 0
            && letters.bytes().all(|digit| digit.is_ascii_digit())
        {
            give(
                Some(Word::new(Text::Known(letters.to_owned()), word.at)),
                false,
            );
            return Ok(Step::Options(1));
        } else {
            return Err(at);
        }
    }
    Ok(Step::Options(1))
}
