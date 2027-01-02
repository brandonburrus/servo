//! What a directory's git checkout is, and the git operations worktrees need.
//!
//! Detection reads files only and starts no process, so a listing can ask it of
//! every session it prints. Everything that changes a repository runs the `git`
//! binary, because git owns the rules for its own data and a second
//! implementation of them would drift.

pub mod agent;
pub(crate) mod compared;
mod guard;
pub mod include;
pub mod named;
pub mod take;
pub mod turns;

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::SystemTime;
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::helpers::git::HostGit;

use self::guard::Guard;
use crate::activity::ACTIVITY;

/// The prefix Servo's branches had before they were marked in git config, which
/// still makes a branch one of Servo's.
const LEGACY_BRANCH_PREFIX: &str = "servo/";

/// The longest worktree name accepted, so a path stays short enough to read.
const MAX_NAME: usize = 48;

/// How many drawn names are tried before giving up on finding a free one.
const RANDOM_NAME_TRIES: usize = 8;

/// How many lowercase hex characters follow the two drawn words.
const SUFFIX_LEN: usize = 3;

/// How long one git invocation may run before it is killed.
const GIT_TIMEOUT: Duration = Duration::from_secs(60);

/// How many bytes of `git status` output are read before treating the rest as
/// a lower bound. Large ignored trees are matched by directory instead of
/// listed file by file; this caps everything else a huge checkout can print.
const STATUS_OUTPUT_LIMIT: usize = 1024 * 1024;

/// How long to wait before looking again whether a git process has ended: this long at
/// first, and twice as long each time, up to [`LONGEST_PAUSE`]. Most of them take a
/// millisecond, and a fork runs some twenty, one after the other.
const FIRST_PAUSE: Duration = Duration::from_micros(200);
const LONGEST_PAUSE: Duration = Duration::from_millis(10);

/// Adjectives a drawn name's first word is chosen from. Exactly 64 words, the
/// same count as [`NOUNS`], so a byte mod the list length picks with no bias:
/// 256 divides evenly by 64 and would not by an arbitrary count.
const ADJECTIVES: &[&str] = &[
    "mechanical",
    "quiet",
    "bright",
    "rusty",
    "silent",
    "golden",
    "lucky",
    "brave",
    "clever",
    "gentle",
    "swift",
    "curious",
    "happy",
    "calm",
    "bold",
    "crisp",
    "deep",
    "eager",
    "fierce",
    "frosty",
    "grand",
    "humble",
    "jolly",
    "keen",
    "lively",
    "misty",
    "noble",
    "proud",
    "quick",
    "rapid",
    "sharp",
    "shiny",
    "sleepy",
    "smooth",
    "sober",
    "solid",
    "sturdy",
    "subtle",
    "sunny",
    "tidy",
    "tiny",
    "vivid",
    "warm",
    "wild",
    "wise",
    "witty",
    "young",
    "zesty",
    "amber",
    "steady",
    "polished",
    "radiant",
    "nimble",
    "hardy",
    "plain",
    "ancient",
    "cheerful",
    "dapper",
    "elegant",
    "fiery",
    "glossy",
    "hollow",
    "icy",
    "mellow",
];

/// Nouns a drawn name's second word is chosen from. See [`ADJECTIVES`] for why
/// this is exactly 64 words too.
const NOUNS: &[&str] = &[
    "dragon", "falcon", "otter", "badger", "heron", "lynx", "raven", "wolf", "fox", "hawk", "bear",
    "eagle", "owl", "panther", "tiger", "whale", "dolphin", "beetle", "cricket", "firefly",
    "river", "canyon", "glacier", "meadow", "forest", "summit", "valley", "harbor", "island",
    "orchard", "boulder", "ember", "ridge", "spring", "thicket", "grove", "delta", "cove",
    "prairie", "tundra", "reef", "marsh", "dune", "cascade", "lagoon", "cliff", "brook", "plateau",
    "basin", "fjord", "cedar", "willow", "stream", "pebble", "antler", "comet", "nebula",
    "horizon", "thunder", "breeze", "canopy", "lantern", "compass", "anchor",
];

/// Why a git operation was refused or failed, said the way a surface says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// What went wrong.
    pub problem: String,
    /// What to do about it, when there is something.
    pub hint: Option<String>,
    blocked_worktree: Option<PathBuf>,
}

impl Refusal {
    pub(crate) fn new(problem: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: None,
            blocked_worktree: None,
        }
    }

    fn hinted(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: Some(hint.into()),
            blocked_worktree: None,
        }
    }

    fn blocked_worktree(
        problem: impl Into<String>,
        hint: impl Into<String>,
        worktree: PathBuf,
    ) -> Self {
        Self {
            problem: problem.into(),
            hint: Some(hint.into()),
            blocked_worktree: Some(worktree),
        }
    }

    /// The worktree holding what the command needed, when another worktree is why it refused.
    pub fn blocked_by_worktree(&self) -> Option<&Path> {
        self.blocked_worktree.as_deref()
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

/// What a checkout's HEAD points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Head {
    /// A branch, by its short name.
    Branch(String),
    /// A commit, by its full id.
    Detached(String),
}

/// A git working tree, as its files describe it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkout {
    /// The top of the working tree: the directory holding `.git`.
    pub root: PathBuf,
    /// This working tree's own git directory.
    pub git_dir: PathBuf,
    /// The git directory every worktree of the repository shares.
    pub common_dir: PathBuf,
    /// What HEAD points at, when the file says.
    pub head: Option<Head>,
}

impl Checkout {
    /// The checkout `dir` is in, found by walking up to the nearest `.git`.
    ///
    /// Reads files only. `None` means no `.git` was found, or the one found does
    /// not point at a git directory that exists.
    #[must_use]
    pub fn detect(dir: &Path) -> Option<Self> {
        let dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        dir.ancestors().find_map(Self::at)
    }

