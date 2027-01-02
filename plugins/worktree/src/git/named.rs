//! The commits and branches that a text names, for an app that links them.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::{Checkout, Refusal, With, git, guard, run_git_with};

/// A commit that was asked about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    /// As it was asked about.
    pub name: String,
    pub id: String,
    pub title: String,
    pub author: String,
    /// When it was made, in RFC 3339.
    pub at: String,
    /// What it changed, compared with its first parent.
    pub files: u64,
    pub added: u64,
    pub removed: u64,
}

/// A branch that was asked about, here or at `origin`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tip {
    pub name: String,
    /// The first line of its last commit's message.
    pub title: String,
    /// When that was made, in RFC 3339.
    pub at: String,
    /// Whether the checkout is on it.
    pub current: bool,
    pub local: bool,
    pub pushed: bool,
}

/// Whether `name` is written like the hash of a commit, or the start of one.
pub(crate) fn is_hash(name: &str) -> bool {
    let hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    (7..=64).contains(&name.len()) && name.bytes().all(hex)
}

/// Those of `names` that are commits of the repository `dir` is in. No signature is checked,
/// no program of the repository runs, and nothing is fetched.
///
/// # Errors
///
/// `dir` is not in a repository, or git refused.
pub fn commits(dir: &Path, names: &[&str]) -> Result<Vec<Commit>, Refusal> {
    let names: Vec<&str> = names.iter().copied().filter(|name| is_hash(name)).collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mut env = guard::reading();
    env.push(("GIT_NO_LAZY_FETCH".to_owned(), "1".to_owned()));
    let env = guard::borrowed(&env);
    let run = |args: &[&str], stdin: &[u8]| {
        let with = With {
            env: &env,
            stdin,
            ..With::default()
        };
        let (printed, _) = run_git_with(dir, args, with)?.map_err(Refusal::new)?;
        Ok(String::from_utf8_lossy(&printed).into_owned())
    };
    let asked: String = names
        .iter()
        .map(|it| format!("{it}^{{commit}}\n"))
        .collect();
    let said = run(&["cat-file", "--batch-check"], asked.as_bytes())?;
    // One line for each, in the same order. One that several start with has more lines, which
    // begin with the name.
    let ids: HashSet<&str> = said
        .lines()
        .filter_map(|line| line.split_once(" commit "))
        .map(|(id, _)| id)
        .filter(|id| is_hash(id))
        .collect();
    // A branch can be called like a hash, and then it is not one.
    let found: Vec<(&str, &str)> = names
        .iter()
        .filter_map(|name| Some((*name, *ids.iter().find(|id| id.starts_with(name))?)))
        .collect();
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec![
        "-c",
        "log.showRoot=true",
        "log",
        "--no-walk=unsorted",
        "--no-show-signature",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--diff-merges=first-parent",
        "--find-renames",
        "--numstat",
        "--format=%x00%H%x00%an%x00%cI%x00%s%x00",
    ];
    args.extend(found.iter().map(|(_, id)| *id));
    args.push("--");
    let said = run(&args, b"")?;
    let fields: Vec<&str> = said.split('\0').skip(1).collect();
    let known: HashMap<&str, &[&str]> = fields
        .as_chunks::<5>()
        .0
        .iter()
        .map(|all| (all[0], &all[..]))
        .collect();
    let of = |(name, id): &(&str, &str)| {
        let [id, author, at, title, stats] = known.get(id)? else {
            return None;
        };
        let counts = stats.lines().filter_map(|line| {
            let mut parts = line.split('\t');
            let (added, removed, _) = (parts.next()?, parts.next()?, parts.next()?);
            // A file without lines has a dash there.
            let count = |it: &str| it.parse::<u64>().unwrap_or_default();
            Some((count(added), count(removed)))
        });
        let (files, added, removed) =
            counts.fold((0, 0, 0), |sum, it| (sum.0 + 1, sum.1 + it.0, sum.2 + it.1));
        Some(Commit {
            name: (*name).to_owned(),
            id: (*id).to_owned(),
            title: (*title).to_owned(),
            author: (*author).to_owned(),
            at: (*at).to_owned(),
            files,
            added,
            removed,
        })
    };
    Ok(found.iter().filter_map(of).collect())
}

/// Those of `names` that are branches, here or at `origin` as it was last seen. What is here
/// says where the branch stands.
///
/// # Errors
///
/// `checkout` is in no repository any more, or git refused.
pub fn branches(checkout: &Checkout, names: &[&str]) -> Result<Vec<Tip>, Refusal> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let printed = git(
        &checkout.root,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(symref)%00%(committerdate:iso-strict)%00%(contents:subject)",
            "refs/heads",
            "refs/remotes/origin",
        ],
    )?;
    let wanted: HashSet<&str> = names.iter().copied().collect();
    let mut found: HashMap<&str, Tip> = HashMap::new();
    for line in printed.lines() {
        let Some((full, rest)) = line.split_once('\0') else {
            continue;
        };
        let (local, name) = match full.strip_prefix("refs/heads/") {
            Some(name) => (true, name),
            None => (false, full.trim_start_matches("refs/remotes/origin/")),
        };
        let mut rest = rest.splitn(3, '\0');
        let (Some(""), Some(at), Some(title)) = (rest.next(), rest.next(), rest.next()) else {
            continue;
        };
        if !wanted.contains(name) {
            continue;
        }
        // Those that are here come first.
        let tip = found.entry(name).or_insert_with(|| Tip {
            name: name.to_owned(),
            title: title.to_owned(),
            at: at.to_owned(),
            current: local && checkout.branch() == Some(name),
            local,
            pushed: false,
        });
        tip.pushed |= !local;
    }
    Ok(names.iter().filter_map(|name| found.remove(name)).collect())
}

#[cfg(test)]
mod tests;
