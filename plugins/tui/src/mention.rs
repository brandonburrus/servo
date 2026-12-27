//! The names a person types in a line: agents and files with `@`, and skills with a `/` after its
//! first word.
//!
//! The session reads them, wherever it runs, and is told where they are: only here is it
//! known what was typed and what was pasted. Nothing a model writes is ever read for
//! names, which is why this is not a hook.

use std::collections::BTreeMap;
use std::ops::Range;

use servo_agent_sdk::Input;
use servo_agent_sdk::protocol::connection::DirectInput;

use crate::input::Draft;
use crate::menu::{Candidate, inline_skills};

/// Where the files that `draft` mentions are named, in order.
///
/// A mention is an `@` that begins a word and was typed: an `@` pasted in is part
/// of what someone else wrote, such as an annotation in code, and means nothing here.
pub(crate) fn ranges(draft: &Draft) -> Vec<Range<usize>> {
    let text = draft.text.as_str();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(ch) = text[at..].chars().next() {
        let begins = at == 0
            || text[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        if ch != '@' || !begins || !draft.typed_at(at) {
            at += ch.len_utf8();
            continue;
        }
        let rest = &text[at + 1..];
        // A quoted path holds whitespace, up to the quote that closes it. One that
        // never closes is read as the word it begins, which will not be found.
        if let Some(quoted) = rest.strip_prefix('"')
            && let Some(close) = quoted.find(['"', '\n'])
            && quoted[close..].starts_with('"')
        {
            let end = at + 2 + close + 1;
            found.push(at..end);
            at = end;
            continue;
        }
        let word = rest.split(char::is_whitespace).next().unwrap_or_default();
        let end = at + 1 + word.len();
        if !word.is_empty() {
            found.push(at..end);
        }
        at = end.max(at + 1);
    }
    found
}

/// Where `draft` names what the session is to read for the model, in order: files, and
/// the skills among `candidates`. They are places in the words of the draft, which are what
/// the session is sent.
///
/// A line that opens with a `/` or a `!` mentions no file, as the list offers none for it,
/// and what looks like a skill in a quoted path is part of the path.
pub(crate) fn names(draft: &Draft, candidates: &[Candidate]) -> Vec<Range<usize>> {
    let mut names = match draft.text.starts_with(['/', '!']) {
        true => Vec::new(),
        false => ranges(draft),
    };
    let mut skills = inline_skills(draft, candidates);
    skills.retain(|skill| !names.iter().any(|file| file.contains(&skill.start)));
    names.append(&mut skills);
    names.sort_by_key(|name| name.start);
    let sent = names.iter().map(|name| draft.in_words(name));
    // An `@` right before the label of a file has no name left.
    sent.filter(|name| name.len() > 1).collect()
}

/// Where a line that names agents goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Goes {
    /// To a new agent of this name.
    Starts(String),
    /// To the agent of this name that is at work, by its number.
    Tells { name: String, id: String },
    /// To the session, which gives each agent its part.
    Session,
}

/// Where the agents that `draft` names are in its text, and what they are called, of those in
/// `agents`.
pub(crate) fn agents<'a>(draft: &Draft, agents: &'a [String]) -> Vec<(Range<usize>, &'a str)> {
    let named = ranges(draft).into_iter().filter_map(|range| {
        // The quotes of a path are no part of any agent's name, so one in them is not found.
        let word = draft.text.get(range.start + 1..range.end)?;
        let bare = word.trim_end_matches(TRAILING);
        let found = [word, bare]
            .into_iter()
            .find_map(|word| agents.iter().find(|name| *name == word))?;
        Some((range, found.as_str()))
    });
    match draft.text.starts_with(['/', '!']) {
        true => Vec::new(),
        false => named.collect(),
    }
}

/// The words of `text`, a message that was sent, that name one of `agents`.
pub(crate) fn words_that_name(text: &str, agents: &[&str]) -> Vec<Range<usize>> {
    let sent = Draft {
        text: text.to_owned(),
        ..Draft::default()
    };
    let names: Vec<String> = agents.iter().map(|name| (*name).to_owned()).collect();
    let found = self::agents(&sent, &names).into_iter();
    found.map(|(range, _)| range).collect()
}

/// Where `draft` goes, and whether it says anything to the agent it goes to, when it names
/// any of `known`. `working` has the agents at work, each with the name it was started by.
///
/// The session decides it once more as the line is sent. This is what it will say, as far as
/// anyone knows here.
pub(crate) fn goes(
    draft: &Draft,
    known: &[String],
    working: &BTreeMap<String, String>,
) -> Option<(Goes, bool)> {
    let named = agents(draft, known);
    // The same agent twice is two of them: the words are not all for one.
    let (first, name) = named.first()?;
    let leads = draft.text[..first.start].trim().is_empty();
    if !leads || named.len() > 1 {
        return Some((Goes::Session, true));
    }
    let says = !draft.text[first.end..].trim().is_empty();
    let mut at_work = working.iter().filter(|(_, started)| started == name);
    let goes = match (at_work.next(), at_work.next()) {
        (None, _) => Goes::Starts((*name).to_owned()),
        (Some((id, _)), None) => Goes::Tells {
            name: (*name).to_owned(),
            id: id.clone(),
        },
        _ => Goes::Session,
    };
    Some((goes, says))
}

/// What to ask the session about `input` before it is sent, when an agent may be meant to
/// have it: it starts with a name.
pub(crate) fn for_an_agent(input: &Input) -> Option<DirectInput> {
    let first = input.expand.first()?;
    let (before, rest) = input.text.split_at_checked(first.start)?;
    let leads = before.trim().is_empty() && rest.starts_with('@');
    leads.then(|| {
        DirectInput::new(input.text.clone())
            .with_expand(input.expand.clone())
            .with_files(!input.attachments.is_empty())
    })
}

/// A file that a line names, to be read before the line is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mention {
    /// Where it is in the words of the line, `@` and quotes and all.
    pub(crate) range: Range<usize>,
    /// The paths it may mean, the likeliest first.
    pub(crate) paths: Vec<String>,
    /// Whether the `@` was typed in the field for this line, and did not come back to it.
    pub(crate) typed_here: bool,
}

/// What a sentence puts after a word, which the session takes off the end of a name too.
const TRAILING: &[char] = &['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'', '"'];

/// The files that are named at `expand` in the words of `draft`.
pub(crate) fn mentions(draft: &Draft, expand: &[Range<usize>]) -> Vec<Mention> {
    let words = draft.words();
    let files = ranges(draft).into_iter().filter_map(|range| {
        let in_words = draft.in_words(&range);
        let written = expand
            .contains(&in_words)
            .then(|| words.get(in_words.clone()))??;
        let path = written.strip_prefix('@')?;
        let quoted = path.strip_prefix('"').and_then(|it| it.strip_suffix('"'));
        let paths = match quoted {
            Some(quoted) => vec![quoted.to_owned()],
            None => {
                let bare = path.trim_end_matches(TRAILING);
                let mut paths = vec![path.to_owned()];
                if !bare.is_empty() && bare != path {
                    paths.push(bare.to_owned());
                }
                paths
            }
        };
        Some(Mention {
            range: in_words,
            paths,
            typed_here: draft.typed_here_at(range.start),
        })
    });
    files.collect()
}

#[cfg(test)]
mod tests;