    /// The checkout whose top is exactly `root`, if `root/.git` makes it one.
    fn at(root: &Path) -> Option<Self> {
        let dot_git = root.join(".git");
        let meta = fs::symlink_metadata(&dot_git).ok()?;
        let git_dir = if meta.is_dir() {
            dot_git
        } else if meta.is_file() {
            let pointer = read_small(&dot_git)?;
            let target = pointer.trim().strip_prefix("gitdir:")?.trim();
            absolute(root, Path::new(target))
        } else {
            return None;
        };
        if !git_dir.is_dir() {
            return None;
        }
        let common_dir = read_small(&git_dir.join("commondir")).map_or_else(
            || git_dir.clone(),
            |common| absolute(&git_dir, Path::new(common.trim())),
        );
        let common_dir = fs::canonicalize(&common_dir).unwrap_or(common_dir);
        let head = read_small(&git_dir.join("HEAD")).and_then(|head| parse_head(&head));
        Some(Self {
            root: root.to_path_buf(),
            git_dir: fs::canonicalize(&git_dir).unwrap_or(git_dir),
            common_dir,
            head,
        })
    }

    /// Whether this is a linked worktree rather than a repository's main checkout.
    #[must_use]
    pub fn is_linked(&self) -> bool {
        self.git_dir != self.common_dir
    }

    /// The repository's main checkout, or `None` for a bare repository.
    #[must_use]
    pub fn main(&self) -> Option<PathBuf> {
        if !self.is_linked() {
            return Some(self.root.clone());
        }
        (self.common_dir.file_name()? == ".git")
            .then(|| self.common_dir.parent().map(Path::to_path_buf))
            .flatten()
    }

    /// The branch HEAD is on, when it is on one.
    #[must_use]
    pub fn branch(&self) -> Option<&str> {
        match &self.head {
            Some(Head::Branch(branch)) => Some(branch),
            _ => None,
        }
    }

    /// The name worktrees of this repository are grouped under: the main
    /// checkout's directory name, or the bare repository's without `.git`.
    #[must_use]
    pub fn repo_name(&self) -> String {
        let base = self.main().unwrap_or_else(|| self.common_dir.clone());
        let name = base.file_name().map_or_else(
            || "repo".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        name.strip_suffix(".git").unwrap_or(&name).to_owned()
    }
}

/// Refuse a link on the way to `place`, where git is about to make or has a worktree of the
/// repository `checkout` is of. One below `root`, or anywhere in the checkout, can have
/// been made by a command, and would lead what is written there somewhere else. Links
/// further up are the owner's own.
fn no_link_on_the_way(
    place: &Path,
    root: Option<&Path>,
    checkout: &Checkout,
) -> Result<(), Refusal> {
    let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let roots: Vec<PathBuf> = root
        .iter()
        .flat_map(|root| [root.to_path_buf(), real(root)])
        .collect();
    let projects: Vec<PathBuf> = [Some(checkout.root.clone()), checkout.main()]
        .into_iter()
        .flatten()
        .map(|project| real(&project))
        .collect();
    let link = place.ancestors().filter(|at| at.is_symlink()).find(|at| {
        let below_root = roots
            .iter()
            .any(|root| at.starts_with(root) && *at != root.as_path());
        below_root
            || at.parent().is_some_and(|parent| {
                let parent = real(parent);
                projects.iter().any(|project| parent.starts_with(project))
            })
    });
    match link {
        None => Ok(()),
        Some(link) => Err(Refusal::hinted(
            format!(
                "{} is a link, and the worktree would be where it leads",
                link.display()
            ),
            "remove the link, or set worktree.root to another folder",
        )),
    }
}

/// The branch `dir`'s checkout is on, for a listing.
#[must_use]
pub fn branch_at(dir: &Path) -> Option<String> {
    Checkout::detect(dir)?.branch().map(str::to_owned)
}

/// The text of one of git's one-line files. Anything but a small regular file is no
/// answer: a command can put a FIFO or a device there, and reading one never ends.
fn read_small(path: &Path) -> Option<String> {
    const MOST: u64 = 4096;
    // git writes none of these as a link, which would read some other file.
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MOST {
        return None;
    }
    fs::read_to_string(path).ok()
}

fn absolute(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

fn parse_head(head: &str) -> Option<Head> {
    let head = head.trim();
    if let Some(reference) = head.strip_prefix("ref:") {
        return reference
            .trim()
            .strip_prefix("refs/heads/")
            .map(|branch| Head::Branch(branch.to_owned()));
    }
    (!head.is_empty() && head.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| Head::Detached(head.to_owned()))
}

/// Check a worktree name: lowercase letters, digits, `.`, `_`, and `-`, starting
/// with a letter or digit, at most 48 characters, and a valid branch name.
///
/// # Errors
///
/// The name breaks one of those rules.
pub fn validate_name(name: &str) -> Result<(), Refusal> {
    let refuse = |why: &str| {
        Err(Refusal::hinted(
            format!("{name} is not a worktree name: {why}"),
            "use lowercase letters, digits, ., _, and -, starting with a letter or digit",
        ))
    };
    let Some(first) = name.bytes().next() else {
        return refuse("it is empty");
    };
    if name.len() > MAX_NAME {
        return refuse("it is longer than 48 characters");
    }
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return refuse("it must start with a lowercase letter or a digit");
    }
    let allowed = |byte: u8| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
    };
    if !name.bytes().all(allowed) {
        return refuse("it can only have lowercase letters, digits, ., _, and -");
    }
    // The rules of `git check-ref-format` the allowed set does not already rule out.
    if name.contains("..") || name.ends_with('.') || name.ends_with(".lock") {
        return refuse("git does not accept it as a branch name");
    }
    Ok(())
}

