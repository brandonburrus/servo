//! Git as Servo itself runs it, outside the sandbox and over files that commands can write.
//!
//! The configuration of a repository can name programs for git to run, and a command can put a
//! whole repository inside the project. So git runs with no hook, no file watcher and no way to
//! the network. Those settings are arguments and not variables, because git hands them on to
//! the git that it starts in a repository inside this one, and drops variables there.
//!
//! What this does not cover: the filters, text conversions and diff programs of the repository's
//! own configuration. A command that compares files or writes them needs `--no-ext-diff
//! --no-textconv`, or a guard for filters.

use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use super::program::{self, Limits, Missing, Ran};

/// A folder of a repository with files in it, as git's own files describe it. Reading them is
/// much faster than starting git.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Checkout {
    /// What this folder has to itself, such as its `HEAD`.
    pub own: PathBuf,
    /// Where the repository keeps what its worktrees share. The same as `own` in the main one.
    pub common: PathBuf,
    /// The branch that is checked out, or `None` when it is on none.
    pub branch: Option<String>,
}

impl Checkout {
    /// The one that `folder` is in, or `None` when neither it nor a folder above it is one.
    ///
    /// # Errors
    ///
    /// There is one, and its files cannot be read or say something else than git writes.
    pub fn around(folder: &Path) -> io::Result<Option<Self>> {
        for dir in folder.ancestors() {
            if let Some(found) = Self::at(dir)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// The one whose top folder is `dir`, or `None` when it is not one.
    ///
    /// # Errors
    ///
    /// As for [`around`](Self::around).
    pub fn at(dir: &Path) -> io::Result<Option<Self>> {
        let dot = dir.join(".git");
        let own = match std::fs::metadata(&dot) {
            Ok(found) if found.is_dir() => dot,
            Ok(_) => {
                // A linked worktree has a file there, which says where the rest is.
                let says = line_of(&dot)?;
                let to = says.strip_prefix("gitdir:").ok_or(ErrorKind::InvalidData)?;
                dir.join(to.trim())
            }
            Err(error) if is_missing(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        let common = match line_of(&own.join("commondir")) {
            Ok(shared) => own.join(shared),
            Err(error) if is_missing(&error) => own.clone(),
            Err(error) => return Err(error),
        };
        let head = line_of(&own.join("HEAD"))?;
        let branch = head.strip_prefix("ref: refs/heads/");
        Ok(Some(Self {
            branch: branch.filter(|name| is_branch(name)).map(str::to_owned),
            own,
            common,
        }))
    }
}

fn is_missing(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

fn line_of(path: &Path) -> io::Result<String> {
    let text = std::fs::read_to_string(path)?;
    Ok(text.trim_end_matches(['\n', '\r']).to_owned())
}

/// Whether `name` can be the name of a branch: no option of git, no way out of a folder, and
/// nothing that git reads as more than a name.
#[must_use]
pub fn is_branch(name: &str) -> bool {
    let odd = |letter: char| letter.is_control() || " ~^:?*[\\".contains(letter);
    name.len() <= 255
        && !name.starts_with('-')
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains(odd)
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.'))
}

/// What every git is told, whatever it does.
const SETTINGS: [&str; 12] = [
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "core.alternateRefsCommand=",
    "core.askPass=",
    // A ref can put another commit in the place of the one that is asked for.
    "core.useReplaceRefs=false",
    "commit.gpgSign=false",
    "tag.gpgSign=false",
    "log.showSignature=false",
    "submodule.recurse=false",
    "fetch.recurseSubmodules=false",
    // Nothing goes on by itself afterwards.
    "gc.auto=0",
    "maintenance.auto=false",
];

/// The variables of the owner that stay, by how they begin. The others say which repository is
/// meant, or change what git prints.
const KEPT: [&str; 10] = [
    "GIT_CONFIG_",
    "GIT_SSH",
    "GIT_SSL_",
    "GIT_PROXY_",
    "GIT_HTTP_",
    "GIT_CURL_",
    "GIT_AUTHOR_",
    "GIT_COMMITTER_",
    "GIT_CEILING_",
    "GIT_DISCOVERY_",
];

/// How long the git of macOS may take to say where the real one is.
const LOOKUP: Duration = Duration::from_secs(20);

/// Git over one folder.
#[derive(Clone, Debug)]
#[must_use]
pub struct HostGit {
    folder: PathBuf,
    alone: bool,
    protocols: String,
    settings: Vec<OsString>,
}

impl HostGit {
    /// Git in `folder`, with the owner's own configuration and without the network.
    pub fn at(folder: &Path) -> Self {
        Self {
            folder: std::path::absolute(folder).unwrap_or_else(|_| folder.to_path_buf()),
            alone: false,
            protocols: String::new(),
            settings: Vec::new(),
        }
    }

    /// Without the configuration of the owner and of the machine, and without any variable of
    /// theirs. For Servo's own repositories.
    pub fn alone(mut self) -> Self {
        self.alone = true;
        self
    }

    /// With the network, over these protocols, such as `https:ssh`.
    pub fn with_network(mut self, protocols: &str) -> Self {
        protocols.clone_into(&mut self.protocols);
        self
    }

    /// With the setting `key=value`, which wins over the ones git always gets.
    pub fn with_setting(mut self, setting: impl Into<OsString>) -> Self {
        self.settings.push(setting.into());
        self
    }

    /// The command that runs `git <args>`. It starts in `/` and goes to the folder itself, so
    /// set no folder on it.
    ///
    /// # Errors
    ///
    /// There is no git that can be trusted: see [`program::find`].
    pub fn command<A: AsRef<OsStr>>(
        &self,
        args: impl IntoIterator<Item = A>,
    ) -> Result<Command, Missing> {
        let mut command = program::command("git", &self.folder)?;
        if let Some(real) = behind(Path::new(command.get_program())) {
            let mut with = Command::new(real);
            with.current_dir("/")
                .env("PATH", program::search_path(&self.folder))
                .stdin(std::process::Stdio::null());
            command = with;
        }
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy();
            let stays = !self.alone && KEPT.iter().any(|kept| text.starts_with(kept));
            if text.starts_with("GIT_") && !stays {
                command.env_remove(&name);
            }
        }
        if self.alone {
            command
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1");
        }
        command
            .env_remove("SSH_ASKPASS")
            .env("GIT_ALLOW_PROTOCOL", &self.protocols)
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .env("GIT_EDITOR", ":")
            .env("GIT_PAGER", "cat")
            .env("LC_ALL", "C")
            .arg("-C")
            .arg(&self.folder);
        let settings = SETTINGS.iter().map(OsString::from);
        for setting in settings.chain(self.settings.iter().cloned()) {
            command.arg("-c").arg(setting);
        }
        command.args(args);
        Ok(command)
    }

    /// Run `git <args>` with `stdin` as its input: see [`program::run`].
    ///
    /// # Errors
    ///
    /// It cannot be started. [`io::ErrorKind::NotFound`] means that there is no git.
    pub fn run<A: AsRef<OsStr>>(
        &self,
        args: impl IntoIterator<Item = A>,
        stdin: &[u8],
        limits: Limits,
    ) -> io::Result<Ran> {
        program::run(self.command(args)?, stdin, limits)
    }

    /// [`run`](Self::run), for async code.
    ///
    /// # Errors
    ///
    /// As for [`run`](Self::run).
    pub async fn run_async<A: AsRef<OsStr>>(
        &self,
        args: impl IntoIterator<Item = A>,
        stdin: Vec<u8>,
        limits: Limits,
    ) -> io::Result<Ran> {
        let command = self.command(args)?;
        program::run_async(command, stdin, limits).await
    }
}

/// The git that the one of macOS starts. That one only looks the real one up each time, which
/// takes as long again as git does.
fn behind(git: &Path) -> Option<&'static Path> {
    static REAL: OnceLock<Option<PathBuf>> = OnceLock::new();
    if !cfg!(target_os = "macos") || git != Path::new("/usr/bin/git") {
        return None;
    }
    let look = || {
        let mut command = Command::new(git);
        command.arg("--exec-path").env_remove("GIT_EXEC_PATH");
        let folder = program::run(command, b"", Limits::new(LOOKUP))
            .ok()?
            .text()?;
        let real = Path::new(folder.trim_end_matches('\n')).join("git");
        (real.is_absolute() && real.is_file()).then_some(real)
    };
    REAL.get_or_init(look).as_deref()
}

#[cfg(test)]
mod tests;
