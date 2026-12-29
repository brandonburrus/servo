//! Texts with names in `{{...}}` that values take the place of.

use crate::condition::Reference;
use crate::words::{is_heading, is_name};

/// One piece of a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Piece {
    /// Text that stays as it is.
    Text(String),
    /// An input, or an entry of a `for each`.
    Name(String),
    /// A result of a step, or a field of an entry. `all` is every round of a loop so far.
    Result { reference: Reference, all: bool },
}

/// A text, cut at its names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Template {
    pub(crate) pieces: Vec<Piece>,
}

impl Template {
    /// Cut `text` at its names.
    ///
    /// # Errors
    ///
    /// Everything wrong with it, each with how many lines above it the text has.
    pub(crate) fn read(text: &str) -> Result<Self, Vec<(u32, String)>> {
        let (mut pieces, mut wrong) = (Vec::new(), Vec::new());
        let mut from = 0;
        while let Some(at) = text[from..].find("{{").map(|at| from + at) {
            let above = || {
                text[..at]
                    .matches('\n')
                    .count()
                    .try_into()
                    .unwrap_or(u32::MAX)
            };
            let Some(end) = text[at..].find("}}").map(|end| at + end) else {
                wrong.push((above(), "`{{` has no `}}`".to_owned()));
                break;
            };
            if at > from {
                pieces.push(Piece::Text(text[from..at].to_owned()));
            }
            match named(text[at + 2..end].trim()) {
                Some(piece) => pieces.push(piece),
                None => wrong.push((
                    above(),
                    format!(
                        "`{}` names nothing; write an input as `{{{{file}}}}` and a result as \
                         `{{{{Judge.findings}}}}`",
                        &text[at..end + 2]
                    ),
                )),
            }
            from = end + 2;
        }
        if from < text.len() {
            pieces.push(Piece::Text(text[from..].to_owned()));
        }
        if wrong.is_empty() {
            Ok(Self { pieces })
        } else {
            Err(wrong)
        }
    }
}

fn named(text: &str) -> Option<Piece> {
    if is_name(text) {
        return Some(Piece::Name(text.to_owned()));
    }
    let (text, all) = match text.strip_prefix("all ") {
        Some(rest) => (rest.trim(), true),
        None => (text, false),
    };
    let (step, result) = text.split_once('.')?;
    (is_heading(step) && is_name(result)).then(|| Piece::Result {
        reference: Reference {
            step: step.to_owned(),
            result: result.to_owned(),
        },
        all,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_cut_at_its_names() {
        let text = "Fix {{ file }}: {{all Check claims.found}}.";
        let pieces = Template::read(text).expect("a template").pieces;
        assert_eq!(pieces.len(), 5);
        assert_eq!(pieces[1], Piece::Name("file".to_owned()));
        let Piece::Result { reference, all } = &pieces[3] else {
            panic!("a result");
        };
        assert_eq!((reference.step.as_str(), *all), ("Check claims", true));
        assert_eq!(pieces[4], Piece::Text(".".to_owned()));
    }

    #[test]
    fn every_wrong_name_is_told_with_its_line() {
        let wrong = Template::read("a {{}}\nb {{A.b.c}}\nc {{open").expect_err("three");
        assert_eq!(
            wrong.iter().map(|(line, _)| *line).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert!(wrong[1].1.contains("`{{A.b.c}}` names nothing"));
        assert!(wrong[2].1.contains("has no `}}`"));
    }

    #[test]
    fn a_text_without_names_is_one_piece() {
        assert_eq!(Template::read("").expect("empty").pieces, []);
        assert_eq!(Template::read("a } b").expect("plain").pieces.len(), 1);
    }
}