/// `name` under the configured `prefix`, which is both a worktree's directory
/// below the repository's and its branch. An empty `prefix` leaves it as it is.
#[must_use]
pub fn prefixed(prefix: &str, name: &str) -> String {
    match prefix {
        "" => name.to_owned(),
        prefix => format!("{prefix}/{name}"),
    }
}

/// A fresh drawn name: an adjective, a noun, and `SUFFIX_LEN` lowercase hex
/// characters, each joined by `-` (`mechanical-dragon-7d2`), under `prefix`
/// (`agents/mechanical-dragon-7d2`) when `prefix` is not empty.
///
/// # Errors
///
/// The system's random source failed.
pub fn drawn_name(prefix: &str) -> Result<String, Refusal> {
    let mut bytes = [0_u8; 2 + SUFFIX_LEN];
    getrandom::fill(&mut bytes)
        .map_err(|error| Refusal::new(format!("could not draw a name: {error}")))?;
    let adjective = ADJECTIVES[usize::from(bytes[0]) % ADJECTIVES.len()];
    let noun = NOUNS[usize::from(bytes[1]) % NOUNS.len()];
    let suffix: String = bytes[2..]
        .iter()
        .map(|byte| std::char::from_digit(u32::from(byte % 16), 16).unwrap_or('0'))
        .collect();
    Ok(prefixed(prefix, &format!("{adjective}-{noun}-{suffix}")))
}

/// Read a pipe to EOF, or keep at most `limit` bytes and report that more
/// followed. Closing the pipe after the limit makes a huge writer stop instead
/// of blocking on output nobody will read.
fn read_output(mut pipe: impl Read, limit: Option<usize>) -> (Vec<u8>, bool) {
    let mut bytes = Vec::new();
    match limit {
        Some(limit) => {
            let _ = pipe
                .by_ref()
                .take(limit.saturating_add(1) as u64)
                .read_to_end(&mut bytes);
            let truncated = bytes.len() > limit;
            bytes.truncate(limit);
            (bytes, truncated)
        }
        None => {
            let _ = pipe.read_to_end(&mut bytes);
            (bytes, false)
        }
    }
}

enum RunOutcome {
    Completed { output: Output, truncated: bool },
    TimedOut,
}

/// Run `command` with piped output until it exits or `timeout` passes,
/// keeping at most `stdout_limit` bytes of standard output.
///
/// Reading both pipes on their own threads keeps a chatty command from
/// filling a pipe buffer and waiting for a reader that is itself waiting for
/// the command to exit. A timeout kills the process and reports it instead of
/// blocking; the reader threads end with the pipes.
fn run_command_limited(
    command: &mut Command,
    timeout: Duration,
    stdout_limit: Option<usize>,
    stdin: &[u8],
) -> std::io::Result<RunOutcome> {
    let mut child = command
        .stdin(if stdin.is_empty() {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut pipe) = child.stdin.take() {
        let stdin = stdin.to_vec();
        // Git answers while it still reads. A write that fails is git ending early, which
        // its status says.
        thread::spawn(move || pipe.write_all(&stdin));
    }
    let stdout = child.stdout.take().expect("stdout was piped");
    let stderr = child.stderr.take().expect("stderr was piped");
    let stdout_reader = thread::spawn(move || read_output(stdout, stdout_limit));
    let stderr_reader = thread::spawn(move || read_output(stderr, None));
    let deadline = Instant::now() + timeout;
    let mut pause = FIRST_PAUSE;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(RunOutcome::TimedOut);
                }
                thread::sleep((deadline - now).min(pause));
                pause = (pause * 2).min(LONGEST_PAUSE);
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        }
    };
    let (stdout, truncated) = stdout_reader.join().unwrap_or_default();
    let (stderr, _) = stderr_reader.join().unwrap_or_default();
    Ok(RunOutcome::Completed {
        output: Output {
            status,
            stdout,
            stderr,
        },
        truncated,
    })
}

/// The git to run in `dir`, by its full path, for a command line that runs elsewhere.
fn program(dir: &Path) -> String {
    let found = HostGit::at(dir).command(std::iter::empty::<&str>());
    found
        .ok()
        .and_then(|git| git.get_program().to_str().map(str::to_owned))
        .unwrap_or_else(|| "git".to_owned())
}

/// Why `path` could not be written.
fn unwritable(path: &Path, error: &std::io::Error) -> Refusal {
    Refusal::new(format!("could not write {}: {error}", path.display()))
}

/// Make the folder `path`, and what leads to it, for the owner alone.
fn private_dir(path: &Path) -> Result<(), Refusal> {
    files::private_dir(path).map_err(|error| unwritable(path, &error))
}

/// What a git invocation runs with besides its arguments.
#[derive(Clone, Copy, Default)]
struct With<'a> {
    /// Options that come before the subcommand, such as `-c key=value`.
    settings: &'a [String],
    /// What the environment says besides what it always does.
    env: &'a [(&'a str, &'a str)],
    /// How many bytes of standard output to keep.
    stdout_limit: Option<usize>,
    /// What it reads.
    stdin: &'a [u8],
    /// How long it may take, when that is less than usual.
    limit: Option<Duration>,
}

/// Make the folder at `dir` a repository, without a commit.
pub fn init(dir: &Path) -> Result<(), Refusal> {
    run_git(dir, &["init", "--quiet"])?
        .map(drop)
        .map_err(Refusal::new)
}

