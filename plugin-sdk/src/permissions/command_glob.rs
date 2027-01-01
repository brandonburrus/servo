//! Matching a command against a glob such as `git push`.

use std::fmt;

use super::{NAMES_IGNORE_CASE, folded_case};
use crate::{Error, Result};

/// Stands between two words. A pattern's space matches only this.
const BREAK: char = '\u{E000}';
/// Stands for a space inside one word, so `./x "git push"` is not two words.
const INNER_SPACE: char = '\u{E001}';
/// Stands for a word that is only known when the line runs. No pattern can hold
/// it, so only `*` matches it.
const UNKNOWN: char = '\u{E002}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    Char(char),
    /// Any run of characters, breaks between words included.
    Any,
}

/// A glob that names a command. Anything may follow it, and `*` matches any
/// characters: `git push` covers `git push origin main` and not `git pushy`.
///
/// The command's name is compared by its last path part, so `git` covers
/// `/usr/bin/git`, unless the glob writes a path itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandGlob {
    text: String,
    tokens: Vec<Token>,
    /// The first word holds a `/`, so the name is compared as it was written.
    names_path: bool,
}

impl CommandGlob {
    /// Read a glob. It must hold something, on one line.
    pub fn parse(text: &str) -> Result<Self> {
        if text.chars().any(|c| c.is_control() || is_marker(c)) {
            return Err(Error::Invalid(
                "a command glob is one line of plain text".to_owned(),
            ));
        }
        let words: Vec<&str> = text.split_whitespace().collect();
        let Some(first) = words.first() else {
            return Err(Error::Invalid("a command glob cannot be empty".to_owned()));
        };
        let names_path = first.contains('/');
        let mut tokens = Vec::new();
        for (index, word) in words.iter().enumerate() {
            if index > 0 {
                tokens.push(Token::Char(BREAK));
            }
            for character in word.chars() {
                match character {
                    '*' if tokens.last() == Some(&Token::Any) => {}
                    '*' => tokens.push(Token::Any),
                    other if index == 0 => tokens.extend(fold(other).map(Token::Char)),
                    other => tokens.push(Token::Char(other)),
                }
            }
        }
        Ok(Self {
            text: words.join(" "),
            tokens,
            names_path,
        })
    }

    /// The glob, with single spaces between its words.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether the command is certainly one the glob names, which is what
    /// allowing it takes. `None` is a word nobody knows yet: it may turn out to
    /// be any number of words, so only `*`, or the part after the glob, may
    /// stand for it.
    #[must_use]
    pub fn covers(&self, words: &[Option<String>]) -> bool {
        if !matches!(words.first(), Some(Some(_))) {
            return false;
        }
        let line = |unknown| self.line(words, INNER_SPACE, unknown);
        if words.iter().all(Option::is_some) {
            return self.leads(&line(Unknown::Dropped));
        }
        self.leads(&line(Unknown::Dropped)) && self.leads(&line(Unknown::Word))
    }

    /// Whether the command could be one the glob names, which is enough to ask
    /// about it or refuse it.
    #[must_use]
    pub fn touches(&self, words: &[Option<String>]) -> bool {
        match words.first() {
            None => false,
            Some(None) => true,
            Some(Some(_)) if words.iter().all(Option::is_some) => {
                self.leads(&self.line(words, BREAK, Unknown::Dropped))
            }
            Some(Some(_)) => {
                let line = self.line(words, BREAK, Unknown::Anything);
                meets(&self.tokens, &line) || meets(&self.open_ended(), &line)
            }
        }
    }

