//! Which repository a project's numbers are of.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tokio::sync::OnceCell;

mod files;

/// The host whose repositories need no check that it is one of GitHub's.
pub(crate) const GITHUB: &str = "github.com";

/// How long git may take to read a setting.
const ASKING: Duration = Duration::from_secs(5);

/// The longest name a host can have.
const HOST_MAX: usize = 253;

/// One repository of a GitHub host. Its parts hold nothing but letters, digits, and `.`, `_`,
/// and `-`, so they can be put in a path as they are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Repository {
    pub(crate) host: String,
    pub(crate) owner: String,
    pub(crate) name: String,
}

impl Repository {
    /// Whether Servo's own sign-in can be for it.
    pub(crate) fn is_on_github(&self) -> bool {
        self.host == GITHUB
    }

    /// `owner/name` on github.com.
    pub(crate) fn on_github(named: &str) -> Option<Self> {
        Self::at(GITHUB, named)
    }

    fn at(host: &str, path: &str) -> Option<Self> {
        let (owner, name) = path.split_once('/')?;
        let is_host = host.len() <= HOST_MAX
            && !host.starts_with('-')
            && !host.ends_with('-')
            && host.split('.').all(|label| {
                let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
                !label.is_empty() && label.bytes().all(plain)
            });
        (is_host && is_segment(owner) && is_segment(name)).then(|| Self {
            host: host.to_ascii_lowercase(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    /// The repository that the address of a remote names, in one of the forms that GitHub
    /// gives out. One that holds a user's name or password over `https` is not read.
    pub(crate) fn of_remote(url: &str) -> Option<Self> {
        let (host, path) = if let Some(rest) = url.strip_prefix("https://") {
            rest.split_once('/')?
        } else if let Some(rest) = url.strip_prefix("ssh://git@") {
            rest.split_once('/')?
        } else {
            url.strip_prefix("git@")?.split_once(':')?
        };
        Self::at(host, path.strip_suffix(".git").unwrap_or(path))
    }
}

/// Whether `part` can be the owner or the name of a repository.
fn is_segment(part: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-');
    !part.is_empty() && !matches!(part, "." | "..") && part.bytes().all(plain)
}

/// Finds the repository of a project, once.
#[derive(Debug)]
pub(crate) struct Finder {
    folder: PathBuf,
    /// The one its config names.
    named: Option<Repository>,
    found: OnceCell<Option<Repository>>,
}

impl Finder {
    /// For the project that `folder` is in, which has to be one the owner trusts.
    pub(crate) fn new(folder: &Path, named: Option<Repository>) -> Self {
        Self {
            folder: folder.to_owned(),
            named,
            found: OnceCell::new(),
        }
    }

    /// The repository, if the project names one on what may be a GitHub host. It reads only
    /// what is on this computer.
    pub(crate) async fn repository(&self) -> Option<&Repository> {
        let found = self.found.get_or_init(|| async {
            match &self.named {
                Some(named) => Some(named.clone()),
                None => self.of_remotes().await,
            }
        });
        found.await.as_ref()
    }

    /// Whether it is known already that there is none.
    pub(crate) fn has_none(&self) -> bool {
        self.found.get().is_some_and(Option::is_none)
    }

    /// What the remote that the branch follows names, or else `origin`. A session waits for
    /// this before it opens, so git is asked only for what its files do not say plainly.
    async fn of_remotes(&self) -> Option<Repository> {
        match files::remote(&self.folder) {
            Ok(url) => Repository::of_remote(&url?),
            Err(files::Unclear) => self.of_git().await,
        }
    }

    async fn of_git(&self) -> Option<Repository> {
        let branch = self
            .git(&["symbolic-ref", "--quiet", "--short", "HEAD"])
            .await;
        let followed = match branch {
            Some(branch) => self.setting(&format!("branch.{branch}.remote")).await,
            None => None,
        };
        // A branch that follows another one here has `.` for its remote.
        let remote = followed.filter(|remote| remote != ".");
        let remote = remote.unwrap_or_else(|| "origin".to_owned());
        let url = self.setting(&format!("remote.{remote}.url")).await?;
        Repository::of_remote(&url)
    }

    async fn setting(&self, key: &str) -> Option<String> {
        self.git(&["config", "--get", key]).await
    }

    /// The one line that git prints for `args`, if it does.
    async fn git(&self, args: &[&str]) -> Option<String> {
        let asked = Command::new("git")
            .arg("-C")
            .arg(&self.folder)
            .args(args)
            // The folder alone decides which repository is meant.
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_NAMESPACE")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output();
        let answer = tokio::time::timeout(ASKING, asked).await.ok()?.ok()?;
        let line = String::from_utf8(answer.stdout).ok()?;
        let line = line.trim_end_matches('\n');
        (answer.status.success() && !line.is_empty()).then(|| line.to_owned())
    }
}

#[cfg(test)]
mod tests;
