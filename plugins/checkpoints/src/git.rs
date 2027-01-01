//! Running the `git` binary against a shadow repository.
//!
//! Every command is pinned to the shadow's own git directory, the checkout as
//! work tree, and the shadow's own index, with the ambient git environment and
//! configuration removed so the machine's setup cannot change what a snapshot
//! contains.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use servo_agent_plugin_sdk::helpers::git::HostGit;
use servo_agent_plugin_sdk::helpers::program::Missing;

/// Why a git operation was refused or failed, said the way a surface says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    /// What went wrong.
    pub(crate) problem: String,
    /// What to do about it, when there is something.
    pub(crate) hint: Option<String>,
}

impl Refusal {
    pub(crate) fn new(problem: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: None,
        }
    }

    pub(crate) fn hinted(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: Some(hint.into()),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.hint {
            Some(hint) => write!(f, "{} ({hint})", self.problem),
            None => f.write_str(&self.problem),
        }
    }
}

impl std::error::Error for Refusal {}

/// What a finished git process left behind.
#[derive(Debug)]
pub(crate) struct Output {
    pub(crate) success: bool,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: String,
    verb: String,
}

impl Output {
    /// Standard output, or a refusal carrying the first line git wrote when it
    /// failed.
    pub(crate) fn bytes(self) -> Result<Vec<u8>, Refusal> {
        if self.success {
            Ok(self.stdout)
        } else {
            Err(self.refusal())
        }
    }

    /// The refusal for this output: what git said first, under the verb it ran.
    pub(crate) fn refusal(&self) -> Refusal {
        let said = self
            .stderr
            .lines()
            .map(|line| {
                line.trim_start_matches("fatal: ")
                    .trim_start_matches("error: ")
            })
            .find(|line| !line.trim().is_empty())
            .unwrap_or("it gave no reason")
            .trim();
        Refusal::new(format!("git {} failed: {said}", self.verb))
    }

    /// [`Output::bytes`] as text.
    pub(crate) fn text(self) -> Result<String, Refusal> {
        Ok(String::from_utf8_lossy(&self.bytes()?).into_owned())
    }
}

#[cfg(test)]
thread_local! {
    static RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many git processes this thread has started, for tests that pin how many
/// a call may take.
#[cfg(test)]
pub(crate) fn runs() -> usize {
    RUNS.with(std::cell::Cell::get)
}

/// Run `command`, feeding it `stdin`. The outer error is git not running at
/// all; a git that ran and failed is an [`Output`] with `success` false.
pub(crate) fn execute(mut command: Command, verb: &str, stdin: &[u8]) -> Result<Output, Refusal> {
    #[cfg(test)]
    RUNS.with(|runs| runs.set(runs.get() + 1));
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Refusal::hinted("git is not installed", "install git and put it on PATH")
            } else {
                Refusal::new(format!("could not run git: {error}"))
            }
        })?;
    let pipe = child.stdin.take();
    // Git writes its answers while it still reads, so a caller that finishes
    // writing before it starts reading deadlocks once both pipes are full. A
    // write error is git exiting early, which its exit status already reports.
    let output = std::thread::scope(|scope| {
        if let Some(mut pipe) = pipe {
            scope.spawn(move || pipe.write_all(stdin));
        }
        child.wait_with_output()
    })
    .map_err(|error| Refusal::new(format!("could not run git: {error}")))?;
    Ok(Output {
        success: output.status.success(),
        stdout: output.stdout,
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        verb: verb.to_owned(),
    })
}

/// The identity every shadow commit is made under.
const IDENTITY_NAME: &str = "Servo checkpoints";
const IDENTITY_EMAIL: &str = "checkpoints@servo.invalid";

/// Why there is no git to run.
fn no_git(missing: Missing) -> Refusal {
    Refusal::hinted(missing.to_string(), missing.hint())
}

/// `git <args>` for work in `project`, ready to run. The program is found for that folder, so
/// none that the project's commands can write is taken.
fn command_in<A: AsRef<OsStr>>(
    project: &Path,
    git: HostGit,
    args: impl IntoIterator<Item = A>,
) -> Result<Command, Refusal> {
    // Git's own words for a folder that is gone do not say what happened.
    if !project.is_dir() {
        return Err(Refusal::new(format!(
            "{} is not a directory any more",
            project.display()
        )));
    }
    git.command(args).map_err(no_git)
}

