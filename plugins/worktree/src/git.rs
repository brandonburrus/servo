//! What a directory's git checkout is, and the git operations worktrees need.
//!
//! Detection reads files only and starts no process, so a listing can ask it of
//! every session it prints. Everything that changes a repository runs the `git`
//! binary, because git owns the rules for its own data and a second
//! implementation of them would drift.

pub mod agent;

use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// The prefix of every branch Servo creates for a worktree.
pub const BRANCH_PREFIX: &str = "servo/";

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

/// How often a running git process is checked against [`GIT_TIMEOUT`].
const GIT_POLL_INTERVAL: Duration = Duration::from_millis(10);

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
    fn new(problem: impl Into<String>) -> Self {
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
            let pointer = fs::read_to_string(&dot_git).ok()?;
            let target = pointer.trim().strip_prefix("gitdir:")?.trim();
            absolute(root, Path::new(target))
        } else {
            return None;
        };
        if !git_dir.is_dir() {
            return None;
        }
        let common_dir = fs::read_to_string(git_dir.join("commondir"))
            .ok()
            .map_or_else(
                || git_dir.clone(),
                |common| absolute(&git_dir, Path::new(common.trim())),
            );
        let common_dir = fs::canonicalize(&common_dir).unwrap_or(common_dir);
        let head = fs::read_to_string(git_dir.join("HEAD"))
            .ok()
            .and_then(|head| parse_head(&head));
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

/// The branch `dir`'s checkout is on, for a listing.
#[must_use]
pub fn branch_at(dir: &Path) -> Option<String> {
    Checkout::detect(dir)?.branch().map(str::to_owned)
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
/// with a letter or digit, at most 48 characters, and a valid branch name once
/// `servo/` is put in front of it.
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
        return refuse("it has a character outside the allowed set");
    }
    // The rules of `git check-ref-format` the allowed set does not already rule out.
    if name.contains("..") || name.ends_with('.') || name.ends_with(".lock") {
        return refuse("git does not accept it as a branch name");
    }
    Ok(())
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
    let name = format!("{adjective}-{noun}-{suffix}");
    Ok(match prefix {
        "" => name,
        prefix => format!("{prefix}/{name}"),
    })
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
) -> std::io::Result<RunOutcome> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().expect("stdout was piped");
    let stderr = child.stderr.take().expect("stderr was piped");
    let stdout_reader = thread::spawn(move || read_output(stdout, stdout_limit));
    let stderr_reader = thread::spawn(move || read_output(stderr, None));
    let deadline = Instant::now() + timeout;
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
                thread::sleep((deadline - now).min(GIT_POLL_INTERVAL));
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

/// What a git invocation runs with besides its arguments.
#[derive(Clone, Copy, Default)]
struct With<'a> {
    /// Options that come before the subcommand, such as `-c key=value`.
    settings: &'a [String],
    /// What the environment says besides what it always does.
    env: &'a [(&'a str, &'a str)],
    /// How many bytes of standard output to keep.
    stdout_limit: Option<usize>,
}

/// Run `git -C <dir> <args>`: the outer error is git not running at all, the
/// inner one is git's own refusal, by the line that says why. The flag is whether
/// the output was cut off.
///
/// With a `stdout_limit`, reaching the limit counts as success even when closing
/// the pipe made git fail, because the partial output is what was asked for.
///
/// The environment variables that would point git at some other repository are
/// removed, so the directory alone decides which repository is meant, and the
/// locale is fixed so the messages read back are the ones these parsers expect.
fn run_git_with(
    dir: &Path,
    args: &[&str],
    with: With<'_>,
) -> Result<Result<(Vec<u8>, bool), String>, Refusal> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args(with.settings)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_NAMESPACE")
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(with.env.iter().copied());
    let run = run_command_limited(&mut command, GIT_TIMEOUT, with.stdout_limit);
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

/// Run `git -C <dir> <args>`: the outer error is git not running at all, the
/// inner one is git's own refusal, by the line that says why.
fn run_git(dir: &Path, args: &[&str]) -> Result<Result<String, String>, Refusal> {
    run_git_with(dir, args, With::default())
        .map(|result| result.map(|(output, _)| String::from_utf8_lossy(&output).into_owned()))
}

/// Run `git -C <dir> <args>` and return its standard output, or a refusal
/// carrying what git said.
fn git(dir: &Path, args: &[&str]) -> Result<String, Refusal> {
    run_git(dir, args)?.map_err(Refusal::new)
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
    /// The branch it is on: `servo/<name>`.
    pub branch: String,
    /// The commit it branched from, abbreviated.
    pub base: String,
    /// What the source checkout was on: its branch, or `detached`.
    pub from: String,
    /// Whether the source checkout had uncommitted changes to tracked files,
    /// which stay there and are not in the new worktree.
    pub left_changes: bool,
}

