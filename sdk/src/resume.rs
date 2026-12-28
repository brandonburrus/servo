//! Which stored sessions a resume chooses among, and which of them a person names.
//!
//! `/resume` in the terminal, `servo -r`, and `servo session resume` all read their
//! answer here, so the same words name the same session wherever they are typed.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::{SessionId, SessionMeta};

/// The canonical roots of every checkout of the repository `cwd` is in, its
/// linked worktrees included. Empty outside a repository.
///
/// Read from git's own files, because a frontend links no crate that knows git.
#[must_use]
pub fn checkouts(cwd: &Path) -> Vec<PathBuf> {
    let Some(root) = checkout(cwd) else {
        return Vec::new();
    };
    // A linked worktree's `.git` is a file naming its directory under the shared
    // one, and `commondir` there leads back to what every checkout shares.
    let dot_git = root.join(".git");
    let git_dir = fs::read_to_string(&dot_git)
        .ok()
        .and_then(|text| Some(root.join(text.trim().strip_prefix("gitdir:")?.trim())))
        .unwrap_or(dot_git);
    let common = fs::read_to_string(git_dir.join("commondir"))
        .ok()
        .map_or_else(|| git_dir.clone(), |path| git_dir.join(path.trim()));
    let common = common.canonicalize().unwrap_or(common);

    let mut roots = BTreeSet::from([root]);
    if common.file_name().is_some_and(|name| name == ".git") {
        roots.extend(common.parent().map(Path::to_path_buf));
    }
    let linked = fs::read_dir(common.join("worktrees"))
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let admin = entry.ok()?.path();
            let back = fs::read_to_string(admin.join("gitdir")).ok()?;
            admin.join(back.trim()).parent()?.canonicalize().ok()
        });
    roots.extend(linked);
    roots.into_iter().collect()
}

/// The main checkout of the repository `dir` is in, whichever of its worktrees that is.
/// `None` outside a repository, and for a directory that is gone.
#[must_use]
pub fn main_checkout(dir: &Path) -> Option<PathBuf> {
    // It is the one whose `.git` is the repository itself. A submodule and a bare
    // repository have none, and answer with their own.
    let main = |root: &PathBuf| root.join(".git").is_dir();
    checkouts(dir)
        .into_iter()
        .find(main)
        .or_else(|| checkout(dir))
}

/// The canonical root of the checkout `dir` is in, which its nearest `.git` marks.
/// `None` outside a repository, and for a directory that is gone.
#[must_use]
pub fn checkout(dir: &Path) -> Option<PathBuf> {
    let dir = dir.canonicalize().ok()?;
    let root = dir.ancestors().find(|dir| dir.join(".git").exists())?;
    Some(root.to_path_buf())
}

/// Which of `checkouts` `dir` is in. A submodule or another repository cloned
/// inside a checkout is a checkout of its own, so it is in none of them.
#[must_use]
pub fn checkout_of<'a>(dir: &Path, checkouts: &'a [PathBuf]) -> Option<&'a PathBuf> {
    let own = checkout(dir)?;
    checkouts.iter().find(|root| **root == own)
}

/// What the words after a resume name.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Named<'a> {
    /// Open this id, which the store judges: it may be another directory's.
    Id(&'a str),
    /// Several titles answer, so the person picks among them.
    Several(Vec<&'a SessionMeta>),
    /// No title answers, and the words are not an id.
    Nothing,
}

/// The session `line` names among `sessions`, by id or by the words of its
/// title.
#[must_use]
pub fn named<'a>(sessions: &'a [SessionMeta], line: &'a str) -> Named<'a> {
    // Every id has a digit and is one word, which most titles' words are not.
    let like_an_id =
        line.bytes().all(|b| b.is_ascii_alphanumeric()) && line.bytes().any(|b| b.is_ascii_digit());
    let wanted = line.to_lowercase();
    let mut by_id = sessions
        .iter()
        .filter(|session| like_an_id && starts_with_any_case(&session.id, &wanted));
    match (by_id.next(), by_id.next()) {
        (Some(only), None) => return Named::Id(only.id.as_str()),
        // The store refuses a prefix two sessions share, and says so.
        (Some(_), Some(_)) => return Named::Id(line),
        _ => {}
    }

    let ranked: Vec<(u8, &SessionMeta)> = sessions
        .iter()
        .filter_map(|session| Some((rank(session.title.as_deref()?, &wanted)?, session)))
        .collect();
    let best = ranked.iter().map(|(rank, _)| *rank).min();
    let mut closest = ranked
        .into_iter()
        .filter(|(rank, _)| Some(*rank) == best)
        .map(|(_, session)| session)
        .collect::<Vec<_>>();
    match closest.len() {
        0 if like_an_id => Named::Id(line),
        0 => Named::Nothing,
        1 => Named::Id(closest.remove(0).id.as_str()),
        _ => Named::Several(closest),
    }
}

/// The sessions a half-typed `line` could mean, closest first and otherwise as
/// they were listed, which is newest first.
#[must_use]
pub fn offered<'a>(sessions: &'a [SessionMeta], line: &str) -> Vec<&'a SessionMeta> {
    let wanted = line.trim().to_lowercase();
    let mut ranked: Vec<(u8, &SessionMeta)> = sessions
        .iter()
        .filter_map(|session| {
            if starts_with_any_case(&session.id, &wanted) {
                return Some((0, session));
            }
            Some((rank(session.title.as_deref()?, &wanted)?, session))
        })
        .collect();
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked.into_iter().map(|(_, session)| session).collect()
}

/// Whether `id` starts with the lowercased `wanted`.
fn starts_with_any_case(id: &SessionId, wanted: &str) -> bool {
    id.as_str().to_lowercase().starts_with(wanted)
}

/// How closely `title` answers the lowercased `wanted`, lowest first: it is the
/// title, the title holds it, the title holds each of its words, or each word is
/// some letters, in order and from the first, of one of the title's words.
fn rank(title: &str, wanted: &str) -> Option<u8> {
    let title = title.to_lowercase();
    if title == wanted {
        return Some(0);
    }
    if title.contains(wanted) {
        return Some(1);
    }
    if wanted.split_whitespace().all(|word| title.contains(word)) {
        return Some(2);
    }
    wanted
        .split_whitespace()
        .all(|word| {
            title
                .split(|c: char| !c.is_alphanumeric())
                .any(|held| abbreviates(word, held))
        })
        .then_some(3)
}

/// Whether `short` is `word` with letters left out, keeping its first.
fn abbreviates(short: &str, word: &str) -> bool {
    let mut rest = word.chars();
    let mut wanted = short.chars();
    wanted.next() == rest.next() && wanted.all(|c| rest.any(|held| held == c))
}

#[cfg(test)]
mod tests;
