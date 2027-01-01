//! The names a person types in a line: agents and files with `@`, issues with `#`, other sessions
//! with `&`, and skills with a `/` after its first word.
//!
//! The session reads them, wherever it runs, and is told where they are: only here is it
//! known what was typed and what was pasted. Nothing a model writes is ever read for
//! names, which is why this is not a hook.

use std::ops::Range;

use crate::input::Draft;
use servo_agent_plugin_sdk::NameSign;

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

/// Where `draft` names an issue or a pull request, in order: a `#` that begins a word and was
/// typed, and the whole number after it.
pub(crate) fn numbers(draft: &Draft) -> Vec<Range<usize>> {
    if draft.text.starts_with(['/', '!']) || !draft.text.contains('#') {
        return Vec::new();
    }
    let text = draft.text.as_str();
    let mut files = ranges(draft);
    files.extend(sessions(draft));
    let found = text.match_indices('#').filter_map(|(at, _)| {
        let begins = !text[..at].ends_with(|ch: char| !ch.is_whitespace());
        // One in a quoted path or in a title is part of that.
        let named = begins && draft.typed_at(at) && !files.iter().any(|file| file.contains(&at));
        let end = named.then(|| number_end(text, at))??;
        NameSign::number(&text[at..end]).map(|_| at..end)
    });
    found.collect()
}

/// Where `draft` names another session, in order: an `&` that begins a word and was typed, and
/// the title in quotes or the ID after it.
pub(crate) fn sessions(draft: &Draft) -> Vec<Range<usize>> {
    if draft.text.starts_with(['/', '!']) || !draft.text.contains('&') {
        return Vec::new();
    }
    let text = draft.text.as_str();
    let files = ranges(draft);
    let mut found: Vec<Range<usize>> = Vec::new();
    for (at, _) in text.match_indices('&') {
        let begins = !text[..at].ends_with(|ch: char| !ch.is_whitespace());
        // One in a quoted path or in a title is part of that.
        let inside = |names: &[Range<usize>]| names.iter().any(|name| name.contains(&at));
        if !begins || !draft.typed_at(at) || inside(&found) || inside(&files) {
            continue;
        }
        found.extend(NameSign::session(&text[at..]).map(|length| at..at + length));
    }
    found
}

/// Where the digits after the `#` at `at` end, unless a letter goes on from there.
pub(crate) fn number_end(text: &str, at: usize) -> Option<usize> {
    let digits = text[at + 1..].bytes().take_while(u8::is_ascii_digit);
    let end = at + 1 + digits.count();
    let goes_on = |ch: char| ch.is_alphanumeric() || ch == '_';
    (!text[end..].starts_with(goes_on)).then_some(end)
}

/// Where `draft` names what the session is to read for the model, in order: files, issues,
/// other sessions, and the skills among `candidates`. They are places in the words of the draft, which are what
/// the session is sent.
///
/// A line that opens with a `/` or a `!` mentions no file, as the list offers none for it,
/// and what looks like a skill in a quoted path is part of the path.
pub(crate) fn names(draft: &Draft, candidates: &[Candidate]) -> Vec<Range<usize>> {
    let mut names = match draft.text.starts_with(['/', '!']) {
        true => Vec::new(),
        false => ranges(draft),
    };
    names.append(&mut numbers(draft));
    let mut sessions = sessions(draft);
    // What looks like a name in a title is part of the title.
    names.retain(|name| !sessions.iter().any(|title| title.contains(&name.start)));
    names.append(&mut sessions);
    let mut skills = inline_skills(draft, candidates);
    skills.retain(|skill| !names.iter().any(|file| file.contains(&skill.start)));
    names.append(&mut skills);
    names.sort_by_key(|name| name.start);
    let sent = names.iter().map(|name| draft.in_words(name));
    let words = draft.words();
    // Without the label of a file after it, a number or an ID can go on into the next word.
    let ends = |name: &Range<usize>| match words.as_bytes().get(name.start) {
        Some(b'#') => number_end(&words, name.start) == Some(name.end),
        Some(b'&') => NameSign::session(&words[name.start..]) == Some(name.len()),
        _ => true,
    };
    // An `@` right before the label of a file has no name left.
    sent.filter(|name| name.len() > 1 && ends(name)).collect()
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

/// The words of `text`, a message that was sent, that name a session as one of `names` does.
pub(crate) fn words_that_name_sessions(text: &str, names: &[&str]) -> Vec<Range<usize>> {
    let sent = Draft {
        text: text.to_owned(),
        ..Draft::default()
    };
    let found = sessions(&sent).into_iter();
    found
        .filter(|range| names.contains(&&text[range.clone()]))
        .collect()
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

/// The paths that `mention` may mean, `@` and quotes and all, the likeliest first.
pub(crate) fn paths(mention: &str) -> Vec<&str> {
    let path = mention.strip_prefix('@').unwrap_or(mention);
    let quoted = path.strip_prefix('"').and_then(|it| it.strip_suffix('"'));
    if let Some(quoted) = quoted {
        return vec![quoted];
    }
    let bare = path.trim_end_matches(TRAILING);
    let mut paths = vec![path];
    if !bare.is_empty() && bare != path {
        paths.push(bare);
    }
    paths
}

/// The files that are named at `expand` in the words of `draft`.
pub(crate) fn mentions(draft: &Draft, expand: &[Range<usize>]) -> Vec<Mention> {
    let words = draft.words();
    let files = ranges(draft).into_iter().filter_map(|range| {
        let in_words = draft.in_words(&range);
        let written = expand
            .contains(&in_words)
            .then(|| words.get(in_words.clone()))??;
        Some(Mention {
            range: in_words,
            paths: paths(written).into_iter().map(str::to_owned).collect(),
            typed_here: draft.typed_here_at(range.start),
        })
    });
    files.collect()
}

#[cfg(test)]
mod tests;
