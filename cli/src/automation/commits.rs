//! The commits that a run made: those that the log of its checkout's `HEAD` says were made there.
//!
//! What a session fetched, checked out, or moved to is in the same log, and is somebody
//! else's.

use std::path::Path;
use std::time::{Duration, SystemTime};

use servo_agent_plugin_sdk::RunCommit;
use servo_agent_plugin_sdk::helpers::git::HostGit;
use servo_agent_plugin_sdk::helpers::program::{Limits, Ran};

/// How far back the log is read.
const MOVES: &str = "--max-count=1000";

/// How long git may take for that, and how much it may say.
const TIME: Duration = Duration::from_secs(30);
const LOG_MAX: usize = 4 * 1024 * 1024;

/// A repository keeps whole seconds.
const SECOND: Duration = Duration::from_secs(1);

/// The commits that were made in the checkout `cwd` since `from`, the newest first. There are
/// none in a folder that is no checkout, or is gone.
pub(super) fn since(cwd: &Path, from: SystemTime) -> Vec<RunCommit> {
    let from = from.checked_sub(SECOND).unwrap_or(from);
    let args = [
        "log",
        "--walk-reflogs",
        "--date=unix",
        MOVES,
        "--format=%H%x09%gd%x09%gs",
        "HEAD",
        "--",
    ];
    let limits = Limits::new(TIME).with_stdout(LOG_MAX);
    let log = HostGit::at(cwd).run(args, &[], limits).ok();
    let log = log.filter(Ran::success).map(|log| log.stdout);
    let log = log.unwrap_or_default();
    let log = String::from_utf8_lossy(&log);
    let moves = log.lines().filter_map(|line| {
        let mut parts = line.splitn(3, '\t');
        let (commit, at, how) = (parts.next()?, parts.next()?, parts.next()?);
        let at = at.rsplit_once("@{")?.1.strip_suffix('}')?.parse().ok()?;
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(at);
        (at >= from && is_made(how)).then(|| RunCommit::new(commit, at))
    });
    moves.collect()
}

/// Whether a move of `HEAD` that git describes as `how` left a new commit there.
fn is_made(how: &str) -> bool {
    let Some((what, more)) = how.split_once(':') else {
        return false;
    };
    let (verb, detail) = match what.split_once('(') {
        Some((verb, detail)) => (verb.trim(), detail.trim_end_matches(')')),
        None => (what, ""),
    };
    let verb = verb.split_whitespace().next().unwrap_or_default();
    match verb {
        "commit" | "cherry-pick" | "revert" | "am" => true,
        // As in `merge topic: Merge made by the 'ort' strategy.`, and not `Fast-forward`.
        "merge" | "pull" if detail.is_empty() => more.contains("Merge made by"),
        "rebase" | "pull" => !matches!(detail, "start" | "finish" | "abort" | ""),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
