//! Path expressions as the profile spells them.
//!
//! The sandbox takes far longer over many expressions than over one that says the
//! same. Fifty rules, each with an expression for every folder it starts from,
//! added 49 ms to starting a command in a checkout, and 645 ms in a linked
//! worktree, which writes in nine places. One expression, with what they share
//! written once, adds under 5 ms to either.

use std::collections::{BTreeMap, BTreeSet};

use crate::profile::quote;

/// The longest string the profile reader takes, in bytes. It refuses the whole
/// profile over a longer one.
const LONGEST_STRING: usize = 1023;

/// How many times a choice is split inside another, which is more than a path has
/// folders. Past it the choices are written out, so that a long list of rules
/// cannot exhaust the stack.
const DEEPEST_CHOICE: usize = 600;

/// A filter for every path one of `sources` matches. Each is an anchored
/// expression of a [`PathMatcher`](servo_agent_plugin_sdk::PathMatcher).
///
/// `roots` are expressions for the folders most of them begin with. A glob read
/// against several folders is then written once, after a choice of folders.
pub(super) fn filter<'a>(sources: impl IntoIterator<Item = &'a str>, roots: &[String]) -> String {
    let mut by_rest: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for source in sources {
        let path = source.strip_prefix('^').unwrap_or(source);
        let path = path.strip_suffix('$').unwrap_or(path);
        let shared = roots.iter().filter(|root| path.starts_with(root.as_str()));
        let root = shared.max_by_key(|root| root.len()).map_or("", |root| root);
        by_rest.entry(&path[root.len()..]).or_default().insert(root);
    }
    let mut by_roots: BTreeMap<BTreeSet<&str>, BTreeSet<&str>> = BTreeMap::new();
    for (rest, roots) in by_rest {
        by_roots.entry(roots).or_default().insert(rest);
    }
    let sorted = |choices: BTreeSet<&str>| {
        let choices: Vec<&str> = choices.into_iter().collect();
        either(&choices, DEEPEST_CHOICE)
    };
    let choices: Vec<String> = by_roots
        .into_iter()
        .map(|(roots, rests)| sorted(roots) + &sorted(rests))
        .collect();
    format!("(regex {})", quoted(&format!("^({})$", choices.join("|"))))
}

/// One expression for any of `choices`, with what several begin with said once.
/// They are in order, so those that begin alike are beside each other.
fn either(choices: &[&str], deepest: usize) -> String {
    let mut said = String::new();
    let mut choices = choices.to_vec();
    loop {
        // One of them ends here, so what the others go on with is optional.
        let ends = choices.first().is_some_and(|choice| choice.is_empty());
        let mut alike: Vec<(&str, Vec<&str>)> = Vec::new();
        for choice in choices.iter().filter(|choice| !choice.is_empty()) {
            let (piece, rest) = choice.split_at(piece(choice));
            match alike.last_mut() {
                Some((last, rests)) if *last == piece => rests.push(rest),
                _ => alike.push((piece, vec![rest])),
            }
        }
        if !ends && alike.len() == 1 {
            let (piece, rests) = alike.remove(0);
            said.push_str(piece);
            choices = rests;
            continue;
        }
        let ways: Vec<String> = alike
            .into_iter()
            .flat_map(|(piece, rests)| {
                if deepest == 0 {
                    let written = rests.into_iter().map(|rest| format!("{piece}{rest}"));
                    written.collect()
                } else {
                    vec![format!("{piece}{}", either(&rests, deepest - 1))]
                }
            })
            .collect();
        if !ways.is_empty() {
            let optional = if ends { "?" } else { "" };
            said.push_str(&format!("({}){optional}", ways.join("|")));
        }
        return said;
    }
}

/// The length of the first piece of `expression` that means nothing in halves: a
/// character, a class, or a group, with what repeats it. The expressions of a
/// glob hold no group inside another.
fn piece(expression: &str) -> usize {
    let mut characters = expression.char_indices();
    let first = characters.next().map(|(_, character)| character);
    let end = match first {
        Some('[') => expression.find(']').map(|at| at + 1),
        Some('(') => expression.find(')').map(|at| at + 1),
        Some('\\') => characters.nth(1).map(|(at, _)| at),
        _ => characters.next().map(|(at, _)| at),
    }
    .unwrap_or(expression.len());
    let repeated = expression[end..].starts_with(['*', '?']);
    end + usize::from(repeated)
}

/// The expression for the path a glob names, without what is under it.
pub(super) fn itself(source: &str) -> String {
    source
        .strip_suffix("(/.*)?$")
        .map_or_else(|| source.to_owned(), |path| format!("{path}$"))
}

/// `text` as a profile string, in pieces when it is too long for one.
pub(super) fn quoted(text: &str) -> String {
    if text.len() <= LONGEST_STRING {
        return quote(text);
    }
    let mut pieces = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let (piece, after) = rest.split_at(rest.floor_char_boundary(LONGEST_STRING));
        pieces.push(quote(piece));
        rest = after;
    }
    format!("(string-append {})", pieces.join(" "))
}

#[cfg(test)]
mod tests;
