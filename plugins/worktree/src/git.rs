//! What a directory's git checkout is, and the git operations worktrees need.
//!
//! Detection reads files only and starts no process, so a listing can ask it of
//! every session it prints. Everything that changes a repository runs the `git`
//! binary, because git owns the rules for its own data and a second
//! implementation of them would drift.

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
}

impl Refusal {
    fn new(problem: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: None,
        }
    }

    fn hinted(problem: impl Into<String>, hint: impl Into<String>) -> Self {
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
            format!("`{name}` is not a worktree name: {why}"),
            "use lowercase letters, digits, `.`, `_`, and `-`, starting with a letter or digit",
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

/// Run `git -C <dir> <args>`: the outer error is git not running at all, the
/// inner one is git's own refusal, by the first line it wrote.
///
/// With `stdout_limit`, reaching the limit counts as success even when closing
/// the pipe made git fail, because the partial output is what was asked for.
///
/// The environment variables that would point git at some other repository are
/// removed, so the directory alone decides which repository is meant, and the
/// locale is fixed so the messages read back are the ones these parsers expect.
fn run_git_limited(
    dir: &Path,
    args: &[&str],
    stdout_limit: Option<usize>,
) -> Result<Result<(String, bool), String>, Refusal> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_NAMESPACE")
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0");
    let (output, truncated) = match run_command_limited(&mut command, GIT_TIMEOUT, stdout_limit) {
        Ok(RunOutcome::Completed { output, truncated }) => (output, truncated),
        Ok(RunOutcome::TimedOut) => {
            return Err(Refusal::hinted(
                "git did not finish in time",
                "a git lock or a slow filesystem may be holding it; check the repository and try again",
            ));
        }
        Err(error) => {
            return Err(if error.kind() == std::io::ErrorKind::NotFound {
                Refusal::hinted("git is not installed", "install git and put it on `PATH`")
            } else {
                Refusal::new(format!("could not run git: {error}"))
            });
        }
    };
    if output.status.success() || truncated {
        return Ok(Ok((
            String::from_utf8_lossy(&output.stdout).into_owned(),
            truncated,
        )));
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let said = stderr
        .lines()
        .map(|line| {
            line.trim_start_matches("fatal: ")
                .trim_start_matches("error: ")
        })
        .find(|line| !line.trim().is_empty())
        .unwrap_or("it gave no reason")
        .trim()
        .to_owned();
    Ok(Err(format!(
        "git {} failed: {said}",
        args.first().unwrap_or(&"")
    )))
}

/// Run `git -C <dir> <args>`: the outer error is git not running at all, the
/// inner one is git's own refusal, by the first line it wrote.
fn run_git(dir: &Path, args: &[&str]) -> Result<Result<String, String>, Refusal> {
    run_git_limited(dir, args, None).map(|result| result.map(|(output, _)| output))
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
    let checkout = Checkout::detect(source).ok_or_else(|| {
        Refusal::hinted(
            format!("{} is not in a git checkout", source.display()),
            "run it in a git repository, or without a worktree",
        )
    })?;
    let base = match git(
        source,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
    ) {
        Ok(sha) => sha.trim().to_owned(),
        // A branch with no commit yet is the one case this falls back from; any
        // other failure (a detached HEAD, which already names a commit, or a HEAD
        // this could not even parse) is a real problem to report, not a reason to
        // claim the repository has no commit when it may have plenty.
        Err(_) if matches!(checkout.head, Some(Head::Branch(_))) => {
            return Err(Refusal::hinted(
                format!("{} has no commit to branch from", checkout.root.display()),
                "commit something first",
            ));
        }
        Err(refusal) => return Err(refusal),
    };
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
                    format!("`{name}` is the configured `worktree.default_prefix`"),
                    "choose a different name, or set `worktree.default_prefix` to \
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
                    format!("branch `{branch}` already exists"),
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
    let out = git(dir, &["worktree", "list", "--porcelain", "-z"])?;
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
    Ok(entries)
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
    let (output, truncated) = run_git_limited(
        dir,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored=matching",
        ],
        Some(STATUS_OUTPUT_LIMIT),
    )?
    .map_err(Refusal::new)?;
    Ok(parse_changes(&output, truncated))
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
        return Err(Refusal::new(format!("`{name}` is not a valid branch name")));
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
    if let Some(other) = list(dir)?
        .into_iter()
        .find(|entry| entry.branch.as_deref() == Some(name) && entry.path != checkout.root)
    {
        return Err(Refusal::hinted(
            format!("`{name}` is checked out in {}", other.path.display()),
            "a branch can be checked out in one worktree at a time",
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
mod tests {
    use super::testing::{commit, repository, run};
    use super::*;

    fn tree() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().expect("temp");
        let base = fs::canonicalize(temp.path()).expect("canonical");
        let repo = base.join("proj");
        repository(&repo, false);
        let root = base.join("trees");
        (temp, repo, root)
    }

    #[test]
    fn a_main_checkout_is_found_from_a_subdirectory() {
        let (_temp, repo, _) = tree();
        fs::create_dir_all(repo.join("src/deep")).unwrap();
        let checkout = Checkout::detect(&repo.join("src/deep")).expect("checkout");
        assert_eq!(checkout.root, repo);
        assert!(!checkout.is_linked());
        assert_eq!(checkout.main(), Some(repo.clone()));
        assert_eq!(checkout.branch(), Some("main"));
        assert_eq!(checkout.repo_name(), "proj");
        assert_eq!(branch_at(&repo), Some("main".to_owned()));
    }

    #[test]
    fn an_empty_prefix_draws_a_name_with_no_leading_segment() {
        let (_temp, repo, root) = tree();
        let created = add(&repo, &root, None, "").expect("add");
        let leaf = created
            .path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(validate_name(&leaf), Ok(()));
        assert_eq!(created.path, root.join("proj").join(&leaf));
        assert_eq!(created.branch, format!("servo/{leaf}"));
    }

    #[test]
    fn a_directory_outside_any_repository_is_no_checkout() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(Checkout::detect(temp.path()), None);
        assert_eq!(branch_at(temp.path()), None);
    }

    #[test]
    fn a_git_file_pointing_nowhere_is_no_checkout() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join(".git"), "gitdir: /nowhere/at/all\n").unwrap();
        assert_eq!(Checkout::detect(temp.path()), None);
        fs::write(temp.path().join(".git"), "not a pointer\n").unwrap();
        assert_eq!(Checkout::detect(temp.path()), None);
    }

    #[test]
    fn a_linked_worktree_names_its_main_checkout_and_a_detached_head_has_no_branch() {
        let (_temp, repo, root) = tree();
        let created = add(&repo, &root, Some("fix"), "agents").expect("add");
        let checkout = Checkout::detect(&created.path).expect("checkout");
        assert!(checkout.is_linked());
        assert_eq!(checkout.main(), Some(repo.clone()));
        assert_eq!(checkout.branch(), Some("servo/fix"));
        assert_eq!(checkout.repo_name(), "proj");

        run(&created.path, &["switch", "--quiet", "--detach"]);
        let detached = Checkout::detect(&created.path).expect("checkout");
        assert_eq!(detached.branch(), None);
        assert!(matches!(detached.head, Some(Head::Detached(_))));
    }

    #[test]
    fn heads_parse_as_branches_commits_or_nothing() {
        assert_eq!(
            parse_head("ref: refs/heads/a/b\n"),
            Some(Head::Branch("a/b".to_owned()))
        );
        assert_eq!(parse_head("ref: refs/tags/v1"), None);
        assert_eq!(
            parse_head("0123abcd\n"),
            Some(Head::Detached("0123abcd".to_owned()))
        );
        assert_eq!(parse_head(""), None);
        assert_eq!(parse_head("garbage!"), None);
    }

    #[test]
    fn names_follow_the_rules() {
        for good in ["fix", "a", "fix-login.2", "0_x", &"a".repeat(48)] {
            assert_eq!(validate_name(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "-x",
            ".x",
            "Fix",
            "a/b",
            "a b",
            "a..b",
            "a.",
            "a.lock",
            &"a".repeat(49),
        ] {
            assert!(validate_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_drawn_name_is_an_adjective_a_noun_and_three_hex_characters() {
        let name = drawn_name("").unwrap();
        let parts: Vec<&str> = name.split('-').collect();
        assert_eq!(parts.len(), 3, "{name}");
        assert!(ADJECTIVES.contains(&parts[0]), "{name}");
        assert!(NOUNS.contains(&parts[1]), "{name}");
        assert_eq!(parts[2].len(), 3, "{name}");
        assert!(
            parts[2]
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "{name}"
        );
        assert_eq!(validate_name(&name), Ok(()));
        assert_ne!(drawn_name("").unwrap(), drawn_name("").unwrap());
    }

    #[test]
    fn a_drawn_name_is_prefixed_when_a_prefix_is_given_and_bare_when_it_is_empty() {
        assert!(drawn_name("agents").unwrap().starts_with("agents/"));
        assert!(!drawn_name("").unwrap().contains('/'));
    }

    #[test]
    fn the_word_lists_are_the_same_size_so_picking_one_has_no_bias() {
        assert_eq!(ADJECTIVES.len(), 64);
        assert_eq!(NOUNS.len(), 64);
        assert_eq!(
            256 % ADJECTIVES.len(),
            0,
            "a byte mod this count is uniform"
        );
    }

    #[test]
    fn add_creates_a_named_worktree_on_its_own_branch_from_head() {
        let (_temp, repo, root) = tree();
        let head = run(&repo, &["rev-parse", "--short", "HEAD"]);
        let created = add(&repo, &root, Some("fix"), "agents").expect("add");
        assert_eq!(created.path, root.join("proj/fix"));
        assert_eq!(created.branch, "servo/fix");
        assert_eq!(created.base, head.trim());
        assert_eq!(created.from, "main");
        assert!(!created.left_changes);
        assert!(created.path.join("README").is_file());
    }

    #[test]
    fn add_without_a_name_draws_one_under_the_prefix_and_says_changes_stayed_behind() {
        let (_temp, repo, root) = tree();
        fs::write(repo.join("README"), "changed\n").unwrap();
        let created = add(&repo, &root, None, "agents").expect("add");
        let leaf = created
            .path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(validate_name(&leaf), Ok(()));
        assert_eq!(
            created.path.parent().and_then(|parent| parent.file_name()),
            Some(std::ffi::OsStr::new("agents"))
        );
        assert_eq!(created.branch, format!("servo/agents/{leaf}"));
        assert!(created.left_changes);
        // The change stayed in the source; the worktree has the commit.
        assert_eq!(
            fs::read_to_string(created.path.join("README")).unwrap(),
            "hello\n"
        );
    }

    #[test]
    fn add_refuses_what_it_cannot_branch() {
        let (_temp, repo, root) = tree();
        let outside = tempfile::tempdir().unwrap();
        let refused = add(outside.path(), &root, None, "agents").unwrap_err();
        assert!(
            refused.problem.contains("not in a git checkout"),
            "{refused}"
        );

        let empty = repo.parent().unwrap().join("empty");
        repository(&empty, true);
        let refused = add(&empty, &root, None, "agents").unwrap_err();
        assert!(refused.problem.contains("no commit"), "{refused}");

        let refused = add(&repo, &root, Some("Bad"), "agents").unwrap_err();
        assert!(refused.problem.contains("not a worktree name"), "{refused}");
    }

    #[test]
    fn add_refuses_a_taken_path_or_branch() {
        let (_temp, repo, root) = tree();
        add(&repo, &root, Some("fix"), "agents").expect("add");
        let refused = add(&repo, &root, Some("fix"), "agents").unwrap_err();
        assert!(refused.problem.contains("already exists"), "{refused}");

        run(&repo, &["branch", "servo/taken"]);
        let refused = add(&repo, &root, Some("taken"), "agents").unwrap_err();
        assert!(
            refused.problem.contains("branch `servo/taken`"),
            "{refused}"
        );
    }

    #[test]
    fn list_names_the_main_checkout_first_with_each_branch() {
        let (_temp, repo, root) = tree();
        let created = add(&repo, &root, Some("fix"), "agents").expect("add");
        let entries = list(&created.path).expect("list");
        assert_eq!(entries.len(), 2);
        assert!(entries[0].main);
        assert_eq!(entries[0].path, repo);
        assert_eq!(entries[0].branch.as_deref(), Some("main"));
        assert!(!entries[1].main);
        assert_eq!(entries[1].path, created.path);
        assert_eq!(entries[1].branch.as_deref(), Some("servo/fix"));
        assert!(entries[1].head.is_some());
    }

    #[test]
    fn dirty_files_count_untracked_files_only_when_asked() {
        let (_temp, repo, _) = tree();
        assert!(dirty_files(&repo, true).unwrap().is_empty());
        fs::write(repo.join("new"), "x").unwrap();
        assert!(dirty_files(&repo, false).unwrap().is_empty());
        assert_eq!(dirty_files(&repo, true).unwrap(), vec!["?? new".to_owned()]);
        fs::write(repo.join("README"), "edited\n").unwrap();
        assert_eq!(
            dirty_files(&repo, false).unwrap(),
            vec![" M README".to_owned()]
        );
    }

    #[test]
    fn list_reads_a_path_with_a_space_without_quoting_it() {
        let (_temp, repo, root) = tree();
        // A name with a space is not one `add` would ever draw or accept, but
        // plain git has no such rule, and `-z` is what keeps this readable.
        let target = root.join("odd name");
        fs::create_dir_all(&root).unwrap();
        run(
            &repo,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "odd",
                &target.to_string_lossy(),
            ],
        );
        let entries = list(&repo).expect("list");
        let odd = entries
            .iter()
            .find(|entry| entry.branch.as_deref() == Some("odd"))
            .expect("the odd worktree is listed");
        assert_eq!(odd.path, fs::canonicalize(&target).unwrap());
    }

    #[test]
    fn ignored_files_never_count_as_dirty() {
        let (_temp, repo, _) = tree();
        commit(&repo, ".gitignore", "secret.env\n", "ignore secrets");
        fs::write(repo.join("secret.env"), "SECRET=1\n").unwrap();
        assert!(
            dirty_files(&repo, false).unwrap().is_empty(),
            "a branch switch never touches an ignored file"
        );
        assert!(
            dirty_files(&repo, true).unwrap().is_empty(),
            "an ignored file is not a change to commit or discard"
        );
        let changes = changes(&repo).unwrap();
        assert!(changes.dirty.is_empty());
        assert_eq!(changes.dirty_count, 0);
        assert_eq!(changes.ignored_count, 1);
        assert!(!changes.truncated);
    }

    #[test]
    fn changes_collapse_large_ignored_directories_and_keep_real_changes_separate() {
        let (_temp, repo, _) = tree();
        commit(
            &repo,
            ".gitignore",
            "secret.env\nnode_modules/\ntarget/\n",
            "ignore generated trees",
        );
        for directory in ["node_modules/pkg", "target/debug"] {
            fs::create_dir_all(repo.join(directory)).unwrap();
            for file in 0..50 {
                fs::write(repo.join(directory).join(format!("file-{file}.tmp")), "x").unwrap();
            }
        }
        fs::write(repo.join("secret.env"), "SECRET=1\n").unwrap();
        fs::write(repo.join("scratch"), "x").unwrap();

        let found = changes(&repo).unwrap();
        assert_eq!(found.dirty, vec!["?? scratch".to_owned()]);
        assert_eq!(found.dirty_count, 1);
        assert_eq!(
            found.ignored_count, 3,
            "directories collapse to one entry each"
        );
        assert!(!found.truncated);
    }

    #[test]
    fn status_parser_skips_rename_sources_and_cuts_only_at_entry_boundaries() {
        let parsed = parse_changes("R  new name\0old name\0?? fresh\0!! target/\0", false);
        assert_eq!(
            parsed.dirty,
            vec!["R  new name".to_owned(), "?? fresh".to_owned()]
        );
        assert_eq!(parsed.dirty_count, 2);
        assert_eq!(parsed.ignored_count, 1);
        assert!(!parsed.truncated);

        let cut = format!("{}?? cut off", "?? one\0".repeat(30));
        let parsed = parse_changes(&cut, false);
        assert_eq!(
            parsed.dirty_count, 30,
            "the unterminated entry was not counted"
        );
        assert_eq!(parsed.dirty.len(), 30);
        assert!(parsed.truncated);

        let marked = parse_changes(&format!("{}?? cut off", "?? one\0".repeat(2)), true);
        assert_eq!(marked.dirty_count, 2);
        assert!(marked.truncated);
    }

    #[test]
    fn an_explicit_name_equal_to_the_prefix_is_refused() {
        let (_temp, repo, root) = tree();
        let refused = add(&repo, &root, Some("agents"), "agents").unwrap_err();
        assert!(
            refused.problem.contains("worktree.default_prefix"),
            "{refused}"
        );
        // An empty prefix has nothing to collide with.
        add(&repo, &root, Some("agents"), "").expect("no prefix, no conflict");
    }

    #[test]
    fn a_real_failure_past_an_already_made_commit_is_not_claimed_as_no_commit() {
        let (_temp, repo, root) = tree();
        // A second commit, detached at, then its object deleted: HEAD already
        // names a commit, so a `rev-parse HEAD^{commit}` failure here is a real
        // problem, not an unborn branch.
        commit(&repo, "two.txt", "two\n", "second");
        let sha = run(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
        run(&repo, &["switch", "--quiet", "--detach", &sha]);
        let object = repo.join(".git/objects").join(&sha[..2]).join(&sha[2..]);
        fs::remove_file(&object).expect("remove the loose object");
        let refused = add(&repo, &root, None, "agents").unwrap_err();
        assert!(!refused.problem.contains("has no commit"), "{refused}");
        assert!(refused.problem.contains("rev-parse"), "{refused}");
    }

    #[test]
    fn unmerged_names_commits_the_main_checkout_does_not_reach() {
        let (_temp, repo, root) = tree();
        let created = add(&repo, &root, Some("fix"), "agents").expect("add");
        assert!(unmerged(&repo, "servo/fix").unwrap().is_empty());
        commit(&created.path, "fix.txt", "fix\n", "fix the thing");
        let commits = unmerged(&repo, "servo/fix").unwrap();
        assert_eq!(commits.len(), 1);
        assert!(commits[0].ends_with("fix the thing"), "{commits:?}");
        assert!(unmerged(&repo, "no/such").is_err());
    }

    #[test]
    fn unreachable_from_main_names_commits_a_detached_worktree_alone_has() {
        let (_temp, repo, root) = tree();
        let created = add(&repo, &root, Some("fix"), "agents").expect("add");
        run(&created.path, &["switch", "--quiet", "--detach"]);
        assert!(
            unreachable_from_main(&repo, run(&created.path, &["rev-parse", "HEAD"]).trim())
                .unwrap()
                .is_empty()
        );
        commit(&created.path, "fix.txt", "fix\n", "fix the thing");
        let head = run(&created.path, &["rev-parse", "HEAD"]).trim().to_owned();
        let commits = unreachable_from_main(&repo, &head).unwrap();
        assert_eq!(commits.len(), 1);
        assert!(commits[0].ends_with("fix the thing"), "{commits:?}");
    }

    #[test]
    fn remove_refuses_a_dirty_worktree_and_removes_a_clean_one() {
        let (_temp, repo, root) = tree();
        let created = add(&repo, &root, Some("fix"), "agents").expect("add");
        fs::write(created.path.join("scratch"), "x").unwrap();
        let refused = remove(&repo, &created.path).unwrap_err();
        assert!(refused.problem.contains("git worktree failed"), "{refused}");
        assert!(created.path.exists());
        fs::remove_file(created.path.join("scratch")).unwrap();
        remove(&repo, &created.path).expect("remove");
        assert!(!created.path.exists());
    }

    #[test]
    fn a_merged_branch_is_deleted_and_an_unmerged_one_kept() {
        let (_temp, repo, root) = tree();
        let merged = add(&repo, &root, Some("merged"), "agents").expect("add");
        remove(&repo, &merged.path).unwrap();
        assert_eq!(delete_branch(&repo, "servo/merged").unwrap(), None);

        let ahead = add(&repo, &root, Some("ahead"), "agents").expect("add");
        commit(&ahead.path, "a.txt", "a\n", "ahead");
        remove(&repo, &ahead.path).unwrap();
        let kept = delete_branch(&repo, "servo/ahead").unwrap();
        assert!(kept.is_some_and(|why| why.contains("not fully merged")));
    }

    #[test]
    fn switch_moves_to_an_existing_branch_or_creates_one() {
        let (_temp, repo, _) = tree();
        run(&repo, &["branch", "feature"]);
        let switched = switch(&repo, "feature").expect("switch");
        assert_eq!(
            switched,
            Switched {
                branch: "feature".to_owned(),
                created: false,
                unchanged: false,
                upstream: None
            }
        );
        assert_eq!(branch_at(&repo).as_deref(), Some("feature"));

        let created = switch(&repo, "brand-new").expect("switch");
        assert!(created.created);
        assert_eq!(branch_at(&repo).as_deref(), Some("brand-new"));

        let same = switch(&repo, "brand-new").expect("switch");
        assert!(same.unchanged);
    }

    #[test]
    fn option_like_ref_names_are_revisions_not_git_options() {
        let (_temp, repo, _root) = tree();
        commit(&repo, "x.txt", "x\n", "on an option-like branch");
        let sha = run(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
        let branch = "--output=servo-injection-branch";
        let branch_output = Path::new("servo-injection-branch");
        let commit = "--output=servo-injection-commit";
        let commit_output = Path::new("servo-injection-commit");
        run(
            &repo,
            &["update-ref", &format!("refs/heads/{branch}"), &sha],
        );
        run(&repo, &["reset", "--hard", "HEAD~1"]);

        let commits = unmerged(&repo, branch).expect("unmerged");
        assert_eq!(commits.len(), 1, "{commits:?}");
        assert!(commits[0].ends_with("on an option-like branch"));
        assert!(!branch_output.exists(), "the ref name was run as --output");
        assert!(
            unreachable_from_main(&repo, commit).is_err(),
            "a commit argument is a revision, not an option"
        );
        assert!(!commit_output.exists(), "the commit was run as --output");
    }

    #[test]
    fn a_branch_named_like_an_option_is_still_deleted() {
        let (_temp, repo, _root) = tree();
        run(&repo, &["update-ref", "refs/heads/--help", "HEAD"]);
        assert_eq!(delete_branch(&repo, "--help").unwrap(), None);
        assert!(
            !git_ok(
                &repo,
                &["show-ref", "--verify", "--quiet", "--", "refs/heads/--help"]
            )
            .unwrap(),
            "the branch named like an option was left behind"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_git_command_that_does_not_finish_times_out() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exec sleep 30"]);
        let started = Instant::now();
        let outcome =
            run_command_limited(&mut command, Duration::from_millis(100), None).expect("spawn");
        assert!(matches!(outcome, RunOutcome::TimedOut));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the timeout waited for the command instead of killing it"
        );
    }

    #[cfg(unix)]
    #[test]
    fn command_output_larger_than_a_pipe_buffer_is_read_without_deadlock() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "yes x | head -c 200000"]);
        let RunOutcome::Completed { output, truncated } =
            run_command_limited(&mut command, Duration::from_secs(5), None).expect("spawn")
        else {
            panic!("a command that writes and finishes timed out");
        };
        assert!(output.status.success(), "{:?}", output.status);
        assert_eq!(output.stdout.len(), 200_000);
        assert!(output.stderr.is_empty());
        assert!(!truncated);
    }

    #[cfg(unix)]
    #[test]
    fn command_output_over_a_limit_is_capped_and_reports_truncation() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "yes x | head -c 200000"]);
        let RunOutcome::Completed { output, truncated } =
            run_command_limited(&mut command, Duration::from_secs(5), Some(1_000)).expect("spawn")
        else {
            panic!("a capped command timed out");
        };
        assert_eq!(output.stdout.len(), 1_000);
        assert!(truncated);
        assert!(output.stderr.is_empty());
    }

    #[test]
    fn switch_tracks_a_remote_branch_of_that_name() {
        let (_temp, repo, _) = tree();
        let clone = repo.parent().unwrap().join("clone");
        run(
            repo.parent().unwrap(),
            &[
                "clone",
                "--quiet",
                &repo.to_string_lossy(),
                &clone.to_string_lossy(),
            ],
        );
        run(&repo, &["branch", "remote-only"]);
        run(&clone, &["fetch", "--quiet", "origin"]);
        let switched = switch(&clone, "remote-only").expect("switch");
        assert!(switched.created);
        assert_eq!(switched.upstream.as_deref(), Some("origin/remote-only"));
    }

    #[test]
    fn switch_refuses_stranded_changes_a_branch_held_elsewhere_and_a_bad_name() {
        let (_temp, repo, root) = tree();
        let created = add(&repo, &root, Some("fix"), "agents").expect("add");

        let refused = switch(&created.path, "main").unwrap_err();
        assert!(refused.problem.contains("checked out in"), "{refused}");

        fs::write(created.path.join("README"), "edited\n").unwrap();
        let refused = switch(&created.path, "other").unwrap_err();
        assert!(refused.problem.contains("README"), "{refused}");
        assert_eq!(branch_at(&created.path).as_deref(), Some("servo/fix"));

        let refused = switch(&repo, "bad..name").unwrap_err();
        assert!(
            refused.problem.contains("not a valid branch name"),
            "{refused}"
        );
    }
}