/// The object format of the repository whose git directory is `common`:
/// `sha256` when its config says so, and `sha1` otherwise.
///
/// This is the one thing read from the checkout's configuration. `--file` reads
/// that file alone, with no include followed and nothing in it run, and git goes
/// to `/` first, so it never takes the checkout as its repository. The git is the
/// one for work in `project`.
pub(crate) fn object_format(project: &Path, common: &Path) -> Result<&'static str, Refusal> {
    let config = common.join("config");
    let args: [&OsStr; 8] = [
        "-C".as_ref(),
        "/".as_ref(),
        "config".as_ref(),
        "--no-includes".as_ref(),
        "--file".as_ref(),
        config.as_ref(),
        "--get".as_ref(),
        "extensions.objectFormat".as_ref(),
    ];
    let command = command_in(project, HostGit::at(project).alone(), args)?;
    let output = execute(command, "config", b"")?;
    // A missing key exits non-zero, and so does a git that cannot answer.
    let sha256 = output.success && output.stdout.trim_ascii() == b"sha256";
    Ok(if sha256 { "sha256" } else { "sha1" })
}

/// Create the bare repository `dir` with the object format `format`, and with no
/// template, so nothing the machine ships for new repositories (hooks, ignore
/// rules) comes with it.
pub(crate) fn init_bare(project: &Path, dir: &Path, format: &str) -> Result<(), Refusal> {
    execute(init_command(project, dir, format)?, "init", b"")?
        .bytes()
        .map(drop)
}

/// The command [`init_bare`] runs.
fn init_command(project: &Path, dir: &Path, format: &str) -> Result<Command, Refusal> {
    let args: [&OsStr; 5] = [
        "init".as_ref(),
        "--quiet".as_ref(),
        "--bare".as_ref(),
        "--template=".as_ref(),
        dir.as_ref(),
    ];
    let mut command = command_in(project, HostGit::at(project).alone(), args)?;
    // Set either way, so the person's environment cannot choose. A variable
    // rather than `--object-format`, which a Git before 2.29 would refuse: one
    // that old ignores this and makes SHA-1, all it has.
    command.env("GIT_DEFAULT_HASH", format);
    Ok(command)
}

/// The git repository a shadow command is pinned to: its own git directory, the
/// checkout as work tree, and an index of its own.
#[derive(Clone, Debug)]
pub(crate) struct Repo {
    git_dir: PathBuf,
    work_tree: PathBuf,
    index: PathBuf,
    excludes: Option<PathBuf>,
}

impl Repo {
    /// A repository whose commands ignore the files in `excludes` as well as the
    /// work tree's own ignore rules.
    pub(crate) fn new(
        git_dir: PathBuf,
        work_tree: PathBuf,
        index: PathBuf,
        excludes: Option<PathBuf>,
    ) -> Self {
        Self {
            git_dir,
            work_tree,
            index,
            excludes,
        }
    }

    /// The same repository over another index, for work on a state that is not
    /// the work tree's.
    pub(crate) fn with_index(&self, index: PathBuf) -> Self {
        Self {
            index,
            ..self.clone()
        }
    }

    /// The user's global ignore file, when they have one.
    pub(crate) fn excludes(&self) -> Option<&Path> {
        self.excludes.as_deref()
    }