/// Run `git -C <dir> <args>`: the outer error is git not running at all, the
/// inner one is git's own refusal, by the line that says why. The flag is whether
/// the output was cut off.
///
/// With a `stdout_limit`, reaching the limit counts as success even when closing
/// the pipe made git fail, because the partial output is what was asked for.
///
/// git is run as [`HostGit`] runs it, with `dir` alone deciding which repository is meant
/// and no lock taken just to look. It has no network unless `with.env` leaves open that
/// it may fetch.
fn run_git_with(
    dir: &Path,
    args: &[&str],
    with: With<'_>,
) -> Result<Result<(Vec<u8>, bool), String>, Refusal> {
    let settings = with.settings.iter().map(String::as_str);
    let all: Vec<&str> = settings.chain(args.iter().copied()).collect();
    let mut command = HostGit::at(dir)
        .command(all)
        .map_err(|missing| Refusal::hinted(missing.to_string(), missing.hint()))?;
    if !with
        .env
        .iter()
        .any(|(name, _)| *name == "GIT_NO_LAZY_FETCH")
    {
        // Nothing the repository names connects, so git may fetch what it lacks.
        command.env_remove("GIT_NO_LAZY_FETCH");
        match std::env::var_os("GIT_ALLOW_PROTOCOL") {
            Some(allowed) => command.env("GIT_ALLOW_PROTOCOL", allowed),
            None => command.env_remove("GIT_ALLOW_PROTOCOL"),
        };
    }
    command.envs(with.env.iter().copied());
    let limit = with.limit.unwrap_or(GIT_TIMEOUT);
    finished_within(limit, &mut command, args, with.stdout_limit, with.stdin)
}

/// Run `command`, a git with `args` that reads `stdin`: see [`run_git_with`].
fn finished(
    command: &mut Command,
    args: &[&str],
    stdout_limit: Option<usize>,
    stdin: &[u8],
) -> Result<Result<(Vec<u8>, bool), String>, Refusal> {
    finished_within(GIT_TIMEOUT, command, args, stdout_limit, stdin)
}

fn finished_within(
    limit: Duration,
    command: &mut Command,
    args: &[&str],
    stdout_limit: Option<usize>,
    stdin: &[u8],
) -> Result<Result<(Vec<u8>, bool), String>, Refusal> {
    let run = run_command_limited(command, limit, stdout_limit, stdin);
    let (output, truncated) = match run {
        Ok(RunOutcome::Completed { output, truncated }) => (output, truncated),
        Ok(RunOutcome::TimedOut) => {
            return Err(Refusal::hinted(
                "git did not finish in time",
                "a git lock or a slow filesystem may be holding it; check the repository and try again",
            ));
        }
        Err(error) => {
            return Err(if error.kind() == std::io::ErrorKind::NotFound {
                Refusal::hinted("git is not installed", "install git and put it on PATH")
            } else {
                Refusal::new(format!("could not run git: {error}"))
            });
        }
    };
    if output.status.success() || truncated {
        return Ok(Ok((output.stdout, truncated)));
    }
    Ok(Err(format!(
        "git {} failed: {}",
        args.first().unwrap_or(&""),
        reason(&String::from_utf8_lossy(&output.stderr))
    )))
}

/// The line of what git printed that says why it failed: the first it marked as an
/// error, else the first there is.
fn reason(printed: &str) -> &str {
    let mut lines = printed.lines().filter(|line| !line.trim().is_empty());
    let marked = |line: &&str| line.starts_with("fatal: ") || line.starts_with("error: ");
    lines
        .clone()
        .find(marked)
        .or_else(|| lines.next())
        .unwrap_or("it gave no reason")
        .trim_start_matches("fatal: ")
        .trim_start_matches("error: ")
        .trim()
}

/// Run `git -C <dir> <args>`, which only reads refs, commits, and settings: the outer error
/// is git not running at all, the inner one is git's own refusal, by the line that says why.
fn run_git(dir: &Path, args: &[&str]) -> Result<Result<String, String>, Refusal> {
    run_git_in(dir, args, &guard::reading(), None).map(|result| result.map(|(output, _)| output))
}

/// Run `git -C <dir> <args>` with `env`, and give what it printed as text.
fn run_git_in(
    dir: &Path,
    args: &[&str],
    env: &[(String, String)],
    stdout_limit: Option<usize>,
) -> Result<Result<(String, bool), String>, Refusal> {
    let with = With {
        env: &guard::borrowed(env),
        stdout_limit,
        ..With::default()
    };
    run_git_with(dir, args, with).map(|result| {
        result.map(|(output, cut)| (String::from_utf8_lossy(&output).into_owned(), cut))
    })
}

/// Run `git -C <dir> <args>` and return its standard output, or a refusal
/// carrying what git said.
fn git(dir: &Path, args: &[&str]) -> Result<String, Refusal> {
    run_git(dir, args)?.map_err(Refusal::new)
}

/// [`git`] for a command that compares the working tree's files, removes them, or changes
/// what a hook hears of.
fn git_guarded(dir: &Path, args: &[&str], guard: &Guard) -> Result<String, Refusal> {
    let run = run_git_in(dir, args, &guard.env, None)?;
    run.map(|(output, _)| output).map_err(Refusal::new)
}

/// [`git_guarded`] for a command that writes the working tree's files.
fn git_writing(dir: &Path, args: &[&str]) -> Result<String, Refusal> {
    let guard = Guard::of(&[dir])?;
    guard.can_write(dir)?;
    git_guarded(dir, args, &guard)
}

/// Whether `git -C <dir> <args>` succeeds, for questions whose answer is the
/// exit status.
fn git_ok(dir: &Path, args: &[&str]) -> Result<bool, Refusal> {
    Ok(run_git(dir, args)?.is_ok())
}

