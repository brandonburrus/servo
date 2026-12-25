//! The names a person types in a line: files with `@`, and skills with a `/` after its
//! first word.
//!
//! The session reads them, wherever it runs, and is told where they are: only here is it
//! known what was typed and what was pasted. Nothing a model writes is ever read for
//! names, which is why this is not a hook.

use std::ops::Range;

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

#[cfg(test)]
mod tests;
