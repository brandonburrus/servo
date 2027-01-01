//! The folders of a project that git ignores as a whole, so that nothing in them shows.

use std::path::{Path, PathBuf};
use std::time::Duration;

use servo_agent_plugin_sdk::{Confinement, RunLimits, SpawnSpec};

use crate::permissions::hardened_git_env;

/// How long git gets.
const PATIENCE: Duration = Duration::from_secs(5);

/// How much of what git prints is read. A folder counts only when all of it was.
const MOST: usize = 4 * 1024 * 1024;

/// Folders with instructions and settings for agents, which stay closed.
const AGENTS_OWN: [&str; 4] = [".servo", ".agents", ".claude", ".cursor"];

/// How far below a folder a repository of its own is looked for.
const LEVELS: usize = 2;

/// The checkout that `cwd` is in.
fn checkout_of(cwd: &Path) -> Option<&Path> {
    cwd.ancestors().find(|dir| dir.join(".git").exists())
}

pub(super) fn is_in_git(cwd: &Path) -> bool {
    checkout_of(cwd).is_some()
}

/// The folders below `cwd` that git ignores as a whole, absolute.
pub(super) async fn folders(confinement: &Confinement, cwd: &Path) -> Vec<PathBuf> {
    let Some(checkout) = checkout_of(cwd).map(Path::to_path_buf) else {
        return Vec::new();
    };
    // `matching` names a folder only when a pattern covers the folder itself. The other
    // modes also name one in which everything happens to be ignored today.
    let args = [
        "status",
        "--porcelain",
        "-z",
        "--ignored=matching",
        "--untracked-files=all",
        "--",
        ".",
    ];
    let spec = SpawnSpec::new("git", cwd)
        .with_args(args.map(str::to_owned).to_vec())
        .with_env(hardened_git_env())
        .with_errors_apart(true);
    let limits = RunLimits::new(PATIENCE, MOST);
    let printed = match confinement.run_to_end(spec, limits).await {
        Ok(ended) if ended.success() && !ended.cut => ended.output,
        _ => return Vec::new(),
    };
    let cwd = cwd.to_path_buf();
    let looking = tokio::task::spawn_blocking(move || {
        let named = named(&String::from_utf8_lossy(&printed), &checkout);
        named.into_iter().filter(|it| can_open(it, &cwd)).collect()
    });
    looking.await.unwrap_or_default()
}

/// The folders on the lines for what is ignored.
fn named(printed: &str, checkout: &Path) -> Vec<PathBuf> {
    printed
        .split_terminator('\0')
        .filter_map(|line| line.strip_prefix("!! ")?.strip_suffix('/'))
        .map(|folder| checkout.join(folder))
        .collect()
}

/// Whether a command may write in `folder` without git showing it.
fn can_open(folder: &Path, cwd: &Path) -> bool {
    let Ok(below) = folder.strip_prefix(cwd) else {
        return false;
    };
    if below.as_os_str().is_empty()
        || below
            .iter()
            .any(|part| AGENTS_OWN.iter().any(|own| part.eq_ignore_ascii_case(own)))
    {
        return false;
    }
    // Neither it nor a folder on the way to it is a link.
    let mut at = cwd.to_path_buf();
    for part in below {
        at.push(part);
        if !at.symlink_metadata().is_ok_and(|it| it.is_dir()) {
            return false;
        }
    }
    !has_repository(folder, LEVELS)
}

fn has_repository(folder: &Path, levels: usize) -> bool {
    if folder.join(".git").symlink_metadata().is_ok() {
        return true;
    }
    if levels == 0 {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(folder) else {
        // One that cannot be looked at can hold one.
        return true;
    };
    entries.flatten().any(|entry| {
        entry.file_type().is_ok_and(|kind| kind.is_dir())
            && has_repository(&entry.path(), levels - 1)
    })
}
