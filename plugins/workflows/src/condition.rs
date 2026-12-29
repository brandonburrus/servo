//! Conditions: one or more comparisons of a result or an input with a value.

use crate::words::{is_heading, is_name};

/// A name for the result of a step, as `Plan.tasks`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    /// The heading of the step.
    pub step: String,
    /// The name of its result.
    pub result: String,
}

impl std::fmt::Display for Reference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.step, self.result)
    }
}

/// Comparisons that all have to hold, or of which one has to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    /// The comparisons, in the order of the file.
    pub terms: Vec<Term>,
    /// Whether all of them have to hold (`and`) and not just one (`or`).
    pub all: bool,
}

/// One comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Term {
    /// How many of the results have to match, when there are many.
    pub many: Option<Many>,
    /// What is compared.
    pub left: Operand,
    /// How.
    pub sign: Sign,
    /// What it is compared with.
    pub right: Operand,
}

/// What stands on one side of a sign.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operand {
    /// The result of a step.
    Result(Reference),
    /// An input of the workflow, or an entry of a `for each`.
    Name(String),
    /// A value that is written out.
    Written(String),
}

/// How many results have to match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Many {
    /// One.
    Any,
    /// Each one that was started.
    All,
    /// None, while each gave a result.
    None,
    /// More than half of all that were started.
    Most,
    /// This many.
    AtLeast(u32),
}

/// A comparison sign.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    /// `=`
    Is,
    /// `!=`
    IsNot,
    /// `<`
    Below,
    /// `<=`
    AtMost,
    /// `>`
    Above,
    /// `>=`
    AtLeast,
}

impl Sign {
    /// Whether it needs an order, which only numbers have.
    pub(crate) fn orders(self) -> bool {
        !matches!(self, Self::Is | Self::IsNot)
    }

    /// The first sign in `text`, with where it begins and ends.
    fn find(text: &str) -> Option<(usize, usize, Self)> {
        let at = text.find(['=', '!', '<', '>'])?;
        let rest = &text[at..];
        let signs = [
            ("!=", Self::IsNot),
            ("<=", Self::AtMost),
            (">=", Self::AtLeast),
            ("=", Self::Is),
            ("<", Self::Below),
            (">", Self::Above),
        ];
        let (written, sign) = signs.into_iter().find(|(sign, _)| rest.starts_with(sign))?;
        Some((at, at + written.len(), sign))
    }
}

impl Many {
    /// The word that `text` begins with, and what follows it.
    fn strip(text: &str) -> Result<(Option<Self>, &str), String> {
        for (word, many) in [
            ("any of ", Self::Any),
            ("all of ", Self::All),
            ("none of ", Self::None),
            ("most of ", Self::Most),
        ] {
            if let Some(rest) = text.strip_prefix(word) {
                return Ok((Some(many), rest.trim()));
            }
        }
        let Some(rest) = text.strip_prefix("at least ") else {
            return Ok((None, text));
        };
        let (count, rest) = rest
            .split_once(" of ")
            .ok_or("`at least` needs a number and `of`, as in `at least 2 of Judge.real = yes`")?;
        match count.trim().parse() {
            Ok(count) if count > 0 => Ok((Some(Self::AtLeast(count)), rest.trim())),
            _ => Err(format!("`at least {count} of` needs a whole number from 1")),
        }
    }
}

impl Condition {
    /// Read a condition as the file writes it.
    ///
    /// # Errors
    ///
    /// Says what is wrong with it, as a phrase.
    pub(crate) fn read(text: &str) -> Result<Self, String> {
        let mut terms = Vec::new();
        let mut joined = None;
        let mut rest = text.trim();
        loop {
            let (term, next) = Term::read(rest)?;
            terms.push(term);
            let Some((all, after)) = next else {
                break;
            };
            if joined.is_some_and(|before| before != all) {
                return Err("one condition can have `and` or `or`, and not both".to_owned());
            }
            joined = Some(all);
            rest = after;
        }
        Ok(Self {
            terms,
            all: joined.unwrap_or(true),
        })
    }

    /// Every result that it reads.
    pub fn results(&self) -> impl Iterator<Item = &Reference> {
        let sides = self.terms.iter().flat_map(|term| [&term.left, &term.right]);
        sides.filter_map(|side| match side {
            Operand::Result(reference) => Some(reference),
            _ => None,
        })
    }
}

/// Whether `and` follows a comparison, or else `or`, and the text behind that word.
type Rest<'a> = Option<(bool, &'a str)>;