/// A worktree [`add`] created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Created {
    /// Where it is.
    pub path: PathBuf,
    /// The branch it is on: its directory below the repository's.
    pub branch: String,
    /// The commit it branched from, abbreviated.
    pub base: String,
    /// What it was asked to start from, or else what the source checkout was on: its
    /// branch, or `detached`.
    pub from: String,
    /// Whether the source checkout had uncommitted changes to tracked files,
    /// which stay there and are not in the new worktree.
    pub left_changes: bool,
}

/// Create a worktree of `source`'s repository at `<root>/<repo>/<branch>` on a
/// new branch from `source`'s HEAD, marked in git config as one of Servo's.
///
/// The branch is `name` under `prefix` ([`prefixed`]). With no `name`, one is
/// drawn ([`drawn_name`]), trying again while the drawn one is taken.
///
/// # Errors
///
/// `source` is not in a git checkout or has no commit yet, the name is invalid or
/// its path or branch is taken, or git refused.
pub fn add(
    source: &Path,
    root: &Path,
    name: Option<&str>,
    prefix: &str,
) -> Result<Created, Refusal> {
    add_from(source, root, name, prefix, None)
}

/// [`add`], on a new branch from `base`, a branch, tag, or commit the repository already
/// has. Nothing is fetched. `None` is `source`'s HEAD.
///
/// # Errors
///
/// As for [`add`], and `base` names no commit the repository has.
pub fn add_from(
    source: &Path,
    root: &Path,
    name: Option<&str>,
    prefix: &str,
    base: Option<&str>,
) -> Result<Created, Refusal> {
    let _busy = ACTIVITY.adding();
    let checkout = checkout_of(source)?;
    let from = base;
    let base = match from {
        Some(named) => named_commit(source, named)?,
        None => head_commit(&checkout, git(source, HEAD_COMMIT))?,
    };
    let group = root.join(checkout.repo_name());
    let (path, branch) = match name {
        Some(name) => {
            validate_name(name)?;
            let branch = prefixed(prefix, name);
            let path = group.join(&branch);
            if path.exists() {
                return Err(Refusal::hinted(
                    format!("{} already exists", path.display()),
                    "choose another name",
                ));
            }
            if branch_exists(source, &branch)? {
                return Err(Refusal::hinted(
                    format!("branch {branch} already exists"),
                    "choose another name",
                ));
            }
            (path, branch)
        }
        None => free_name(source, &group, prefix)?,
    };
    // `path` may sit a `prefix` segment deeper than `group`, so its own parent,
    // not `group`, is what has to exist before git creates the leaf itself.
    let parent = path.parent().unwrap_or(&group);
    no_link_on_the_way(&path, Some(root), &checkout)?;
    fs::create_dir_all(parent)
        .map_err(|error| Refusal::new(format!("could not create {}: {error}", parent.display())))?;
    // Read before `git worktree add` runs, which is the one step this can
    // cleanly retry: a failure here leaves nothing behind for a caller to roll
    // back, where a failure after the checkout existed would.
    let short = git(source, &["rev-parse", "--short", &base])?
        .trim()
        .to_owned();
    let left_changes = !dirty_files(source, false)?.is_empty();
    let target = path.to_string_lossy().into_owned();
    git_writing(
        source,
        &[
            "worktree", "add", "--quiet", "-b", &branch, "--", &target, &base,
        ],
    )?;
    // Marked only once this call has made the branch, so one that loses a race
    // for the name never touches the winner's mark.
    if let Err(refusal) = git(source, &["config", &marker(&branch), &branch]) {
        let _ = remove(source, &path, false);
        let _ = delete_branch(source, &branch);
        return Err(refusal);
    }
    Ok(Created {
        path: fs::canonicalize(&path).unwrap_or(path),
        branch,
        base: short,
        from: from
            .or(checkout.branch())
            .map_or_else(|| "detached".to_owned(), str::to_owned),
        left_changes,
    })
}

/// The checkout `source` is in, or why there is none to make a worktree of.
fn checkout_of(source: &Path) -> Result<Checkout, Refusal> {
    Checkout::detect(source).ok_or_else(|| {
        Refusal::hinted(
            format!("{} is not in a git checkout", source.display()),
            "run it in a git repository, or without a worktree",
        )
    })
}

/// What asks git for the commit `HEAD` is at.
const HEAD_COMMIT: &[&str] = &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];

/// The commit `checkout` is at, from what [`HEAD_COMMIT`] `said` there.
fn head_commit(checkout: &Checkout, said: Result<String, Refusal>) -> Result<String, Refusal> {
    match said {
        Ok(sha) => Ok(sha.trim().to_owned()),
        // A branch with no commit yet is the one case this falls back from; any
        // other failure (a detached HEAD, which already names a commit, or a HEAD
        // this could not even parse) is a real problem to report, not a reason to
        // claim the repository has no commit when it may have plenty.
        Err(_) if matches!(checkout.head, Some(Head::Branch(_))) => Err(Refusal::hinted(
            format!("{} has no commit to branch from", checkout.root.display()),
            "commit something first",
        )),
        Err(refusal) => Err(refusal),
    }
}

/// The commit `named` is, when the repository `source` is in has it.
fn named_commit(source: &Path, named: &str) -> Result<String, Refusal> {
    // No ref starts with a dash, which git would read as an option.
    let said = if named.starts_with('-') {
        None
    } else {
        let commit = format!("{named}^{{commit}}");
        run_git(source, &["rev-parse", "--verify", "--quiet", &commit])?.ok()
    };
    said.map(|sha| sha.trim().to_owned()).ok_or_else(|| {
        Refusal::hinted(
            format!("git knows no branch, tag, or commit {named} here"),
            "check the name, or run git fetch first: servo does not fetch",
        )
    })
}

