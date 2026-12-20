//! Running the `git` binary against a shadow repository.
//!
//! Every command is pinned to the shadow's own git directory, the checkout as
//! work tree, and the shadow's own index, with the ambient git environment and
//! configuration removed so the machine's setup cannot change what a snapshot
//! contains.

use std::ffi::OsString;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
    // A missing working directory makes the spawn fail with the same error as a
    // missing program, and "git is not installed" would be the wrong thing to say.
    if let Some(dir) = command.get_current_dir()
        && !dir.is_dir()
    {
        return Err(Refusal::new(format!(
            "{} is not a directory any more",
            dir.display()
        )));
    }
    #[cfg(test)]
    RUNS.with(|runs| runs.set(runs.get() + 1));
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Refusal::hinted("git is not installed", "install git and put it on `PATH`")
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

/// Variables that would point git at some other repository than the one a
/// command names.
const REDIRECTING: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_NAMESPACE",
];

/// The names in `names` that would change what git reads or who it says made a
/// commit: configuration injected through the environment, and the identity and
/// dates a commit takes from it.
fn ambient_git_vars(names: impl Iterator<Item = OsString>) -> Vec<OsString> {
    names
        .filter(|name| {
            let name = name.to_string_lossy();
            ["GIT_CONFIG", "GIT_AUTHOR_", "GIT_COMMITTER_"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
        })
        .collect()
}

/// Remove what points git elsewhere and fix the locale and prompting, so the
/// messages read back are the ones the parsers expect and git never waits for a
/// person.
fn without_redirection(command: &mut Command) {
    for name in REDIRECTING {
        command.env_remove(name);
    }
    command
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_TEMPLATE_DIR")
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0");
}

/// [`without_redirection`], and the machine's own git configuration replaced by
/// none rather than layered under.
fn isolated(command: &mut Command) {
    without_redirection(command);
    for name in ambient_git_vars(std::env::vars_os().map(|(name, _)| name)) {
        command.env_remove(name);
    }
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
}

/// Create the bare repository `dir`, with no template, so nothing the machine
/// ships for new repositories (hooks, ignore rules) comes with it.
pub(crate) fn init_bare(dir: &Path) -> Result<(), Refusal> {
    let mut command = Command::new("git");
    command
        .args(["init", "--quiet", "--bare", "--template="])
        .arg(dir);
    isolated(&mut command);
    execute(command, "init", b"")?.bytes().map(drop)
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
    /// settings cannot change what a snapshot holds. The command runs from the
    /// work tree, so a relative path means the same thing to git as to a person.
    pub(crate) fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new("git");
        command
            .current_dir(&self.work_tree)
            .arg("--git-dir")
            .arg(&self.git_dir)
            .arg("--work-tree")
            .arg(&self.work_tree);
        if let Some(excludes) = &self.excludes {
            let mut setting = OsString::from("core.excludesFile=");
            setting.push(excludes);
            command.arg("-c").arg(setting);
        }
        command.args(args);
        isolated(&mut command);
        command
            .env("GIT_INDEX_FILE", &self.index)
            .env("GIT_AUTHOR_NAME", IDENTITY_NAME)
            .env("GIT_AUTHOR_EMAIL", IDENTITY_EMAIL)
            .env("GIT_COMMITTER_NAME", IDENTITY_NAME)
            .env("GIT_COMMITTER_EMAIL", IDENTITY_EMAIL);
        command
    }

    /// Run `git <args>` with `stdin` and hand back what it did.
    pub(crate) fn output(&self, args: &[&str], stdin: &[u8]) -> Result<Output, Refusal> {
        execute(
            self.command(args),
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
    let mut command = Command::new("git");
    command
        .args(["config", "--global", "--path", "--get", "core.excludesFile"])
        .current_dir(root);
    without_redirection(&mut command);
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
mod tests {
    use super::testing::{repository, run};
    use super::*;

    #[test]
    fn a_missing_git_binary_is_a_hinted_refusal() {
        let mut command = Command::new("git");
        command.arg("--version").env("PATH", "");
        let refusal = execute(command, "--version", b"").expect_err("git cannot be found");
        assert_eq!(refusal.problem, "git is not installed");
        assert_eq!(
            refusal.hint.as_deref(),
            Some("install git and put it on `PATH`")
        );
    }

    #[test]
    fn a_failing_command_says_its_verb_and_the_first_line_git_wrote() {
        let temp = tempfile::tempdir().expect("temp");
        let mut command = Command::new("git");
        command
            .args(["rev-parse", "--verify", "no-such-ref"])
            .current_dir(temp.path())
            .env(
                "GIT_CEILING_DIRECTORIES",
                temp.path().parent().expect("parent"),
            )
            .env("LC_ALL", "C");
        let output = execute(command, "rev-parse", b"").expect("git runs");
        assert!(!output.success);
        let refusal = output
            .text()
            .expect_err("rev-parse fails outside a repository");
        assert!(
            refusal.problem.starts_with("git rev-parse failed: "),
            "{refusal}"
        );
        assert!(!refusal.problem.contains("fatal:"), "{refusal}");
        assert!(!refusal.problem.contains('\n'), "{refusal}");
    }

    #[test]
    fn a_success_gives_back_what_git_wrote() {
        let temp = tempfile::tempdir().expect("temp");
        repository(temp.path(), false);
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(temp.path())
            .args(["rev-parse", "--git-dir"]);
        let text = execute(command, "rev-parse", b"")
            .expect("git runs")
            .text()
            .expect("succeeds");
        assert_eq!(text.trim(), ".git");
    }

    #[test]
    fn stdin_larger_than_a_pipe_is_fed_while_the_output_is_read() {
        let temp = tempfile::tempdir().expect("temp");
        repository(temp.path(), false);
        let ids: String = (0..30_000).map(|n| format!("{n:040x}\n")).collect();
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(temp.path())
            .args(["cat-file", "--batch-check"]);
        let text = execute(command, "cat-file", ids.as_bytes())
            .expect("git runs")
            .text()
            .expect("succeeds");
        assert_eq!(text.lines().count(), 30_000);
        assert!(text.lines().all(|line| line.ends_with(" missing")));
    }

    /// A bare repository, an empty work tree, and the `Repo` pinned to them.
    fn pinned(base: &Path, excludes: Option<PathBuf>) -> Repo {
        let work = base.join("work");
        std::fs::create_dir_all(&work).expect("work");
        run(
            base,
            &["init", "--quiet", "--bare", "--template=", "shadow"],
        );
        Repo::new(base.join("shadow"), work, base.join("index"), excludes)
    }

    #[test]
    fn a_repo_command_reads_its_own_work_tree_and_writes_its_own_index() {
        let temp = tempfile::tempdir().expect("temp");
        let repo = pinned(temp.path(), None);
        std::fs::write(temp.path().join("work/a.txt"), "a").expect("write");
        repo.run(&["add", "-A"]).expect("add");
        assert_eq!(repo.run(&["ls-files"]).expect("ls-files"), "a.txt\n");
        assert!(temp.path().join("index").is_file());
        assert!(!temp.path().join("work/.git").exists());
    }

    #[test]
    fn a_repo_command_honours_the_ignore_file_it_was_given() {
        let temp = tempfile::tempdir().expect("temp");
        let ignore = temp.path().join("ignore");
        std::fs::write(&ignore, "*.log\n").expect("ignore");
        let repo = pinned(temp.path(), Some(ignore));
        std::fs::write(temp.path().join("work/a.txt"), "a").expect("write");
        std::fs::write(temp.path().join("work/a.log"), "a").expect("write");
        repo.run(&["add", "-A"]).expect("add");
        assert_eq!(repo.run(&["ls-files"]).expect("ls-files"), "a.txt\n");
    }

    #[test]
    fn a_repo_command_runs_with_git_isolated_from_the_machine() {
        let temp = tempfile::tempdir().expect("temp");
        let repo = pinned(temp.path(), None);
        let command = repo.command(&["status"]);
        let envs: std::collections::HashMap<_, _> = command
            .get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        let set = |name: &str| envs.get(name).cloned().flatten();
        assert_eq!(set("GIT_CONFIG_GLOBAL").as_deref(), Some("/dev/null"));
        assert_eq!(set("GIT_CONFIG_NOSYSTEM").as_deref(), Some("1"));
        assert_eq!(set("GIT_AUTHOR_NAME").as_deref(), Some("Servo checkpoints"));
        assert_eq!(
            set("GIT_COMMITTER_EMAIL").as_deref(),
            Some("checkpoints@servo.invalid")
        );
        assert_eq!(
            set("GIT_INDEX_FILE"),
            Some(temp.path().join("index").display().to_string())
        );
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
        ] {
            assert_eq!(envs.get(name), Some(&None), "{name} is removed");
        }
    }

    #[test]
    fn ambient_variables_that_redirect_git_or_forge_an_identity_are_found() {
        let names = [
            "PATH",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_AUTHOR_NAME",
            "GIT_COMMITTER_DATE",
            "HOME",
            "GIT_TRACE",
        ]
        .map(OsString::from);
        let found = ambient_git_vars(names.into_iter());
        assert_eq!(
            found,
            [
                "GIT_CONFIG_COUNT",
                "GIT_CONFIG_KEY_0",
                "GIT_AUTHOR_NAME",
                "GIT_COMMITTER_DATE"
            ]
            .map(OsString::from)
        );
    }

    #[test]
    fn a_command_in_a_work_tree_that_is_gone_is_not_blamed_on_git() {
        let temp = tempfile::tempdir().expect("temp");
        let repo = pinned(temp.path(), None);
        std::fs::remove_dir(temp.path().join("work")).expect("remove");
        let refusal = repo.run(&["status"]).expect_err("the work tree is gone");
        assert!(refusal.problem.contains("work"), "{refusal}");
        assert_ne!(refusal.problem, "git is not installed");
    }

    fn config(base: &Path, body: &str) -> PathBuf {
        let path = base.join("gitconfig");
        std::fs::write(&path, body).expect("config");
        path
    }

    #[test]
    fn the_configured_global_ignore_file_is_found() {
        let temp = tempfile::tempdir().expect("temp");
        let ignore = temp.path().join("global-ignore");
        std::fs::write(&ignore, "*.log\n").expect("ignore");
        let settings = config(
            temp.path(),
            &format!("[core]\n\texcludesFile = {}\n", ignore.display()),
        );
        let found =
            user_excludes_file(temp.path(), &[("GIT_CONFIG_GLOBAL", &settings)]).expect("lookup");
        assert_eq!(found, Some(ignore));
    }

    #[test]
    fn a_tilde_in_the_configured_ignore_file_is_expanded() {
        let temp = tempfile::tempdir().expect("temp");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&home).expect("home");
        std::fs::write(home.join("ignored"), "*.log\n").expect("ignore");
        let settings = config(temp.path(), "[core]\n\texcludesFile = ~/ignored\n");
        let found = user_excludes_file(
            temp.path(),
            &[("GIT_CONFIG_GLOBAL", &settings), ("HOME", &home)],
        )
        .expect("lookup");
        assert_eq!(found, Some(home.join("ignored")));
    }

    #[test]
    fn a_configured_ignore_file_that_does_not_exist_is_left_out() {
        let temp = tempfile::tempdir().expect("temp");
        let xdg = temp.path().join("xdg");
        std::fs::create_dir_all(xdg.join("git")).expect("xdg");
        std::fs::write(xdg.join("git/ignore"), "*.log\n").expect("ignore");
        let settings = config(temp.path(), "[core]\n\texcludesFile = /no/such/ignore\n");
        let found = user_excludes_file(
            temp.path(),
            &[("GIT_CONFIG_GLOBAL", &settings), ("XDG_CONFIG_HOME", &xdg)],
        )
        .expect("lookup");
        assert_eq!(
            found, None,
            "a setting git would use is not replaced by the default"
        );
    }

    #[test]
    fn without_a_setting_the_default_ignore_file_under_xdg_config_home_is_found() {
        let temp = tempfile::tempdir().expect("temp");
        let xdg = temp.path().join("xdg");
        std::fs::create_dir_all(xdg.join("git")).expect("xdg");
        std::fs::write(xdg.join("git/ignore"), "*.log\n").expect("ignore");
        let settings = config(temp.path(), "");
        let found = user_excludes_file(
            temp.path(),
            &[("GIT_CONFIG_GLOBAL", &settings), ("XDG_CONFIG_HOME", &xdg)],
        )
        .expect("lookup");
        assert_eq!(found, Some(xdg.join("git/ignore")));
    }

    #[test]
    fn without_a_setting_or_xdg_config_home_the_default_ignore_file_is_under_home() {
        let temp = tempfile::tempdir().expect("temp");
        let home = temp.path().join("home");
        std::fs::create_dir_all(home.join(".config/git")).expect("home");
        std::fs::write(home.join(".config/git/ignore"), "*.log\n").expect("ignore");
        let settings = config(temp.path(), "");
        let found = user_excludes_file(
            temp.path(),
            &[
                ("GIT_CONFIG_GLOBAL", &settings),
                ("XDG_CONFIG_HOME", Path::new("")),
                ("HOME", &home),
            ],
        )
        .expect("lookup");
        assert_eq!(found, Some(home.join(".config/git/ignore")));
    }

    #[test]
    fn with_no_ignore_file_anywhere_there_is_none() {
        let temp = tempfile::tempdir().expect("temp");
        let settings = config(temp.path(), "");
        let found = user_excludes_file(
            temp.path(),
            &[
                ("GIT_CONFIG_GLOBAL", &settings),
                ("XDG_CONFIG_HOME", Path::new("")),
                ("HOME", temp.path()),
            ],
        )
        .expect("lookup");
        assert_eq!(found, None);
    }
}