    /// The command as one run of tokens, its name reduced to what the glob
    /// compares.
    fn line(&self, words: &[Option<String>], inner_space: char, unknown: Unknown) -> Vec<Token> {
        let mut line = Vec::new();
        for (index, word) in words.iter().enumerate() {
            let Some(word) = word else {
                match unknown {
                    Unknown::Dropped => {}
                    Unknown::Word => line.extend([Token::Char(BREAK), Token::Char(UNKNOWN)]),
                    // The break belongs to the run, because no word at all may
                    // come of it.
                    Unknown::Anything if line.last() == Some(&Token::Any) => {}
                    Unknown::Anything => line.push(Token::Any),
                }
                continue;
            };
            if index > 0 {
                line.push(Token::Char(BREAK));
            }
            let shown = if index == 0 && !self.names_path {
                base_name(word)
            } else {
                word
            };
            for character in shown.chars() {
                match character {
                    space if space.is_whitespace() => line.push(Token::Char(inner_space)),
                    marker if is_marker(marker) => {
                        line.push(Token::Char(char::REPLACEMENT_CHARACTER));
                    }
                    other if index == 0 => line.extend(fold(other).map(Token::Char)),
                    other => line.push(Token::Char(other)),
                }
            }
        }
        line
    }

    /// Whether the glob matches `line` whole, or matches the words it starts
    /// with. `line` holds no [`Token::Any`].
    fn leads(&self, line: &[Token]) -> bool {
        fits(&self.tokens, line) || fits(&self.open_ended(), line)
    }

    fn open_ended(&self) -> Vec<Token> {
        let mut tokens = self.tokens.clone();
        tokens.extend([Token::Char(BREAK), Token::Any]);
        tokens
    }
}

impl fmt::Display for CommandGlob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// What stands in for a word nobody knows yet.
#[derive(Clone, Copy)]
enum Unknown {
    /// It came to nothing.
    Dropped,
    /// It came to one word no pattern spells.
    Word,
    /// It could be anything.
    Anything,
}

fn is_marker(character: char) -> bool {
    matches!(character, BREAK | INNER_SPACE | UNKNOWN)
}

/// A character of a command's name, as names are compared.
fn fold(character: char) -> impl Iterator<Item = char> {
    let (folded, kept) = if NAMES_IGNORE_CASE {
        (Some(folded_case(character)), None)
    } else {
        (None, Some(character))
    };
    folded.into_iter().flatten().chain(kept)
}

/// The last part of a command's name, or all of it when there is none.
fn base_name(name: &str) -> &str {
    match name.rsplit('/').next() {
        Some(last) if !last.is_empty() => last,
        _ => name,
    }
}

/// Whether `pattern` matches the whole of `line`, which holds no wildcard.
fn fits(pattern: &[Token], line: &[Token]) -> bool {
    let (mut p, mut l) = (0, 0);
    // Where to go back to when a character does not match: just past the last
    // `*`, taking one more character with it each time.
    let mut retry: Option<(usize, usize)> = None;
    while l < line.len() {
        match pattern.get(p) {
            Some(Token::Any) => {
                retry = Some((p + 1, l));
                p += 1;
            }
            Some(token) if *token == line[l] => {
                p += 1;
                l += 1;
            }
            _ => match retry {
                Some((after, taken)) => {
                    retry = Some((after, taken + 1));
                    p = after;
                    l = taken + 1;
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|token| *token == Token::Any)
}

/// Whether some text matches both, when each may hold wildcards.
fn meets(left: &[Token], right: &[Token]) -> bool {
    // `row[r]` says whether the rest of `left` and `right[r..]` can meet, for
    // the part of `left` already taken from its end.
    let mut row = vec![false; right.len() + 1];
    row[right.len()] = true;
    for r in (0..right.len()).rev() {
        row[r] = right[r] == Token::Any && row[r + 1];
    }
    for token in left.iter().rev() {
        let below = row.clone();
        row[right.len()] = *token == Token::Any && below[right.len()];
        for r in (0..right.len()).rev() {
            row[r] = if *token == Token::Any || right[r] == Token::Any {
                below[r] || row[r + 1]
            } else {
                *token == right[r] && below[r + 1]
            };
        }
    }
    row[0]
}