fn free_name(source: &Path, group: &Path, prefix: &str) -> Result<(PathBuf, String), Refusal> {
    for _ in 0..RANDOM_NAME_TRIES {
        let branch = drawn_name(prefix)?;
        let path = group.join(&branch);
        if !path.exists() && !branch_exists(source, &branch)? {
            return Ok((path, branch));
        }
    }
    Err(Refusal::hinted(
        format!("no free worktree name under {}", group.display()),
        "name the worktree yourself",
    ))
}

/// The config key that marks `branch` as one Servo created, holding the branch's
/// own name: `git branch -c` and `-m` carry the key to another name, which the
/// value then no longer matches. git removes it with the branch.
fn marker(branch: &str) -> String {
    format!("branch.{branch}.servo")
}

/// Whether Servo created `branch`, so removing its worktree may delete it.
///
/// # Errors
///
/// git could not be run at all.
pub fn is_servo_branch(dir: &Path, branch: &str) -> Result<bool, Refusal> {
    if branch.starts_with(LEGACY_BRANCH_PREFIX) {
        return Ok(true);
    }
    Ok(run_git(dir, &["config", "--get", &marker(branch)])?
        .is_ok_and(|value| value.trim_end_matches('\n') == branch))
}

pub(crate) fn branch_exists(dir: &Path, branch: &str) -> Result<bool, Refusal> {
    git_ok(
        dir,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            "--",
            &format!("refs/heads/{branch}"),
        ],
    )
}

/// One worktree of a repository, as `git worktree list` reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Where it is.
    pub path: PathBuf,
    /// The branch it has checked out, when it is on one.
    pub branch: Option<String>,
    /// The commit it is at, when it has one.
    pub head: Option<String>,
    /// Whether it is the repository's main checkout (git lists that one first).
    pub main: bool,
    /// Whether it is a bare repository rather than a working tree.
    pub bare: bool,
    /// Why it is locked, when it is: git refuses to remove it, forced or not.
    /// Empty when the lock was given no reason.
    pub locked: Option<String>,
}

/// Every worktree of the repository `dir` is in, the main checkout first.
///
/// Read with `-z`: without it, git quotes a path that holds an unusual
/// character, and a parser that treats the quoted text as the path itself
/// would read that worktree wrong. With `-z`, fields are NUL-terminated and
/// never quoted, and an extra NUL ends each worktree's block in place of the
/// blank line the line-based form uses.
///
/// # Errors
///
/// `dir` is not in a repository, or git refused.
pub fn list(dir: &Path) -> Result<Vec<Entry>, Refusal> {
    git(dir, LIST).map(|out| parse_entries(&out))
}

/// What asks git for the worktrees [`parse_entries`] reads.
const LIST: &[&str] = &["worktree", "list", "--porcelain", "-z"];

fn parse_entries(out: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut entry = Entry {
        path: PathBuf::new(),
        branch: None,
        head: None,
        main: true,
        bare: false,
        locked: None,
    };
    let mut started = false;
    for field in out.split('\0') {
        if field.is_empty() {
            if started {
                entries.push(entry);
                entry = Entry {
                    path: PathBuf::new(),
                    branch: None,
                    head: None,
                    main: false,
                    bare: false,
                    locked: None,
                };
                started = false;
            }
            continue;
        }
        started = true;
        if let Some(path) = field.strip_prefix("worktree ") {
            let path = PathBuf::from(path);
            entry.path = fs::canonicalize(&path).unwrap_or(path);
        } else if let Some(head) = field.strip_prefix("HEAD ") {
            entry.head = Some(head.to_owned());
        } else if let Some(branch) = field.strip_prefix("branch ") {
            entry.branch = Some(
                branch
                    .strip_prefix("refs/heads/")
                    .unwrap_or(branch)
                    .to_owned(),
            );
        } else if field == "bare" {
            entry.bare = true;
        } else if field == "locked" {
            entry.locked = Some(String::new());
        } else if let Some(reason) = field.strip_prefix("locked ") {
            entry.locked = Some(reason.to_owned());
        }
    }
    entries
}

/// Has git not look at the files of a repository inside this one: that runs another git there,
/// with the configuration it finds. A new commit in one still counts. It is an option because
/// `.gitmodules` outranks the setting.
const SUBMODULES: &str = "--ignore-submodules=dirty";

/// The changed files in `dir`'s working tree, as `git status --porcelain` lines.
///
/// With `untracked`, files git does not track yet count too. Ignored files
/// never count here: switching branches never touches them, and whether git
/// removes them with a worktree is a separate question for [`changes`].
/// Without `untracked`, only changes to tracked files count.
///
/// # Errors
///
/// `dir` is not in a working tree, or git refused.
pub fn dirty_files(dir: &Path, untracked: bool) -> Result<Vec<String>, Refusal> {
    let untracked = if untracked {
        "--untracked-files=all"
    } else {
        "--untracked-files=no"
    };
    let args = ["status", "--porcelain=v1", untracked, SUBMODULES];
    Ok(git_guarded(dir, &args, &Guard::of(&[dir])?)?
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .collect())
}

/// A working tree's changes, with ignored entries counted separately.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Modified and untracked entries, as `git status --porcelain` lines.
    pub dirty: Vec<String>,
    /// How many modified or untracked entries git reported. When [`Self::truncated`]
    /// is true this is a lower bound.
    pub dirty_count: usize,
    /// How many ignored entries git reported. When [`Self::truncated`]
    /// is true this is a lower bound.
    pub ignored_count: usize,
    /// Whether git's status output was cut off at [`STATUS_OUTPUT_LIMIT`].
    pub truncated: bool,
}

