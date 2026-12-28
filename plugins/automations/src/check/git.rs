//! New commits on a branch.

use std::path::Path;
use std::process::{Command, Stdio};

use jiff::Timestamp;
use serde_json::Value;
use servo_agent_sdk::RunItem;

use super::{Found, Known, Place, Source, listed, many, only};

const EXAMPLE: &str = "`git: { branch: main }`";

/// How far back the moves of a branch are read.
const MOVES: &str = "--max-count=500";

/// Settings of a repository that would have `git` run a program of its choice.
const TAME: [&str; 6] = [
    "--no-pager",
    "--no-optional-locks",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "log.showSignature=false",
];

pub(super) fn read(value: Value) -> Result<Source, String> {
    let branch = only(value, "branch", EXAMPLE).map_err(|why| format!("on: git: {why}"))?;
    let Value::String(branch) = branch else {
        return Err(format!("on: git: branch is {branch}, and must be text"));
    };
    let bad = |c: char| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c);
    if branch.is_empty() || branch.starts_with('-') || branch.contains("..") || branch.contains(bad)
    {
        return Err(format!(
            "on: git: branch is \"{branch}\", which names no branch"
        ));
    }
    Ok(Source::Git { branch })
}

pub(super) fn ask(
    place: &Place<'_>,
    branch: &str,
    before: Option<&Known>,
) -> Result<Found, String> {
    let name = format!("refs/heads/{branch}");
    let tip = git(place.cwd, &["rev-parse", "--verify", "--quiet", &name]);
    let tip = tip?.ok_or_else(|| {
        let cwd = place.cwd.display();
        format!("{cwd} is no repository with a branch {branch}")
    })?;
    let tip = tip.trim().to_owned();
    let mut found = Found::nothing(Known::Git(tip.clone()));
    let old = match before {
        Some(Known::Git(old)) if *old != tip => old,
        _ => return Ok(found),
    };

    let mut commits = Vec::new();
    let mut ours = 0;
    let mut from = old.clone();
    for (to, at) in moves(place, &name, old, &tip)? {
        let new = commits_between(place.cwd, &from, &to)?;
        match place.is_ours(at) {
            true => ours += new.len(),
            false => commits.extend(new),
        }
        from = to;
    }
    if ours > 0 {
        let ours = many(ours, "commit", "commits");
        found.passed.push(format!(
            "{ours} on {branch} came while an automation worked there"
        ));
    }
    let title = match commits.as_slice() {
        [] => return Ok(found),
        [one] => format!("New commit on {branch}: {}", one.subject),
        all => format!("{} new commits on {branch}", all.len()),
    };
    let lines: Vec<_> = commits.iter().map(|commit| commit.line.clone()).collect();
    found
        .items
        .push(RunItem::new(tip, title).with_text(listed(&lines)));
    Ok(found)
}

/// Each place that the branch `name` was moved to since it was at `old`, with when, the first
/// one first. The last is `tip`.
fn moves(
    place: &Place<'_>,
    name: &str,
    old: &str,
    tip: &str,
) -> Result<Vec<(String, Timestamp)>, String> {
    let args = [
        "log",
        "--walk-reflogs",
        "--date=unix",
        "--format=%H %gd",
        MOVES,
        name,
        "--",
    ];
    let log = git(place.cwd, &args)?.unwrap_or_default();
    let mut moves = Vec::new();
    for line in log.lines() {
        let Some((to, at)) = line.split_once(' ') else {
            continue;
        };
        if to == old {
            moves.reverse();
            return Ok(moves);
        }
        let at = at
            .rsplit_once("@{")
            .and_then(|(_, at)| at.strip_suffix('}'));
        let at = at.and_then(|at| at.parse().ok());
        let at = at.and_then(|at| Timestamp::from_second(at).ok());
        moves.push((to.to_owned(), at.unwrap_or(place.now)));
    }
    // A repository can keep no such log, or was made anew. Then it is one move, just now.
    Ok(vec![(tip.to_owned(), place.now)])
}

struct Commit {
    subject: String,
    line: String,
}

/// The commits that `to` has and `from` has not, the oldest first.
fn commits_between(cwd: &Path, from: &str, to: &str) -> Result<Vec<Commit>, String> {
    let (not, format) = (format!("^{from}"), "--format=%h%x09%an%x09%s");
    let args = ["log", "--reverse", format, MOVES, to, &not, "--"];
    // `from` can be gone, once nothing leads to it. Then all that is known is the new one.
    let log = match git(cwd, &args)? {
        Some(log) => log,
        None => git(cwd, &["log", format, "--max-count=1", to, "--"])?.unwrap_or_default(),
    };
    let commits = log.lines().filter_map(|line| {
        let mut parts = line.splitn(3, '\t');
        let (hash, author, subject) = (parts.next()?, parts.next()?, parts.next()?);
        Some(Commit {
            subject: subject.to_owned(),
            line: format!("{hash} {author}: {subject}"),
        })
    });
    Ok(commits.collect())
}

/// What `git` prints, or `None` when it says no.
fn git(cwd: &Path, args: &[&str]) -> Result<Option<String>, String> {
    let asked = Command::new("git")
        .args(TAME)
        .args(args)
        .current_dir(cwd)
        .env("GIT_NO_LAZY_FETCH", "1")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("git could not be run in {}: {error}", cwd.display()))?;
    let text = String::from_utf8_lossy(&asked.stdout).into_owned();
    Ok(asked.status.success().then_some(text))
}
