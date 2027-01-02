//! The commits and branches that a text names, for an app that links them.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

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
    /// What it changed, compared with its first parent. Missing when git could not say that
    /// soon, such as in a clone without the files of old commits.
    pub changed: Option<Changed>,
}

/// How much a commit changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    pub files: u64,
    pub added: u64,
    pub removed: u64,
}

/// How long git may count what the commits changed.
const COUNTING: Duration = Duration::from_secs(5);
/// What `git log` always gets here. No program of the repository runs, and no file that its
/// config names is read: `diff.orderFile` and `mailmap.file` can be endless ones.
const LOG: [&str; 9] = [
    "-c",
    "log.showRoot=true",
    "log",
    "--no-walk=unsorted",
    "--no-show-signature",
    "--no-mailmap",
    "--no-color",
    "-O/dev/null",
    "--no-notes",
];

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
    let run = |args: &[&str], stdin: &[u8], limit: Option<Duration>| {
        let with = With {
            env: &env,
            stdin,
            limit,
            ..With::default()
        };
        let (printed, _) = run_git_with(dir, args, with)?.map_err(Refusal::new)?;
        Ok(String::from_utf8_lossy(&printed).into_owned())
    };
    let asked: String = names
        .iter()
        .map(|it| format!("{it}^{{commit}}\n"))
        .collect();
    let said = run(&["cat-file", "--batch-check"], asked.as_bytes(), None)?;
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
    let ids = || found.iter().map(|(_, id)| *id).chain(["--"]);
    let mut args = LOG.to_vec();
    args.extend(["--no-patch", "--format=%H%x00%an%x00%cI%x00%s"]);
    args.extend(ids());
    let said = run(&args, b"", None)?;
    let known: HashMap<&str, Vec<&str>> = said
        .lines()
        .filter_map(|line| line.split_once('\0'))
        .map(|(id, rest)| (id, rest.splitn(3, '\0').collect()))
        .collect();
    let mut args = LOG.to_vec();
    args.extend([
        "--no-ext-diff",
        "--no-textconv",
        "--diff-merges=first-parent",
        "--find-renames",
        "--numstat",
        "--format=%x00%H%x00",
    ]);
    args.extend(ids());
    // What a commit is called matters more than how much it changed.
    let counted = run(&args, b"", Some(COUNTING)).unwrap_or_default();
    let fields: Vec<&str> = counted.split('\0').skip(1).collect();
    let counts: HashMap<&str, Changed> = fields
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[id, stats]| (*id, changed(stats)))
        .collect();
    let of = |(name, id): &(&str, &str)| {
        let [author, at, title] = known.get(id)?[..] else {
            return None;
        };
        Some(Commit {
            name: (*name).to_owned(),
            id: (*id).to_owned(),
            title: title.to_owned(),
            author: author.to_owned(),
            at: at.to_owned(),
            changed: counts.get(id).copied(),
        })
    };
    Ok(found.iter().filter_map(of).collect())
}

/// The sums of what `--numstat` printed for one commit.
fn changed(stats: &str) -> Changed {
    let lines = stats.lines().filter_map(|line| {
        let mut parts = line.split('\t');
        let (added, removed, _) = (parts.next()?, parts.next()?, parts.next()?);
        // A file without lines has a dash there.
        let count = |it: &str| it.parse::<u64>().unwrap_or_default();
        Some((count(added), count(removed)))
    });
    lines.fold(Changed::default(), |sum, (added, removed)| Changed {
        files: sum.files + 1,
        added: sum.added + added,
        removed: sum.removed + removed,
    })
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