/// The working tree's modified, untracked, and ignored entries.
///
/// `--ignored=matching` names an ignored directory once instead of listing
/// every file under it, and [`STATUS_OUTPUT_LIMIT`] bounds everything else a
/// huge checkout can list. Ignored entries are counted apart from the changes
/// that block removal, even though `git worktree remove` deletes them too.
///
/// # Errors
///
/// `dir` is not in a working tree, or git refused.
pub fn changes(dir: &Path) -> Result<Changes, Refusal> {
    let (output, truncated) = run_git_in(
        dir,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored=matching",
            SUBMODULES,
        ],
        &Guard::of(&[dir])?.env,
        Some(STATUS_OUTPUT_LIMIT),
    )?
    .map_err(Refusal::new)?;
    Ok(parse_changes(&output, truncated))
}

/// One entry git reports as not committed, with the size and modification time
/// of what it names, or `None` when there is nothing there to read.
pub type Uncommitted = (String, Option<(u64, SystemTime)>);

/// What the worktree at `path` holds that a forced removal would delete. Equal
/// answers mean it would delete what was there when the first was taken: a file
/// added, removed, or written since then changes one.
///
/// # Errors
///
/// `path` is not a working tree git can read.
pub fn uncommitted(path: &Path) -> Result<Vec<Uncommitted>, Refusal> {
    Ok(changes(path)?
        .dirty
        .into_iter()
        .map(|line| {
            let stamp = line
                .get(3..)
                .and_then(|name| fs::symlink_metadata(path.join(name)).ok())
                .and_then(|metadata| Some((metadata.len(), metadata.modified().ok()?)));
            (line, stamp)
        })
        .collect())
}

/// Split NUL-terminated porcelain output into ignored and changed entries.
///
/// A rename or copy carries its original path as the next NUL-terminated
/// field; that field is part of the entry, not a second change.
fn parse_changes(output: &str, truncated: bool) -> Changes {
    let mut changes = Changes {
        truncated,
        ..Changes::default()
    };
    let mut rest = output.as_bytes();
    while let Some(end) = rest.iter().position(|byte| *byte == 0) {
        let entry = &rest[..end];
        rest = &rest[end + 1..];
        if entry.is_empty() {
            continue;
        }
        if entry.starts_with(b"!! ") {
            changes.ignored_count += 1;
            continue;
        }
        if entry.len() < 3 {
            changes.truncated = true;
            continue;
        }
        changes.dirty_count += 1;
        changes
            .dirty
            .push(String::from_utf8_lossy(entry).into_owned());
        if entry[..2].contains(&b'R') || entry[..2].contains(&b'C') {
            if let Some(end) = rest.iter().position(|byte| *byte == 0) {
                rest = &rest[end + 1..];
            } else {
                changes.truncated = true;
                break;
            }
        }
    }
    if !rest.is_empty() {
        changes.truncated = true;
    }
    changes
}

/// The upstream `dir`'s current branch tracks, such as `origin/main`.
///
/// # Errors
///
/// git could not be run at all.
pub fn upstream(dir: &Path) -> Result<Option<String>, Refusal> {
    upstream_of(dir, "")
}

/// What `branch` tracks, or what the branch of `dir` does when it is empty.
pub(crate) fn upstream_of(dir: &Path, branch: &str) -> Result<Option<String>, Refusal> {
    Ok(run_git(
        dir,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "--verify",
            "--end-of-options",
            &format!("{branch}@{{u}}"),
        ],
    )?
    .ok()
    .map(|upstream| upstream.trim().to_owned())
    .filter(|upstream| !upstream.is_empty()))
}

/// The commits on `branch` that `git branch -d` would refuse to drop, one
/// `<sha> <subject>` line each: those its upstream does not reach, or, with no
/// upstream, those the main checkout's HEAD does not reach.
///
/// # Errors
///
/// The branch does not exist, or git refused.
pub fn unmerged(main: &Path, branch: &str) -> Result<Vec<String>, Refusal> {
    let base = upstream_of(main, branch)?.unwrap_or_else(|| "HEAD".to_owned());
    Ok(git(
        main,
        &[
            "log",
            "--oneline",
            "--no-decorate",
            "--end-of-options",
            branch,
            &format!("^{base}"),
            "--",
        ],
    )?
    .lines()
    .map(str::to_owned)
    .collect())
}

/// The commits reachable from `commit` that the main checkout's HEAD does not
/// reach: what a detached worktree at `commit` would lose if removed, since
/// nothing names it once the worktree is gone.
///
/// # Errors
///
/// `commit` does not exist, or git refused.
pub fn unreachable_from_main(main: &Path, commit: &str) -> Result<Vec<String>, Refusal> {
    Ok(git(
        main,
        &[
            "log",
            "--oneline",
            "--no-decorate",
            "--end-of-options",
            commit,
            "^HEAD",
            "--",
        ],
    )?
    .lines()
    .map(str::to_owned)
    .collect())
}

/// Remove the worktree at `path`. Without `force`, git refuses one with
/// uncommitted changes or untracked files; with it, they are deleted too. A
/// locked worktree is refused either way.
///
/// # Errors
///
/// git refused.
pub fn remove(main: &Path, path: &Path, force: bool) -> Result<(), Refusal> {
    let _busy = ACTIVITY.removing();
    // Git compares the files there as it is configured there.
    let there = path.is_dir().then_some(path);
    let looked: Vec<&Path> = std::iter::once(main).chain(there).collect();
    let guard = Guard::of(&looked)?;
    let path = path.to_string_lossy();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.extend(["--", &path]);
    git_guarded(main, &args, &guard).map(|_| ())
}

/// Delete `branch` with `git branch -d`, which refuses a branch with commits
/// nothing else reaches. `Ok(Some(why))` is git's refusal, so the branch was kept.
///
/// # Errors
///
/// git could not be run at all.
pub fn delete_branch(main: &Path, branch: &str) -> Result<Option<String>, Refusal> {
    let guard = Guard::of(&[main])?;
    let args = ["branch", "-d", "--", branch];
    Ok(run_git_in(main, &args, &guard.env, None)?.err())
}

