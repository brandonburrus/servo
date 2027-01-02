//! What a line met that ended without an error, such as `git commit -m x | tail -3; git status`.
//!
//! Nobody is asked to run such a line again, since it may have done all it was for. Most of what
//! it was refused says nothing either: many programs look for a file and go on without it. Only a
//! login, or the repository's own config, is worth a word, and only with an output that says that
//! something failed.

use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{DEFAULT_READ_DENY, Denial, HOME_PROTECTED, SSH_DIR};

/// What programs say of something that they may not do.
const REFUSED: [&str; 8] = [
    "not permitted",
    "ermission denied",
    "ead-only file system",
    "EPERM",
    "EACCES",
    "ould not connect",
    "annot connect",
    "could not write config",
];

/// What they say when an SSH key was needed. `ssh` names a key that it may not read even when an
/// agent then signs with it.
const KEY_NEEDED: [&str; 4] = [
    "ermission denied",
    "failed to write commit object",
    "failed to sign",
    "ould not read from remote repository",
];

/// What of the folders and files that are closed is no login.
const NO_LOGIN: [&str; 3] = ["_history", "_sessions", "~/Library/"];

/// Whether `output` says that the system refused a command something.
pub(crate) fn tells_of_refusal(output: &str) -> bool {
    says(output, &REFUSED)
}

fn says(output: &str, words: &[&str]) -> bool {
    words.iter().any(|word| output.contains(word))
}

/// Those of `denials` that the model is told of, with the user's `home` as `~`.
pub(super) fn worth_a_word(denials: &[Denial], output: &str, home: Option<&Path>) -> Vec<Denial> {
    if !tells_of_refusal(output) {
        return Vec::new();
    }
    let home = home.map(|home| home.canonicalize().unwrap_or_else(|_| home.to_path_buf()));
    denials
        .iter()
        .filter(|denial| matters(denial, output, home.as_deref()))
        .map(|denial| {
            let below = home.as_deref().and_then(|home| {
                let below = Path::new(&denial.target).strip_prefix(home).ok()?;
                Some(format!("~/{}", below.display()))
            });
            let target = below.unwrap_or_else(|| denial.target.clone());
            Denial::new(denial.operation.clone(), target)
        })
        .collect()
}

fn matters(denial: &Denial, output: &str, home: Option<&Path>) -> bool {
    let target = Path::new(&denial.target);
    if denial.operation.starts_with("network-outbound") {
        // A socket, and no host.
        return target.is_absolute();
    }
    let writes = denial.operation.starts_with("file-write");
    if writes && is_repository_config(target) {
        return true;
    }
    let Some(home) = home else {
        return false;
    };
    if target.starts_with(home.join(SSH_DIR)) {
        return says(output, &KEY_NEEDED);
    }
    let keys = HOME_PROTECTED.iter().map(|relative| home.join(relative));
    let logins = DEFAULT_READ_DENY
        .iter()
        .filter(|entry| !says(entry, &NO_LOGIN))
        .filter_map(|entry| Some(home.join(entry.strip_prefix("~/")?)));
    keys.chain(logins)
        .any(|closed: PathBuf| target.starts_with(closed))
}

/// Whether `path` is the config of a repository, or the lock that git writes it through.
fn is_repository_config(path: &Path) -> bool {
    let named = |name: &str| ["config", "config.lock"].contains(&name);
    let in_git = path
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|folder| folder == ".git");
    in_git
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(named)
}

#[cfg(test)]
mod tests;
