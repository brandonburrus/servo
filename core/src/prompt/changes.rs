//! What a system prompt says, part by part, so that a session can keep the prompt it
//! has and tell its model what is no longer as it says.
//!
//! A provider caches a request by its beginning, and Claude's thinking goes back only
//! after the conversation it was made in. A prompt that is written anew loses both, a
//! message at the end of the conversation neither.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use servo_agent_plugin_sdk::PromptPart;

use super::CORE_ENVIRONMENT;
use crate::hash::sha256_hex;

/// The hash of a block whose text is told apart by its entries.
const BY_ENTRIES: &str = "entries";

/// The most characters of a block's first line that stand for it.
const NAME_CHARS: usize = 80;

const OPENING: &str = "Where you work, what you can use here, or what you were told to follow has changed. Where this \
differs from the system prompt or from an earlier message like this one, go by this one.";

/// One part of a rendered prompt, with its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Piece {
    /// The contribution it is in.
    pub(crate) block: String,
    /// What it is, or `None` for the block itself.
    pub(crate) kind: Option<String>,
    /// What tells it from the others of its kind.
    pub(crate) name: String,
    pub(crate) text: String,
    /// Whether the text is a document of its own, not a line of a list.
    pub(crate) document: bool,
    /// Whether it is a block whose entries are pieces too.
    pub(crate) listed: bool,
}

impl Piece {
    /// The block `id`, which is told apart by its entries when it is `listed`.
    pub(crate) fn block(id: &str, text: &str, listed: bool) -> Self {
        let first = text.lines().find(|line| !line.trim().is_empty());
        Self {
            block: id.to_owned(),
            kind: None,
            name: first.unwrap_or_default().chars().take(NAME_CHARS).collect(),
            text: text.to_owned(),
            document: true,
            listed,
        }
    }

    /// The folder to work in, which has a block of its own. It is told apart by its path, so a
    /// move is one folder that came and one that went.
    pub(crate) fn folder(path: &str) -> Self {
        Self {
            block: CORE_ENVIRONMENT.to_owned(),
            kind: Some(PromptPart::FOLDER.to_owned()),
            name: path.to_owned(),
            text: path.to_owned(),
            document: false,
            listed: false,
        }
    }

    pub(crate) fn part(&self) -> PromptPart {
        let hash = match self.listed {
            true => BY_ENTRIES.to_owned(),
            false => sha256_hex(self.text.as_bytes()).as_str()[..16].to_owned(),
        };
        PromptPart::new(
            self.block.clone(),
            self.kind.clone(),
            self.name.clone(),
            Some(hash),
        )
    }
}

/// What the parts of a prompt are told apart by. The name of a block is how it begins,
/// which can change with its text.
type Key<'a> = (&'a str, Option<&'a str>, &'a str);

fn key(part: &PromptPart) -> Key<'_> {
    let name = part.kind.as_ref().map_or("", |_| part.name.as_str());
    (part.block.as_str(), part.kind.as_deref(), name)
}

/// What the model was told last of one part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    New,
    Changed,
}

/// What a model has to be told, and the parts it then knows otherwise than before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Difference {
    pub(crate) text: String,
    pub(crate) parts: Vec<PromptPart>,
}

/// What is different between what the model `known`s, in the order it was told, and
/// what the prompt says `now`. `None` when it knows everything.
pub(crate) fn difference<'a>(
    known: impl IntoIterator<Item = &'a PromptPart>,
    now: &[Piece],
) -> Option<Difference> {
    let mut last: BTreeMap<Key<'a>, &'a PromptPart> = BTreeMap::new();
    for part in known {
        last.insert(key(part), part);
    }
    last.retain(|_, part| part.hash.is_some());

    let mut parts = Vec::new();
    let mut lists: Vec<((Turn, &str), Vec<&str>)> = Vec::new();
    let mut documents = String::new();
    let mut folder = None;
    let mut whole: BTreeSet<&str> = BTreeSet::new();
    let parts_now: Vec<PromptPart> = now.iter().map(Piece::part).collect();
    let standing: BTreeSet<Key<'_>> = parts_now.iter().map(key).collect();
    for (piece, part) in now.iter().zip(&parts_now) {
        let before = last.get(&key(part));
        if before.is_some_and(|before| before.hash == part.hash) {
            continue;
        }
        let turn = before.map_or(Turn::New, |_| Turn::Changed);
        match piece.kind.as_deref() {
            None => {
                whole.insert(&piece.block);
                document(&mut documents, turn, None, &piece.text);
            }
            Some(PromptPart::FOLDER) => folder = Some(piece.name.as_str()),
            // The text of its block, which is told whole, has it.
            Some(_) if whole.contains(piece.block.as_str()) => {}
            Some(kind) if piece.document => {
                document(&mut documents, turn, Some(kind), &piece.text);
            }
            Some(kind) => match lists.iter_mut().find(|(of, _)| *of == (turn, kind)) {
                Some((_, lines)) => lines.push(&piece.text),
                None => lists.push(((turn, kind), vec![&piece.text])),
            },
        }
        parts.push(part.clone());
    }

    let mut gone: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut blocks_gone = Vec::new();
    for (at @ (block, kind, _), part) in &last {
        if standing.contains(at) {
            continue;
        }
        parts.push(PromptPart::new(
            *block,
            part.kind.clone(),
            part.name.clone(),
            None,
        ));
        match kind {
            Some(kind) => gone.entry(kind).or_default().push(&part.name),
            None if part.hash.as_deref() == Some(BY_ENTRIES) => {}
            None => blocks_gone.push(part.name.as_str()),
        }
    }
    if parts.is_empty() {
        return None;
    }

    let mut text = OPENING.to_owned();
    let left = gone.remove(PromptPart::FOLDER).unwrap_or_default();
    if let Some(to) = folder {
        let _ = write!(text, "\n\nYou now work in {to}. Commands start there.");
        for from in left {
            let _ = write!(
                text,
                " You no longer work in {from}: for a path you know below it, use the same path \
                 below {to}."
            );
        }
    }
    for ((turn, kind), lines) in lists {
        let word = match turn {
            Turn::New => "New",
            Turn::Changed => "Changed",
        };
        let _ = write!(
            text,
            "\n\n{word} {}:\n{}",
            counted(kind, lines.len()),
            lines.join("\n")
        );
    }
    for (kind, names) in gone {
        let _ = write!(
            text,
            "\n\nNo longer there, so do not go by what was said of it: {} {}",
            counted(kind, names.len()),
            names.join(", ")
        );
    }
    for name in blocks_gone {
        let _ = write!(
            text,
            "\n\nNo longer applies: the part of the system prompt that begins \"{name}\""
        );
    }
    text.push_str(&documents);
    // Only the scaffold of a block went, which nothing says anything of.
    let says = text.len() > OPENING.len();
    says.then_some(Difference { text, parts })
}

fn document(out: &mut String, turn: Turn, kind: Option<&str>, text: &str) {
    let what = match (turn, kind) {
        (Turn::New, Some(kind)) => format!("New {kind}:"),
        (Turn::New, None) => "New:".to_owned(),
        (Turn::Changed, Some(kind)) => {
            format!("Changed {kind}, in place of the version you were given before:")
        }
        (Turn::Changed, None) => {
            "Changed, in place of the version you were given before:".to_owned()
        }
    };
    let _ = write!(out, "\n\n{what}\n\n{}", text.trim());
}

fn counted(kind: &str, count: usize) -> String {
    match count {
        1 => kind.to_owned(),
        _ => format!("{kind}s"),
    }
}

#[cfg(test)]
mod tests;