/// What [`switch`] settled on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Switched {
    /// The branch now checked out.
    pub branch: String,
    /// Whether the branch was created by the switch.
    pub created: bool,
    /// Whether the checkout was already on it, so nothing changed.
    pub unchanged: bool,
    /// The upstream it tracks, if any.
    pub upstream: Option<String>,
}

/// A branch [`switch`] could go to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    /// The name [`switch`] takes.
    pub name: String,
    /// Whether only `origin` has it.
    pub remote: bool,
    /// How long ago its last commit was made, in git's words.
    pub age: String,
}

/// The branches `dir`'s checkout could switch to, the newest commit first: the local ones
/// that no checkout is on, this one included, and those only `origin` has.
///
/// # Errors
///
/// `dir` is not in a repository, or git refused.
pub fn branches(dir: &Path) -> Result<Vec<Branch>, Refusal> {
    let out = git(
        dir,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%00%(symref)%00%(worktreepath)%00%(committerdate:relative)",
            "refs/heads",
            "refs/remotes/origin",
        ],
    )?;
    // The name git gives a ref cannot hold a line break; a path can, and then its row is
    // not read, which only leaves out a branch that is not offered anyway.
    let refs: Vec<[&str; 4]> = out
        .lines()
        .filter_map(|line| line.split('\0').collect::<Vec<_>>().try_into().ok())
        .collect();
    let local: HashSet<&str> = refs
        .iter()
        .filter_map(|[name, ..]| name.strip_prefix("refs/heads/"))
        .collect();
    Ok(refs
        .iter()
        .filter(|[_, symref, worktree, _]| symref.is_empty() && worktree.is_empty())
        .filter_map(|[name, _, _, age]| {
            let (name, remote) = match name.strip_prefix("refs/heads/") {
                Some(name) => (name, false),
                None => (name.strip_prefix("refs/remotes/origin/")?, true),
            };
            (!remote || !local.contains(name)).then(|| Branch {
                name: name.to_owned(),
                remote,
                age: (*age).to_owned(),
            })
        })
        .collect())
}

/// Whether [`switch`] would find `name`, as a local branch or as one of `origin`.
///
/// # Errors
///
/// git could not be run.
pub fn has_branch(dir: &Path, name: &str) -> Result<bool, Refusal> {
    let remote = format!("refs/remotes/origin/{name}");
    let of_origin = ["show-ref", "--verify", "--quiet", "--", &remote];
    Ok(branch_exists(dir, name)? || git_ok(dir, &of_origin)?)
}

/// Make the branch `name` where `dir`'s checkout is, and have it on that. What is not
/// committed stays as it is.
///
/// # Errors
///
/// `name` is not a valid branch name or there is one already, or git refused.
pub fn create(dir: &Path, name: &str) -> Result<(), Refusal> {
    // Unlike with `--branch`, one that stands for another branch is no name.
    if name.starts_with('-') || !git_ok(dir, &["check-ref-format", &format!("refs/heads/{name}")])?
    {
        return Err(Refusal::new(format!("{name} is not a valid branch name")));
    }
    if has_branch(dir, name)? {
        return Err(Refusal::hinted(
            format!("there is a branch {name} already"),
            "choose another name, or switch to it",
        ));
    }
    git_writing(dir, &["switch", "--quiet", "--no-track", "-c", name, "--"]).map(drop)
}

/// Switch `dir`'s checkout to `name` in place: the local branch, else
/// `origin/<name>` with tracking, else a new branch from HEAD.
///
/// # Errors
///
/// `name` is not a valid branch name, tracked files have uncommitted changes
/// (named in the refusal), another worktree has the branch checked out, or git
/// refused.
pub fn switch(dir: &Path, name: &str) -> Result<Switched, Refusal> {
    // As in [`create`]: one that stands for another branch is no name.
    if name.starts_with('-') || !git_ok(dir, &["check-ref-format", &format!("refs/heads/{name}")])?
    {
        return Err(Refusal::new(format!("{name} is not a valid branch name")));
    }
    let checkout = Checkout::detect(dir)
        .ok_or_else(|| Refusal::new(format!("{} is not in a git checkout", dir.display())))?;
    if checkout.branch() == Some(name) {
        return Ok(Switched {
            branch: name.to_owned(),
            created: false,
            unchanged: true,
            upstream: upstream(dir)?,
        });
    }
    if let Some(other) = list(dir)?
        .into_iter()
        .find(|entry| entry.branch.as_deref() == Some(name) && entry.path != checkout.root)
    {
        return Err(Refusal::blocked_worktree(
            format!("{name} is checked out in {}", other.path.display()),
            "a branch can be checked out in one worktree at a time",
            other.path,
        ));
    }
    let dirty = dirty_files(dir, false)?;
    if !dirty.is_empty() {
        return Err(Refusal::hinted(
            format!(
                "uncommitted changes would be stranded: {}",
                dirty
                    .iter()
                    .map(|line| line.get(3..).unwrap_or(line))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            "commit or stash them first",
        ));
    }
    let created = if branch_exists(dir, name)? {
        git_writing(dir, &["switch", "--quiet", "--", name])?;
        false
    } else if git_ok(
        dir,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            "--",
            &format!("refs/remotes/origin/{name}"),
        ],
    )? {
        git_writing(
            dir,
            &[
                "switch",
                "--quiet",
                "--track",
                "--",
                &format!("origin/{name}"),
            ],
        )?;
        true
    } else {
        git_writing(dir, &["switch", "--quiet", "-c", name, "--"])?;
        true
    };
    Ok(Switched {
        branch: name.to_owned(),
        created,
        unchanged: false,
        upstream: upstream(dir)?,
    })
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
