//! What a `memory` line asks for.

use crate::note::{ABOUT_CHARS, NAME_CHARS, is_name};
use crate::store::Scope;

const EVERYWHERE: &str = "--everywhere";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Save {
        name: String,
        about: String,
        everywhere: bool,
    },
    Show {
        names: Vec<String>,
        scope: Option<Scope>,
    },
    Search(String),
    List,
    Remove {
        name: String,
        scope: Option<Scope>,
    },
}

impl Request {
    /// Whether it names the notes of every project.
    pub(crate) fn is_everywhere(&self) -> bool {
        match self {
            Self::Save { everywhere, .. } => *everywhere,
            Self::Show { scope, .. } | Self::Remove { scope, .. } => {
                *scope == Some(Scope::Everywhere)
            }
            Self::Search(_) | Self::List => false,
        }
    }
}

/// A line that cannot be read: what is wrong with it.
type Usage = String;

pub(crate) fn name(word: &str) -> Result<String, Usage> {
    match is_name(word) {
        true => Ok(word.to_owned()),
        false => Err(format!(
            "a name is 1 to {NAME_CHARS} lower-case letters, digits, and dashes, and does not \
             start with a dash"
        )),
    }
}

pub(crate) fn read(argv: &[String]) -> Result<Request, Usage> {
    let Some((verb, rest)) = argv.split_first() else {
        return Err("say save, show, search, list, or rm".to_owned());
    };
    let (mut words, mut everywhere, mut plain) = (Vec::new(), false, false);
    for word in rest {
        match word.as_str() {
            "--" if !plain => plain = true,
            EVERYWHERE if !plain => everywhere = true,
            flag if !plain && flag.starts_with("--") => {
                return Err(format!("memory {verb} has no {flag}"));
            }
            _ => words.push(word.as_str()),
        }
    }
    let scope = everywhere.then_some(Scope::Everywhere);
    if everywhere && matches!(verb.as_str(), "search" | "list") {
        return Err(format!("memory {verb} has no {EVERYWHERE}"));
    }
    match (verb.as_str(), words.as_slice()) {
        ("save", [word, about]) => Ok(Request::Save {
            name: name(word)?,
            about: about_line(about)?,
            everywhere,
        }),
        ("save", _) => {
            Err("memory save takes a name and one line in quotes that says the fact".to_owned())
        }
        ("show", []) => Err("memory show needs the name of a note".to_owned()),
        ("show", words) => Ok(Request::Show {
            names: words
                .iter()
                .map(|word| name(word))
                .collect::<Result<_, _>>()?,
            scope,
        }),
        ("search", []) => Err("memory search needs text to look for".to_owned()),
        ("search", words) => Ok(Request::Search(words.join(" "))),
        ("list", []) => Ok(Request::List),
        ("list", _) => Err("memory list takes nothing more".to_owned()),
        ("rm", [word]) => Ok(Request::Remove {
            name: name(word)?,
            scope,
        }),
        ("rm", _) => Err("memory rm takes the name of one note".to_owned()),
        (other, _) => Err(format!("{other} is not a memory command")),
    }
}

/// The line that says the fact, when `text` can be one.
pub(crate) fn about_line(text: &str) -> Result<String, Usage> {
    let text = text.trim();
    if text.is_empty() {
        return Err("the line that says the fact is empty".to_owned());
    }
    if text.contains(['\n', '\r']) {
        return Err(
            "the line that says the fact has to be one line; details go in a here-document"
                .to_owned(),
        );
    }
    let length = text.chars().count();
    if length > ABOUT_CHARS {
        return Err(format!(
            "the line that says the fact has {length} characters, and {ABOUT_CHARS} is the most"
        ));
    }
    Ok(text.to_owned())
}
