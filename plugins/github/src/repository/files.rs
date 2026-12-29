//! The remote of a repository, read from git's own files.
//!
//! Starting git takes longer than the rest of what a session does to open. This reads only
//! what git writes by itself, and leaves the rest, such as a config that includes another, to
//! git.

use std::fs;
use std::path::{Path, PathBuf};

/// The files do not say it plainly.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Unclear;

/// The address of the remote that the branch of `folder` follows, or else of `origin`.
pub(super) fn remote(folder: &Path) -> Result<Option<String>, Unclear> {
    let Some(git) = folder
        .ancestors()
        .map(|above| above.join(".git"))
        .find(|git| git.exists())
    else {
        // The folder can be a repository without a checkout.
        return if folder.join("HEAD").exists() {
            Err(Unclear)
        } else {
            Ok(None)
        };
    };
    // A linked worktree has its branch to itself and shares the config.
    let own = if git.is_dir() {
        git
    } else {
        let pointer = line_of(&git)?;
        let to = pointer.strip_prefix("gitdir:").ok_or(Unclear)?.trim();
        git.parent().ok_or(Unclear)?.join(to)
    };
    let common = match own.join("commondir") {
        shared if shared.exists() => own.join(line_of(&shared)?),
        _ => own.clone(),
    };
    let mut remotes = Remotes::default();
    remotes.read(&text_of(&common.join("config"))?)?;
    let of_worktree = own.join("config.worktree");
    if remotes.of_worktrees && of_worktree.exists() {
        remotes.read(&text_of(&of_worktree)?)?;
    }
    let head = line_of(&own.join("HEAD"))?;
    let branch = head.strip_prefix("ref: refs/heads/");
    // A branch that follows another one here has `.` for its remote.
    let followed = branch
        .and_then(|branch| last(&remotes.followed, branch))
        .filter(|remote| *remote != ".");
    Ok(last(&remotes.urls, followed.unwrap_or("origin")).map(str::to_owned))
}

fn text_of(path: &Path) -> Result<String, Unclear> {
    fs::read_to_string(path).map_err(|_| Unclear)
}

fn line_of(path: &Path) -> Result<String, Unclear> {
    let text = text_of(path)?;
    Ok(text.trim_end_matches(['\n', '\r']).to_owned())
}

/// The value that counts for `name`, which is the last one.
fn last<'a>(all: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let mut found = all.iter().rev().filter(|(of, _)| of == name);
    found.next().map(|(_, value)| value.as_str())
}

/// What a config says of remotes, each with the name of its section.
#[derive(Debug, Default)]
struct Remotes {
    /// The remote that each branch follows.
    followed: Vec<(String, String)>,
    /// The address of each remote.
    urls: Vec<(String, String)>,
    /// Whether each worktree has a config of its own beside the shared one.
    of_worktrees: bool,
}

impl Remotes {
    /// Add what `config` says, which counts more than what is known already.
    fn read(&mut self, config: &str) -> Result<(), Unclear> {
        let (mut section, mut name) = (String::new(), String::new());
        for line in config.lines().map(str::trim) {
            if line.is_empty() || line.starts_with(['#', ';']) {
                continue;
            }
            // A value that goes on in the next line.
            if line.ends_with('\\') {
                return Err(Unclear);
            }
            if let Some(header) = line.strip_prefix('[') {
                let header = header.strip_suffix(']').ok_or(Unclear)?;
                (section, name) = match header.split_once(' ') {
                    None => (header.to_ascii_lowercase(), String::new()),
                    Some((section, name)) => {
                        let name = name
                            .trim()
                            .strip_prefix('"')
                            .and_then(|name| name.strip_suffix('"'))
                            .filter(|name| !name.contains(['"', '\\']))
                            .ok_or(Unclear)?;
                        (section.to_ascii_lowercase(), name.to_owned())
                    }
                };
                // `[remote.origin]` is an old way to write a name.
                if section.contains(['.', '"', ']']) || section.starts_with("include") {
                    return Err(Unclear);
                }
                continue;
            }
            let (key, value) = line.split_once('=').unwrap_or((line, ""));
            let key = key.trim().to_ascii_lowercase();
            let kept = match (section.as_str(), key.as_str()) {
                ("branch", "remote") => &mut self.followed,
                ("remote", "url") => &mut self.urls,
                ("extensions", "worktreeconfig") => {
                    self.of_worktrees = match value.trim() {
                        "true" => true,
                        "false" => false,
                        _ => return Err(Unclear),
                    };
                    continue;
                }
                // The branch is then somewhere else.
                ("extensions", "refstorage") => return Err(Unclear),
                _ => continue,
            };
            let value = value.trim();
            if value.is_empty() || value.contains(['"', '\\', '#', ';']) {
                return Err(Unclear);
            }
            kept.push((name.clone(), value.to_owned()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