/// Create a worktree of `source`'s repository at `<root>/<repo>/<name>` on a
/// new `servo/<name>` branch, from `source`'s HEAD.
///
/// With no `name`, one is drawn under `prefix` ([`drawn_name`]), trying again
/// while the drawn one is taken; an empty `prefix` draws one with no leading
/// segment. A name given explicitly ignores `prefix` entirely.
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
    let checkout = checkout_of(source)?;
    let base = head_commit(&checkout, git(source, HEAD_COMMIT))?;
    let group = root.join(checkout.repo_name());
    let (path, branch) = match name {
        Some(name) => {
            validate_name(name)?;
            // A name equal to the prefix a drawn name is given would make a
            // branch (`servo/<name>`) that every later drawn branch
            // (`servo/<prefix>/<drawn>`) collides with: git refuses a ref that is
            // both a leaf and a directory of other refs.
            if !prefix.is_empty() && name == prefix {
                return Err(Refusal::hinted(
                    format!("{name} is the configured worktree.default_prefix"),
                    "choose a different name, or set worktree.default_prefix to \
                     something else: a name drawn under this prefix would collide \
                     with this branch",
                ));
            }
            let (path, branch) = (group.join(name), format!("{BRANCH_PREFIX}{name}"));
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
    git(
        source,
        &[
            "worktree", "add", "--quiet", "-b", &branch, "--", &target, &base,
        ],
    )?;
    Ok(Created {
        path: fs::canonicalize(&path).unwrap_or(path),
        branch,
        base: short,
        from: checkout
            .branch()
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

fn free_name(source: &Path, group: &Path, prefix: &str) -> Result<(PathBuf, String), Refusal> {
    for _ in 0..RANDOM_NAME_TRIES {
        let name = drawn_name(prefix)?;
        let (path, branch) = (group.join(&name), format!("{BRANCH_PREFIX}{name}"));
        if !path.exists() && !branch_exists(source, &branch)? {
            return Ok((path, branch));
        }
    }
    Err(Refusal::hinted(
        format!("no free worktree name under {}", group.display()),
        "name the worktree yourself",
    ))
}

fn branch_exists(dir: &Path, branch: &str) -> Result<bool, Refusal> {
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
        }
    }
    entries
}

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
    let args: &[&str] = if untracked {
        &["status", "--porcelain=v1", "--untracked-files=all"]
    } else {
        &["status", "--porcelain=v1", "--untracked-files=no"]
    };
    Ok(git(dir, args)?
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
    let (output, truncated) = run_git_with(
        dir,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored=matching",
        ],
        With {
            stdout_limit: Some(STATUS_OUTPUT_LIMIT),
            ..With::default()
        },
    )?
    .map_err(Refusal::new)?;
    Ok(parse_changes(&String::from_utf8_lossy(&output), truncated))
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

fn upstream_of(dir: &Path, branch: &str) -> Result<Option<String>, Refusal> {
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

/// Remove the worktree at `path`, never with `--force`: git refuses one with
/// uncommitted changes or untracked files.
///
/// # Errors
///
/// git refused.
pub fn remove(main: &Path, path: &Path) -> Result<(), Refusal> {
    git(main, &["worktree", "remove", "--", &path.to_string_lossy()]).map(|_| ())
}

/// Delete `branch` with `git branch -d`, which refuses a branch with commits
/// nothing else reaches. `Ok(Some(why))` is git's refusal, so the branch was kept.
///
/// # Errors
///
/// git could not be run at all.
pub fn delete_branch(main: &Path, branch: &str) -> Result<Option<String>, Refusal> {
    Ok(run_git(main, &["branch", "-d", "--", branch])?.err())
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

/// Switch `dir`'s checkout to `name` in place: the local branch, else
/// `origin/<name>` with tracking, else a new branch from HEAD.
///
/// # Errors
///
/// `name` is not a valid branch name, tracked files have uncommitted changes
/// (named in the refusal), another worktree has the branch checked out, or git
/// refused.
pub fn switch(dir: &Path, name: &str) -> Result<Switched, Refusal> {
    if !git_ok(dir, &["check-ref-format", "--branch", name])? {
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
        git(dir, &["switch", "--quiet", "--", name])?;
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
        git(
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
        git(dir, &["switch", "--quiet", "-c", name, "--"])?;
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