impl Term {
    /// The comparison that `text` begins with. After it come whether `and` follows, or else
    /// `or`, and the text behind that word.
    fn read(text: &str) -> Result<(Self, Rest<'_>), String> {
        let (many, text) = Many::strip(text)?;
        let (from, to, sign) = Sign::find(text).ok_or_else(|| {
            format!("`{text}` compares nothing; write it as in `Check.complete = yes`")
        })?;
        let left = match operand(text[..from].trim()) {
            Some(Operand::Written(written)) => {
                return Err(format!(
                    "`{written}` is neither a result, as `Check.complete`, nor an input"
                ));
            }
            Some(left) => left,
            None => return Err(format!("nothing stands before the sign in `{text}`")),
        };
        // A step's name can have the word `and`, so a value ends at one only when another
        // comparison follows it.
        let after = &text[to..];
        let next = [(" and ", true), (" or ", false)]
            .into_iter()
            .filter_map(|(word, all)| Some((after.find(word)?, word.len(), all)))
            .min_by_key(|(at, ..)| *at)
            .filter(|(at, len, _)| Sign::find(&after[at + len..]).is_some());
        let value = next.map_or(after, |(at, ..)| &after[..at]).trim();
        let right = match value.strip_prefix("{{").and_then(|v| v.strip_suffix("}}")) {
            Some(name) if is_name(name.trim()) => Operand::Name(name.trim().to_owned()),
            Some(name) => return Err(format!("`{{{{{name}}}}}` is not an input")),
            None if value.is_empty() => {
                return Err(format!("nothing stands behind the sign in `{text}`"));
            }
            None => Operand::Written(value.to_owned()),
        };
        let term = Self {
            many,
            left,
            sign,
            right,
        };
        Ok((
            term,
            next.map(|(at, len, all)| (all, after[at + len..].trim())),
        ))
    }
}

/// What the left side names. `None` when there is nothing.
fn operand(text: &str) -> Option<Operand> {
    if text.is_empty() {
        return None;
    }
    Some(match text.split_once('.') {
        Some((step, result)) if is_name(result) && is_heading(step) => Operand::Result(Reference {
            step: step.to_owned(),
            result: result.to_owned(),
        }),
        None if is_name(text) => Operand::Name(text.to_owned()),
        _ => Operand::Written(text.to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Condition {
        Condition::read(text).expect(text)
    }

    fn result(step: &str, result: &str) -> Operand {
        Operand::Result(Reference {
            step: step.to_owned(),
            result: result.to_owned(),
        })
    }

    #[test]
    fn a_comparison_has_two_sides_and_a_sign() {
        let condition = read("Judge.score >= {{score}}");
        let term = &condition.terms[0];
        assert_eq!(term.left, result("Judge", "score"));
        assert_eq!(term.sign, Sign::AtLeast);
        assert_eq!(term.right, Operand::Name("score".to_owned()));
        assert_eq!(
            read("depth=deep").terms[0].left,
            Operand::Name("depth".to_owned())
        );
        assert_eq!(read("A.b != go ahead").terms[0].sign, Sign::IsNot);
    }

    #[test]
    fn words_say_how_many_have_to_match() {
        assert_eq!(
            read("most of Judge.real = yes").terms[0].many,
            Some(Many::Most)
        );
        assert_eq!(
            read("at least 2 of Judge.real = yes").terms[0].many,
            Some(Many::AtLeast(2))
        );
        assert_eq!(read("Judge.real = yes").terms[0].many, None);
        assert!(Condition::read("at least 0 of Judge.real = yes").is_err());
        assert!(Condition::read("at least Judge.real = yes").is_err());
    }

    #[test]
    fn several_are_joined_by_one_word() {
        let both = read("Sort.kind = bug and Sort.size = small and x = 1");
        assert_eq!((both.terms.len(), both.all), (3, true));
        let either = read("Sort.kind = bug or any of Test.passed = no");
        assert_eq!((either.terms.len(), either.all), (2, false));
        let mixed = Condition::read("a = 1 and b = 2 or c = 3").expect_err("two words");
        assert!(mixed.contains("not both"), "{mixed}");
    }

    #[test]
    fn a_value_can_have_the_words_that_join() {
        let one = read("Ask.answer = stop and think");
        assert_eq!(
            one.terms[0].right,
            Operand::Written("stop and think".to_owned())
        );
        let two = read("Read and note.done = yes and Sort.kind = bug");
        assert_eq!(two.terms[0].left, result("Read and note", "done"));
        assert_eq!(two.terms.len(), 2);
    }

    #[test]
    fn what_compares_nothing_is_refused() {
        for (text, why) in [
            ("Check.complete", "compares nothing"),
            ("= yes", "nothing stands before"),
            ("Check.complete =", "nothing stands behind"),
            ("Check = yes", "neither a result"),
            ("a = {{B.c}}", "is not an input"),
        ] {
            let error = Condition::read(text).expect_err(text);
            assert!(error.contains(why), "{text}: {error}");
        }
    }
}
