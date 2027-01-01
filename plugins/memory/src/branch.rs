//! The branch that a folder is on.

use std::fs;
use std::path::Path;

use servo_agent_plugin_sdk::{is_hidden, resume};

/// The longest name that is kept.
const MAX_BYTES: usize = 200;

/// The branch checked out at `cwd`, without asking git. `None` outside a repository, and on
/// no branch.
pub(crate) fn of(cwd: &Path) -> Option<String> {
    let dot_git = resume::checkout(cwd)?.join(".git");
    let git_dir = match dot_git.is_dir() {
        true => dot_git,
        // A linked worktree has a file that says where its own part of the repository is.
        false => {
            let pointer = fs::read_to_string(&dot_git).ok()?;
            dot_git.with_file_name(pointer.strip_prefix("gitdir:")?.trim())
        }
    };
    let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let branch = head.trim().strip_prefix("ref: refs/heads/")?;
    is_name(branch).then(|| branch.to_owned())
}

/// Whether git would take `branch` as a name. The file can hold anything, and the name is
/// written into a note.
fn is_name(branch: &str) -> bool {
    let bad = |c: char| is_hidden(c) || c.is_whitespace() || "~^:?*[\\".contains(c);
    !branch.is_empty() && branch.len() <= MAX_BYTES && !branch.contains(bad)
}

#[cfg(test)]
mod tests;