    /// `git <args>` pinned to this repository, ready to run.
    ///
    /// The machine's own git configuration and identity are replaced rather than
    /// layered over, so a user's hooks, filters, line-ending rules or signing
    /// settings cannot change what a snapshot holds. Git goes to the work tree
    /// first, so a relative path means the same thing to it as to a person.
    pub(crate) fn command(&self, args: &[&str]) -> Result<Command, Refusal> {
        let mut git = HostGit::at(&self.work_tree).alone();
        if let Some(excludes) = &self.excludes {
            let mut setting = OsString::from("core.excludesFile=");
            setting.push(excludes);
            git = git.with_setting(setting);
        }
        let pinned: [&OsStr; 4] = [
            "--git-dir".as_ref(),
            self.git_dir.as_ref(),
            "--work-tree".as_ref(),
            self.work_tree.as_ref(),
        ];
        let args = pinned.into_iter().chain(args.iter().map(OsStr::new));
        let mut command = command_in(&self.work_tree, git, args)?;
        command
            .env("GIT_INDEX_FILE", &self.index)
            .env("GIT_AUTHOR_NAME", IDENTITY_NAME)
            .env("GIT_AUTHOR_EMAIL", IDENTITY_EMAIL)
            .env("GIT_COMMITTER_NAME", IDENTITY_NAME)
            .env("GIT_COMMITTER_EMAIL", IDENTITY_EMAIL);
        Ok(command)
    }

    /// Run `git <args>` with `stdin` and hand back what it did.
    pub(crate) fn output(&self, args: &[&str], stdin: &[u8]) -> Result<Output, Refusal> {
        execute(
            self.command(args)?,
            args.first().copied().unwrap_or(""),
            stdin,
        )
    }

    /// Run `git <args>` and return its standard output.
    pub(crate) fn run(&self, args: &[&str]) -> Result<String, Refusal> {
        self.output(args, b"")?.text()
    }

    /// Run `git <args>` with `stdin` and return its standard output.
    pub(crate) fn run_stdin(&self, args: &[&str], stdin: &[u8]) -> Result<String, Refusal> {
        self.output(args, stdin)?.text()
    }
}

/// The ignore file the user's own git would read, when it exists: the global
/// `core.excludesFile`, or the default one under the user's configuration
/// directory when none is set. `overrides` replace environment variables for
/// this lookup only, so a test need not touch the process environment.
///
/// This is the one place the user's configuration is read on purpose: what
/// `git status` ignores in the checkout is what a checkpoint must not capture.
pub(crate) fn user_excludes_file(
    root: &Path,
    overrides: &[(&str, &Path)],
) -> Result<Option<PathBuf>, Refusal> {
    let args = ["config", "--global", "--path", "--get", "core.excludesFile"];
    let mut command = command_in(root, HostGit::at(root), args)?;
    for (name, value) in overrides {
        command.env(name, value);
    }
    let output = execute(command, "config", b"")?;
    // Exit status 1 is "not set", and any other failure is a configuration file
    // git cannot read, which the user's own git would trip over first.
    let configured = output
        .success
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|path| !path.is_empty());
    let lookup = |name: &str| {
        overrides
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.to_path_buf())
            .or_else(|| std::env::var_os(name).map(PathBuf::from))
            .filter(|value| !value.as_os_str().is_empty())
    };
    let path = match configured {
        Some(path) => PathBuf::from(path),
        None => match lookup("XDG_CONFIG_HOME") {
            Some(xdg) => xdg.join("git/ignore"),
            None => match lookup("HOME") {
                Some(home) => home.join(".config/git/ignore"),
                None => return Ok(None),
            },
        },
    };
    let path = root.join(path);
    Ok(path.is_file().then_some(path))
}

#[cfg(test)]
pub(crate) mod testing {
    //! Real repositories in temporary directories, with git told to ignore the
    //! machine's own configuration so a test reads the same everywhere.

    use std::path::Path;
    use std::process::Command;

    /// Run git in `dir` with a configuration of its own, panicking on failure.
    pub(crate) fn run(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Servo Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Servo Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// A repository at `dir` on `main`, with one commit unless `empty`.
    pub(crate) fn repository(dir: &Path, empty: bool) {
        std::fs::create_dir_all(dir).expect("dir");
        run(dir, &["init", "--quiet", "--initial-branch=main"]);
        if !empty {
            commit(dir, "README", "hello\n", "first");
        }
    }

    /// Write `file` and commit it with `message`.
    pub(crate) fn commit(dir: &Path, file: &str, contents: &str, message: &str) {
        std::fs::write(dir.join(file), contents).expect("write");
        run(dir, &["add", file]);
        run(dir, &["commit", "--quiet", "-m", message]);
    }
}

#[cfg(test)]
mod tests;
