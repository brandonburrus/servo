//! Project trust decisions, stored outside config in a versioned user file.
//!
//! A project's identity is its canonical local root plus the content of the
//! project-owned files that can change host behavior (`.servo.json`, the files of the
//! project's skills, and agent definitions). Changing config or an agent definition
//! invalidates trust and asks again, and so does a skill with a name that was not trusted
//! there. A trusted skill stays trusted by its name when its files change ([ADR-0131]).
//! The only trust state is `$SERVO_HOME/trust.json`; config can
//! never grant trust. A linked worktree also takes its main checkout's grant while
//! every such file it has is that checkout's ([ADR-0072]).
//!
//! [ADR-0072]: https://github.com/brandonburrus/servo/blob/main/spec/adr/0072-linked-worktrees-inherit-trust.md
//! [ADR-0131]: https://github.com/brandonburrus/servo/blob/main/spec/adr/0131-skills-are-trusted-by-name.md

use crate::config::path_name;
use crate::durable::{FileLock, LOCK_HELD_HINT, LOCK_PATIENCE, lock_exclusive};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};

use nix::fcntl::OFlag;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::{PROJECT_FILE, Sha256Hex, folded_name, lock_beside};
use sha2::{Digest as _, Sha256};

mod lists;
#[cfg(any(test, feature = "testing"))]
mod walks;

pub use lists::PendingSearch;
pub(crate) use lists::{KnownFiles, SLOW_SEARCH};

#[cfg(any(test, feature = "testing"))]
pub use walks::project_walks;

/// The trust store filename under Servo's home directory.
pub use servo_agent_plugin_sdk::TRUST_FILE;

/// The trust store format this build writes.
pub const TRUST_VERSION: u64 = 2;

/// The most bytes read of the store, and of the lists beside it.
const MOST_STORED: u64 = 64 * 1024 * 1024;

/// The file that makes a directory a skill.
const SKILL_FILE: &str = "SKILL.md";

/// What the store calls a skill that is trusted by its name, where it keeps the plugin of an
/// approved entry.
const SKILLS: &str = "skills";

/// The kinds of trust files that are trusted by name. Another kind joins them here and in
/// [`ProjectContent::named`].
const TRUSTED_BY_NAME: &[&str] = &[SKILLS, WORKFLOWS];

/// The kind that a workflow is, in an approval of its name. A name that is new does not
/// end the trust in the project: the owner is asked when it is first started.
pub(crate) const WORKFLOWS: &str = "workflows";

/// Whether something of `kind` that the project was not trusted with leaves the rest of it
/// trusted.
fn asks_for_itself((kind, _): &Name) -> bool {
    *kind == WORKFLOWS
}

/// The file that makes a folder in `.servo/workflows` a workflow.
const WORKFLOW_FILE: &str = "WORKFLOW.md";

/// The workflow that the project's file at `relative` is part of. Workflows are read from
/// one folder of the root.
fn workflow_of(relative: &Path) -> Option<&str> {
    let mut parts = relative.strip_prefix(".servo/workflows").ok()?.iter();
    let name = parts.next()?.to_str()?;
    parts.next().map(|_| name)
}

/// The maximum number of directories walked while fingerprinting a project.
const MAX_PROJECT_DIRS: usize = 100_000;

/// The most threads that read one project's directories. Four take half the time of one.
/// Eight spend what they add in the kernel, and are hardly faster than four.
const MAX_WALK_THREADS: usize = 4;

/// How many directories have to wait before a walk gets more threads. Most projects never
/// have this many waiting, and so never pay for a thread.
const HELPED_FROM: usize = 64;

/// How often a file is read whose length is not what it was a moment before.
const READS_OF_A_CHANGING_FILE: usize = 4;

/// `.git`, `commondir`, and `gitdir` each hold one path.
const MAX_GIT_POINTER_BYTES: u64 = 4096;

/// Approval identities are small, printable names; these bounds keep a malformed
/// store from carrying unbounded labels.
const MAX_APPROVAL_FIELD_LEN: usize = 200;
const MAX_PLUGIN_ID_LEN: usize = 64;

/// A trust store failure with a user-facing problem and hint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustError {
    problem: String,
    hint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<ProjectRoot>,
}

impl TrustError {
    pub fn new(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: hint.into(),
            project: None,
        }
    }

    /// This failure to read what the store says of the project at `root`, whose content
    /// was read.
    pub(crate) fn of_project(mut self, root: ProjectRoot) -> Self {
        self.project = Some(root);
        self
    }

    pub fn problem(&self) -> &str {
        &self.problem
    }

    pub fn hint(&self) -> &str {
        &self.hint
    }

    /// The project whose content could be read, when a review failed only at the store.
    /// It is known to exist and is not trusted, which is not the same as no project.
    pub fn project(&self) -> Option<&ProjectRoot> {
        self.project.as_ref()
    }
}

impl fmt::Display for TrustError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Error: {}\nHint: {}", self.problem, self.hint)
    }
}

impl std::error::Error for TrustError {}

/// A canonical, UTF-8 project root used as the trust identity.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ProjectRoot(PathBuf);

impl ProjectRoot {
    /// Resolve `cwd` through symlinks and return the nearest ancestor that
    /// contains `.git`, or the canonical directory itself outside a repository.
    pub fn resolve(cwd: &Path) -> Result<Self, TrustError> {
        let canonical = fs::canonicalize(cwd).map_err(|error| {
            TrustError::new(
                format!(
                    "could not resolve the project path {}: {error}",
                    cwd.display()
                ),
                "run servo from an existing project directory",
            )
        })?;
        Self::from_canonical(&canonical)
    }

    fn from_canonical(canonical: &Path) -> Result<Self, TrustError> {
        let mut root = canonical;
        for ancestor in canonical.ancestors() {
            if ancestor.join(".git").exists() {
                root = ancestor;
                break;
            }
        }
        let root = root
            .to_str()
            .ok_or_else(|| {
                TrustError::new(
                    format!("the project path {} is not valid UTF-8", root.display()),
                    "run servo from a project path whose bytes are valid UTF-8",
                )
            })?
            .to_owned();
        Ok(Self(PathBuf::from(root)))
    }

    /// The main checkout of the repository, when this is a worktree of one that lists it.
    #[must_use]
    pub fn main_checkout(self) -> Self {
        match main_checkout(&self.0) {
            Some(main) if main.to_str().is_some() => Self(main),
            _ => self,
        }
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }

    fn from_stored(value: &str) -> Result<Self, TrustError> {
        let path = Path::new(value);
        if !path.is_absolute() {
            return Err(TrustError::new(
                format!("the trust store contains a relative project root {value}"),
                format!("remove {value} from the trust store or run servo trust grant again"),
            ));
        }
        Ok(Self(path.to_path_buf()))
    }
}

impl fmt::Display for ProjectRoot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0.to_string_lossy())
    }
}

/// Permission for one project-scoped plugin entry, bound to its exact definition.
///
/// Trust in the project only admits its config files; a project-scoped capability
/// that can reach the network, run a program, or spend credentials needs its own
/// approval after the person has seen the definition. Approvals live in the same
/// trust store as project grants and are ignored while the project is untrusted.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProjectApproval {
    root: ProjectRoot,
    plugin: String,
    entry: String,
    definition_sha256: Sha256Hex,
}

impl ProjectApproval {
    /// The project root this approval belongs to.
    pub fn root(&self) -> &ProjectRoot {
        &self.root
    }

    /// The plugin whose project-scoped entry is approved.
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The entry name inside that plugin's settings.
    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// The digest of the exact entry definition that was approved.
    pub fn definition_sha256(&self) -> &Sha256Hex {
        &self.definition_sha256
    }
}

/// The kind of something that is trusted by name, from [`TRUSTED_BY_NAME`], and its name.
type Name = (&'static str, String);

/// A project root and the digest of its trust-relevant content.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ProjectContent {
    root: ProjectRoot,
    digest: Sha256Hex,
    /// A fingerprint of each file in `digest`, from the same read, sorted by path.
    files: Vec<(String, [u8; 32])>,
}

impl ProjectContent {
    /// Resolve the project root containing `cwd` and fingerprint every
    /// `.servo.json`, skill file, and agent definition in that project.
    pub fn resolve(cwd: &Path) -> Result<Self, TrustError> {
        Self::of(ProjectRoot::resolve(cwd)?)
    }

    /// [`resolve`](Self::resolve) for a root that already is.
    pub(crate) fn of(root: ProjectRoot) -> Result<Self, TrustError> {
        #[cfg(any(test, feature = "testing"))]
        walks::record(root.as_path());
        let (digest, files) = project_digest(root.as_path(), project_files(root.as_path())?)?;
        Ok(Self {
            root,
            digest,
            files,
        })
    }

    pub fn root(&self) -> &ProjectRoot {
        &self.root
    }

    pub fn digest(&self) -> &Sha256Hex {
        &self.digest
    }

    /// What of these files is trusted by name: the kind and name each is part of, in the order
    /// of the files, or `None` for one that is trusted by its bytes.
    ///
    /// A skill is called what its folder is, or it does not load. One in the project's root,
    /// or whose folder has a name that the store cannot hold, is trusted by its bytes.
    fn named(&self) -> Vec<Option<Name>> {
        let skills: BTreeSet<&Path> = self
            .files
            .iter()
            .map(|(file, _)| Path::new(file))
            .filter(|file| file.file_name() == Some(OsStr::new(SKILL_FILE)))
            .filter_map(Path::parent)
            .collect();
        let name = |file: &str| {
            if is_config_or_agent(Path::new(file)) {
                return None;
            }
            // Its skills are trusted with it.
            if let Some(name) = workflow_of(Path::new(file)) {
                return validate_entry(name)
                    .is_ok()
                    .then(|| (WORKFLOWS, name.to_owned()));
            }
            let mut folders = Path::new(file).ancestors().skip(1);
            let name = folders
                .find(|folder| skills.contains(folder))?
                .file_name()?;
            let name = name.to_str().filter(|name| validate_entry(name).is_ok())?;
            Some((SKILLS, name.to_owned()))
        };
        self.files.iter().map(|(file, _)| name(file)).collect()
    }

    /// The names in [`Self::named`], each with the hash of the first file it has.
    fn names(&self) -> BTreeMap<Name, String> {
        let mut names = BTreeMap::new();
        for (name, (_, fingerprint)) in self.named().into_iter().zip(&self.files) {
            if let Some(name) = name {
                names.entry(name).or_insert_with(|| hex(fingerprint));
            }
        }
        names
    }

    /// The digest of the files that are trusted by their bytes, which is what a grant holds
    /// beside the names. It is never equal to [`Self::digest`], which grants from before
    /// ADR-0131 hold.
    fn digest_beside_names(&self) -> Sha256Hex {
        let mut hasher = Sha256::new();
        hasher.update(b"servo-project-content-beside-names-v1\0");
        for (name, (relative, fingerprint)) in self.named().iter().zip(&self.files) {
            if name.is_none() {
                let length = u64::try_from(relative.len()).unwrap_or(u64::MAX);
                hasher.update(length.to_be_bytes());
                hasher.update(relative.as_bytes());
                hasher.update(fingerprint);
            }
        }
        Sha256Hex::new(hex(&hasher.finalize()))
    }

    /// Whether trusting `trusted` trusts this content in its place: every name is one of its
    /// names, and all else is the same.
    #[must_use]
    pub fn is_covered_by(&self, trusted: &Self) -> bool {
        let known = trusted.names();
        self.digest == trusted.digest
            || (self.digest_beside_names() == trusted.digest_beside_names()
                && self
                    .names()
                    .keys()
                    .all(|name| known.contains_key(name) || asks_for_itself(name)))
    }

    /// The workflows of the project, by name.
    fn workflows(&self) -> impl Iterator<Item = Name> {
        self.names().into_keys().filter(asks_for_itself)
    }

    /// Whether `after` is this project with the file at `path` changed from `old` to `new`,
    /// and with nothing else changed. `old` is `None` for a file that was not there, and `new`
    /// for one that is gone. The other files of a skill are no files of the project without its
    /// `SKILL.md`, so they may go with it.
    pub(crate) fn changed_only(
        &self,
        after: &Self,
        path: &Path,
        old: Option<&str>,
        new: Option<&str>,
    ) -> bool {
        let hash = |text: &str| -> [u8; 32] { Sha256::digest(text.as_bytes()).into() };
        let Some(path) = self.name_of(path) else {
            return false;
        };
        let mut expected = self.files.clone();
        let skill = Path::new(&path);
        if new.is_none()
            && skill.file_name() == Some(OsStr::new(SKILL_FILE))
            && let Some(folder) = skill.parent()
        {
            let found: BTreeSet<&str> = after.files().into_iter().collect();
            expected.retain(|(file, _)| {
                *file == path
                    || !Path::new(file).starts_with(folder)
                    || found.contains(file.as_str())
            });
        }
        let at = expected.iter().position(|(file, _)| *file == path);
        match (at, old, new) {
            (Some(at), Some(old), _) if expected[at].1 != hash(old) => return false,
            (Some(at), Some(_), Some(new)) => expected[at].1 = hash(new),
            (Some(at), Some(_), None) => drop(expected.remove(at)),
            (None, None, Some(new)) => expected.push((path, hash(new))),
            _ => return false,
        }
        expected.sort();
        let mut found = after.files.clone();
        found.sort();
        self.root == after.root && expected == found
    }

    /// Whether the file at `path` held `text` when this was read.
    pub(crate) fn has(&self, path: &Path, text: &str) -> bool {
        let hash: [u8; 32] = Sha256::digest(text.as_bytes()).into();
        self.name_of(path).is_some_and(|path| {
            let mut files = self.files.iter();
            files.any(|(file, held)| *file == path && *held == hash)
        })
    }

    /// The name of the file at `path` among [`files`](Self::files), however the person came to
    /// its folder. The root has its links followed, and a path from config is as it was given.
    /// A link at the end is a file of the project itself.
    fn name_of(&self, path: &Path) -> Option<String> {
        let path = crate::config::canonical_parent(path);
        let below = path.strip_prefix(self.root.as_path()).ok()?;
        below.to_str().map(str::to_owned)
    }

    /// The files the digest covers, by their path below the root.
    pub fn files(&self) -> Vec<&str> {
        self.files.iter().map(|(path, _)| path.as_str()).collect()
    }
}

/// What walks of projects found, for the next process of the same start: the trust files of
/// each, by their path below its root, or why it could not be walked.
///
/// It says where the files are and nothing of what is in them, so whoever is given one still
/// reads them, and asks the trust store, as they are then. A project that could not be walked
/// is not walked again: it is refused for the same reason, which trusts nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectWalk {
    found: BTreeMap<PathBuf, Result<Vec<String>, TrustError>>,
    /// Whether an earlier start found it. It then lacks what was added since where a start
    /// opens nothing, so it can only say that a project is trusted ([`TrustReview::is_settled`]).
    is_kept: bool,
}

impl ProjectWalk {
    /// The walk of the project at `root` that failed with `error`.
    pub(crate) fn refused(root: &ProjectRoot, error: TrustError) -> Self {
        Self {
            found: BTreeMap::from([(root.0.clone(), Err(error))]),
            is_kept: false,
        }
    }

    /// The same, as found by an earlier start when `is_kept`.
    pub(crate) fn kept(mut self, is_kept: bool) -> Self {
        self.is_kept = is_kept;
        self
    }

    pub(crate) fn is_kept(&self) -> bool {
        self.is_kept
    }

    /// The content of the project at `root` as it is now, walking it only when what was found
    /// no longer says where a start in `cwd` finds its files. A walk that was kept fails then
    /// instead, because whoever uses it has more to search than this project.
    pub(crate) fn content(
        &self,
        root: ProjectRoot,
        cwd: &Path,
    ) -> Result<ProjectContent, TrustError> {
        let found = match self.found.get(root.as_path()) {
            Some(Err(error)) => return Err(error.clone()),
            Some(Ok(files)) => Some(files),
            None => None,
        };
        let still = found.and_then(|files| {
            let opened = opened_files(root.as_path(), cwd).ok()?;
            let known = opened.iter().all(|file| files.binary_search(file).is_ok())
                && knows_linked_skills(root.as_path(), files);
            // One that is gone, or cannot be read, is for the walk to judge.
            known.then(|| project_digest(root.as_path(), files.clone()).ok())?
        });
        let Some((digest, files)) = still else {
            if self.is_kept {
                return Err(TrustError::new(
                    format!("the files of {root} are not where an earlier start found them"),
                    "this is a bug in servo",
                ));
            }
            return ProjectContent::of(root);
        };
        Ok(ProjectContent {
            root,
            digest,
            files,
        })
    }
}

impl From<&TrustReview> for ProjectWalk {
    fn from(review: &TrustReview) -> Self {
        let walked = std::iter::once(&review.content).chain(&review.checkout);
        let found = walked.map(|content| {
            let files = content.files.iter().map(|(path, _)| path.clone());
            (content.root.0.clone(), Ok(files.collect()))
        });
        Self {
            found: found.collect(),
            is_kept: false,
        }
    }
}

/// The project files whose content can affect host behavior, sorted.
///
/// Every `.servo.json`, `SKILL.md`, file of a skill, and agent definition below the root
/// (see [`add_trust_files`], [`Cover`], and [`add_agent_files`]), skipping `.git` and the
/// repository's own linked worktrees nested below the root (see [`is_skipped_worktree`]).
/// Symlinked files and directories are followed with cycle detection so an
/// out-of-tree target cannot change under a trusted path unnoticed.
fn project_files(root: &Path) -> Result<Vec<String>, TrustError> {
    project_files_within(root, MAX_PROJECT_DIRS, Threads::available())
}

/// [`project_files`] for a project of at most `limit` directories, read by `threads`.
fn project_files_within(
    root: &Path,
    limit: usize,
    threads: Threads,
) -> Result<Vec<String>, TrustError> {
    let worktrees = Worktrees::of(root);
    files_below(root, limit, threads, &|directory, files| {
        read_directory(root, directory, &worktrees, files)
    })
}

/// The trust files in the directories below `root` where a start in `cwd` opens files.
fn opened_files(root: &Path, cwd: &Path) -> Result<Vec<String>, TrustError> {
    let cwd = fs::canonicalize(cwd).map_err(|error| content_error(cwd, error))?;
    let cwd = cwd.strip_prefix(root).unwrap_or(Path::new(""));
    let worktrees = Worktrees::of(root);
    files_below(
        root,
        MAX_PROJECT_DIRS,
        Threads::available(),
        &|directory, files| {
            let mut below = read_directory(root, directory, &worktrees, files)?;
            below.retain(|directory| {
                directory.cover == Cover::Skill || is_opened(&directory.relative, cwd)
            });
            Ok(below)
        },
    )
}

/// Whether a start in `cwd` may open files in the directory at `relative`, or below it.
///
/// It opens config down to `cwd`, and skills and agents below a dot name of the root, the
/// deepest being `.agents/skills/<name>`. What such a skill keeps deeper is told by its
/// [`Cover`].
fn is_opened(relative: &Path, cwd: &Path) -> bool {
    let is_hidden = relative.as_os_str().as_encoded_bytes().starts_with(b".");
    cwd.starts_with(relative) || (is_hidden && relative.components().count() <= 3)
}

/// Whether `files` has each skill that a start opens by a path that [`opened_files`] does not
/// list.
///
/// A walk leaves out a link to a folder above it, and finds the skill where it is. The default
/// folders are looked up by name too, because a file system can ignore characters of a listed
/// name.
fn knows_linked_skills(root: &Path, files: &[String]) -> bool {
    let knows = |folder: &Path| {
        let file = folder.join(SKILL_FILE);
        file.to_str().is_some_and(|file| {
            files
                .binary_search_by(|known| known.as_str().cmp(file))
                .is_ok()
        })
    };
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    let Ok(names) = entries
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<Result<Vec<_>, _>>()
    else {
        return false;
    };
    let listed = names.iter().map(std::ffi::OsString::as_os_str);
    let hidden = listed.filter(|name| name.as_encoded_bytes().starts_with(b"."));
    let mut folders = hidden.chain(servo_agent_plugin_sdk::SKILL_PARENTS.iter().map(OsStr::new));
    folders.all(|name| {
        let folder = Path::new(name).join(SKILLS);
        let skills = match fs::read_dir(root.join(&folder)) {
            Ok(skills) => skills,
            Err(error) => {
                return matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                );
            }
        };
        skills.into_iter().all(|skill| {
            let Ok(skill) = skill.map(|skill| folder.join(skill.file_name())) else {
                return false;
            };
            let path = root.join(&skill);
            !path.join(SKILL_FILE).is_file()
                || knows(&skill)
                || fs::canonicalize(path).is_ok_and(|path| path.strip_prefix(root).is_ok_and(knows))
        })
    })
}

/// How a walk is shared out.
#[derive(Clone, Copy)]
struct Threads {
    /// The most that read directories, the calling one included.
    most: usize,
    /// How many directories have to wait before the calling thread gets help.
    helped_from: usize,
    builder: fn() -> thread::Builder,
}

impl Threads {
    fn available() -> Self {
        Self {
            most: thread::available_parallelism()
                .map_or(1, |runs| runs.get().min(MAX_WALK_THREADS)),
            helped_from: HELPED_FROM,
            builder: || thread::Builder::new().name("servo-trust".to_owned()),
        }
    }
}

/// Records the trust files in a directory and returns the directories to walk below it.
type Read<'a> = dyn Fn(&Arc<Directory>, &mut Vec<String>) -> Result<Vec<Arc<Directory>>, TrustError>
    + Sync
    + 'a;

/// Every file `read` records below `root`, sorted.
fn files_below(
    root: &Path,
    limit: usize,
    threads: Threads,
    read: &Read<'_>,
) -> Result<Vec<String>, TrustError> {
    let walk = Walk {
        root,
        limit,
        read,
        queue: Mutex::new(Queue {
            waiting: vec![Directory::root(root)],
            reading: 0,
            found: 1,
            files: Vec::new(),
            failure: None,
        }),
        changed: Condvar::new(),
    };
    let shared = walk.read_until(threads.helped_from);
    if shared {
        thread::scope(|scope| {
            for _ in 1..threads.most {
                let helper =
                    (threads.builder)().spawn_scoped(scope, || walk.read_until(usize::MAX));
                // The threads there are read everything, only slower.
                if helper.is_err() {
                    break;
                }
            }
            walk.read_until(usize::MAX);
        });
    }
    let queue = walk
        .queue
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    match queue.failure {
        None => {}
        Some(Failure::Panicked(panic)) => resume_unwind(panic),
        // Which of several failures came first is up to the scheduler. One thread meets
        // them in the order the directories list them, so the walk is done again for the
        // one to name. A project that is refused pays for up to a second walk, unless it is
        // too large, which names no directory and is when a walk takes longest.
        Some(Failure::Refused(error)) if shared => {
            let alone = Threads {
                helped_from: usize::MAX,
                ..threads
            };
            return Err(files_below(root, limit, alone, read).err().unwrap_or(error));
        }
        Some(Failure::Refused(error) | Failure::TooLarge(error)) => return Err(error),
    }
    let mut files = queue.files;
    files.sort();
    files.dedup();
    Ok(files)
}

/// A walk, as the threads that read for it share it.
struct Walk<'a> {
    root: &'a Path,
    limit: usize,
    read: &'a Read<'a>,
    queue: Mutex<Queue>,
    /// Signalled when a directory waits for another thread, and when the walk is over.
    changed: Condvar,
}

struct Queue {
    waiting: Vec<Arc<Directory>>,
    /// How many are being read. Each can still add to `waiting`, so an empty queue is
    /// the end of the walk only when this is zero.
    reading: usize,
    /// How many were found. Counted then and not when read, so links that multiply the
    /// paths to a directory cannot grow the queue far past the limit.
    found: usize,
    files: Vec<String>,
    /// Nothing more is read once this is set.
    failure: Option<Failure>,
}

enum Failure {
    Refused(TrustError),
    /// It has more directories than the limit.
    TooLarge(TrustError),
    /// Kept, because a thread that unwound out of the walk would leave the others
    /// waiting for what it was reading.
    Panicked(Box<dyn Any + Send>),
}

impl Walk<'_> {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Read directories until the walk is over or `many` of them wait, and say whether
    /// any still has to be read.
    ///
    /// A thread sleeps only while another is reading, and whoever reads comes back to
    /// the queue, so the last one to come back finds the walk over and wakes the others.
    fn read_until(&self, many: usize) -> bool {
        let mut files = Vec::new();
        let mut queue = self.queue();
        while queue.failure.is_none() && queue.waiting.len() < many {
            let Some(directory) = queue.waiting.pop() else {
                if queue.reading == 0 {
                    break;
                }
                queue = self
                    .changed
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            queue.reading += 1;
            // One is enough: it wakes the next in the same way.
            if !queue.waiting.is_empty() {
                self.changed.notify_one();
            }
            drop(queue);
            let read = catch_unwind(AssertUnwindSafe(|| (self.read)(&directory, &mut files)));
            queue = self.queue();
            queue.reading -= 1;
            match read {
                Ok(Ok(found)) => {
                    queue.found += found.len();
                    queue.waiting.extend(found);
                    if queue.found > self.limit {
                        queue.failure = Some(Failure::TooLarge(self.too_large()));
                    }
                }
                Ok(Err(error)) => queue.failure = Some(Failure::Refused(error)),
                Err(panic) => queue.failure = Some(Failure::Panicked(panic)),
            }
        }
        queue.files.append(&mut files);
        self.changed.notify_all();
        queue.failure.is_none() && !queue.waiting.is_empty()
    }

    fn too_large(&self) -> TrustError {
        TrustError::new(
            format!(
                "the project at {} has too many directories to verify its trust content",
                self.root.display()
            ),
            "remove generated directory trees from the project or keep the repository smaller",
        )
    }
}

/// A file by its path below the root, and the hash of its bytes.
type FileHash = (String, [u8; 32]);

/// Fingerprint `files` by the path and exact bytes of each, and each by its own
/// bytes. Unreadable content fails closed rather than producing a digest that
/// omits it.
fn project_digest(
    root: &Path,
    files: Vec<String>,
) -> Result<(Sha256Hex, Vec<FileHash>), TrustError> {
    let mut hasher = Sha256::new();
    hasher.update(b"servo-project-content-v1\0");
    let mut fingerprinted = Vec::with_capacity(files.len());
    for relative in files {
        let path = root.join(&relative);
        let length = u64::try_from(relative.len()).unwrap_or(u64::MAX);
        hasher.update(length.to_be_bytes());
        hasher.update(relative.as_bytes());
        let fingerprint =
            hash_file(&path, &mut hasher).map_err(|error| content_error(&path, error))?;
        fingerprinted.push((relative, fingerprint));
    }
    Ok((Sha256Hex::new(hex(&hasher.finalize())), fingerprinted))
}

/// Add the length and the bytes of the file at `path` to `project`, and return the hash of
/// its bytes alone. It is never held in memory, because a skill may keep a large one.
///
/// The length goes first, so it has to be known before the bytes are read. A file that
/// turns out to have another one is read again with that, as one in `/proc` always is.
fn hash_file(path: &Path, project: &mut Sha256) -> std::io::Result<[u8; 32]> {
    let mut length = open_regular(path)?.metadata()?.len();
    for _ in 0..READS_OF_A_CHANGING_FILE {
        let mut both = Both {
            project: project.clone(),
            own: Sha256::new(),
        };
        both.project.update(length.to_be_bytes());
        let read = std::io::copy(&mut open_regular(path)?, &mut both)?;
        if read == length {
            *project = both.project;
            return Ok(both.own.finalize().into());
        }
        length = read;
    }
    Err(std::io::Error::other("it kept changing while it was read"))
}

/// Open the file at `path`, which has to be a regular one: a pipe or a device that took the
/// place of one would have the start wait for it.
fn open_regular(path: &Path) -> std::io::Result<fs::File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(OFlag::O_NONBLOCK.bits())
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("it is not a regular file"));
    }
    Ok(file)
}

/// Hashes what is written to it for the project and for the file alone.
struct Both {
    project: Sha256,
    own: Sha256,
}

impl std::io::Write for Both {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.project.update(bytes);
        self.own.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02x}"));
    }
    out
}

fn content_error(path: &Path, error: std::io::Error) -> TrustError {
    TrustError::new(
        format!(
            "could not read the project content at {}: {error}",
            path.display()
        ),
        "check that the project's .servo.json, skill, and agent definition files and its \
         directories are readable",
    )
}

/// A git pointer file's text. Anything but a small regular file is ignored, so
/// a FIFO or a device in the registry cannot stall the trust check.
pub(crate) fn read_git_pointer(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_GIT_POINTER_BYTES {
        return None;
    }
    fs::read_to_string(path).ok()
}

/// The linked worktrees of the repository at a root, read once something is in a place where
/// one could be.
struct Worktrees {
    root: PathBuf,
    registered: OnceLock<BTreeSet<PathBuf>>,
}

impl Worktrees {
    fn of(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            registered: OnceLock::new(),
        }
    }

    fn contains(&self, canonical: &Path) -> bool {
        let registered = self.registered.get_or_init(|| linked_worktrees(&self.root));
        registered.contains(canonical)
    }
}

/// The canonical roots of the linked worktrees registered with the repository at
/// `root`. A registry that cannot be read names none, so the walk covers more.
fn linked_worktrees(root: &Path) -> BTreeSet<PathBuf> {
    let dot_git = root.join(".git");
    let git_dir = read_git_pointer(&dot_git)
        .and_then(|text| Some(root.join(text.strip_prefix("gitdir:")?.trim())))
        .unwrap_or(dot_git);
    let common = match read_git_pointer(&git_dir.join("commondir")) {
        Some(path) => git_dir.join(path.trim()),
        None => git_dir,
    };
    let Ok(registered) = fs::read_dir(common.join("worktrees")) else {
        return BTreeSet::new();
    };
    let admins: Vec<PathBuf> = registered
        .filter_map(|entry| Some(entry.ok()?.path()))
        .collect();
    let checkout = &|admin: &PathBuf| {
        let back = read_git_pointer(&admin.join("gitdir"))?;
        fs::canonicalize(admin.join(back.trim()).parent()?).ok()
    };
    // Each takes a few reads of the disk, and a project can have dozens.
    let threads =
        thread::available_parallelism().map_or(1, |runs| runs.get().min(MAX_WALK_THREADS));
    let share = admins.len().div_ceil(threads).max(WORKTREES_PER_THREAD);
    thread::scope(|scope| {
        let mut shares = admins.chunks(share);
        let own = shares.next().unwrap_or_default();
        let others: Vec<_> = shares
            .map(|share| {
                let read = move || share.iter().filter_map(checkout).collect::<Vec<_>>();
                (share, thread::Builder::new().spawn_scoped(scope, read).ok())
            })
            .collect();
        let mut checkouts: BTreeSet<PathBuf> = own.iter().filter_map(checkout).collect();
        for (share, reading) in others {
            match reading.map(thread::ScopedJoinHandle::join) {
                Some(Ok(read)) => checkouts.extend(read),
                _ => checkouts.extend(share.iter().filter_map(checkout)),
            }
        }
        checkouts
    })
}

/// How many linked worktrees one thread reads before another helps.
const WORKTREES_PER_THREAD: usize = 8;

/// The main checkout of the repository that has `root` as a registered linked
/// worktree. `None` for anything else: a main checkout, a submodule, a worktree of
/// a bare repository, or a directory the repository does not list.
fn main_checkout(root: &Path) -> Option<PathBuf> {
    let pointer = read_git_pointer(&root.join(".git"))?;
    let git_dir = root.join(pointer.strip_prefix("gitdir:")?.trim());
    let common = git_dir.join(read_git_pointer(&git_dir.join("commondir"))?.trim());
    let common = fs::canonicalize(common).ok()?;
    if common.file_name()? != ".git" {
        return None;
    }
    let main = common.parent()?.to_path_buf();
    // Read from the checkout's own registry, so a `.git` file alone claims nothing.
    linked_worktrees(&main).contains(root).then_some(main)
}

/// Why the trust files of `worktree` are not all content of `checkout`, or `None`
/// when each is there with the same bytes, or is part of what is trusted by a name that
/// `checkout` has or that `is_known` there. Only what the checkout's own digest
/// covers counts, because only that was reviewed, and the bytes compared are the
/// ones each digest was made of, so a file edited meanwhile changes nothing here.
fn difference(
    worktree: &ProjectContent,
    checkout: &ProjectContent,
    is_known: impl Fn(&Name) -> bool,
) -> Option<String> {
    let names = checkout.names();
    let files = worktree.files.iter().zip(worktree.named());
    files
        .filter(|(_, name)| {
            !name.as_ref().is_some_and(|name| {
                asks_for_itself(name) || names.contains_key(name) || is_known(name)
            })
        })
        .find_map(|((relative, bytes), _)| {
            match checkout
                .files
                .binary_search_by(|(path, _)| path.cmp(relative))
            {
                Err(_) => Some(format!("{} is not there", path_name(relative))),
                Ok(at) if checkout.files[at].1 != *bytes => {
                    Some(format!("{} differs there", path_name(relative)))
                }
                Ok(_) => None,
            }
        })
}

/// Where a project stands with the trust store.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Standing {
    /// This root was granted this content.
    Granted,
    /// A linked worktree that takes the grant of its repository's main checkout.
    Inherited(ProjectRoot),
    /// Trusted for this run alone, by a [`RunTrust`]. The store says nothing of it.
    ForThisRun,
    /// Not trusted. The reason is set for a worktree of a checkout the person
    /// granted, which they would expect to carry over.
    Untrusted(Option<String>),
}

impl Standing {
    /// Whether the project is trusted, by its own grant or an inherited one.
    pub fn is_trusted(&self) -> bool {
        !matches!(self, Self::Untrusted(_))
    }
}

/// A project's content that is trusted for one run and the agents it starts, with
/// nothing of it in the store.
///
/// It is the content as it was when the run started, so a project whose config or agents
/// change, or that gets a new skill, while the run goes on is not trusted by it any more.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "ProjectContent", into = "ProjectContent")]
pub struct RunTrust(Arc<ProjectContent>);

impl From<ProjectContent> for RunTrust {
    fn from(content: ProjectContent) -> Self {
        Self::of(content)
    }
}

impl From<RunTrust> for ProjectContent {
    fn from(trust: RunTrust) -> Self {
        Arc::unwrap_or_clone(trust.0)
    }
}

impl RunTrust {
    /// Trust `content` as it is.
    #[must_use]
    pub fn of(content: ProjectContent) -> Self {
        Self(Arc::new(content))
    }

    /// The project it is about.
    #[must_use]
    pub fn root(&self) -> &ProjectRoot {
        self.0.root()
    }

    /// Whether `content` is trusted by this: content [it covers](ProjectContent::is_covered_by)
    /// in the same place, or a worktree of that repository whose trust files are all among it.
    #[must_use]
    pub fn covers(&self, content: &ProjectContent) -> bool {
        if content.root == self.0.root {
            return content.is_covered_by(&self.0);
        }
        let main = |root: &ProjectRoot| main_checkout(&root.0).unwrap_or_else(|| root.0.clone());
        main(&content.root) == main(&self.0.root)
            && difference(content, &self.0, |_| false).is_none()
    }
}

/// One look at a project's trust: the content it was walked to, where the trust store
/// has it stand, and what is approved there.
///
/// It is as old as that walk, so it decides for one start, reload, or command and is not
/// kept for a later one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustReview {
    content: ProjectContent,
    standing: Standing,
    approvals: Vec<ProjectApproval>,
    workflows: BTreeSet<String>,
    /// The main checkout, when trust was to be taken from it.
    checkout: Option<ProjectContent>,
    /// Whether the main checkout was to be looked at and could not be read.
    is_checkout_unread: bool,
}

impl TrustReview {
    pub fn content(&self) -> &ProjectContent {
        &self.content
    }

    pub fn standing(&self) -> &Standing {
        &self.standing
    }

    /// What [`TrustStore::approvals`] gives for this content.
    pub fn approvals(&self) -> &[ProjectApproval] {
        &self.approvals
    }

    pub fn is_trusted(&self) -> bool {
        self.standing.is_trusted()
    }

    /// The workflows of the project whose names it was trusted with. None are when the
    /// project is not trusted.
    pub fn workflows(&self) -> &BTreeSet<String> {
        &self.workflows
    }

    /// Whether the store trusts the project, and all of this was read. It is the one answer
    /// that is taken from a walk that was kept from an earlier start, and the one after which
    /// a walk is kept.
    pub(crate) fn is_settled(&self) -> bool {
        matches!(self.standing, Standing::Granted | Standing::Inherited(_))
            && !self.is_checkout_unread
    }

    /// The projects that were looked at: this one, and the main checkout if it was.
    pub(crate) fn roots(&self) -> Vec<ProjectRoot> {
        let looked_at = std::iter::once(&self.content).chain(&self.checkout);
        looked_at.map(|content| content.root.clone()).collect()
    }
}

/// Whether the walk leaves out the directory at `path`, whose canonical form is
/// `canonical`. A linked worktree is its own project with its own trust
/// decision, so it is skipped when it sits under a `worktrees` or `.worktrees`
/// directory. That is an allowlist on purpose: no default skill file and no agent
/// definition can be inside such a tree, whereas excluding skill directories by name misses the
/// spellings a filesystem folds together. A symlinked entry and a directory that
/// lost its `.git` file are walked. Ceiling: a custom `skills.project_dirs`
/// entry that itself names a `worktrees` directory is not fully fingerprinted;
/// closing it needs that setting before config is trusted.
fn is_skipped_worktree(
    path: &Path,
    relative: &Path,
    canonical: &Path,
    worktrees: &Worktrees,
) -> bool {
    let under_worktrees_dir = relative
        .ancestors()
        .skip(1)
        .filter_map(Path::file_name)
        .any(|name| name == "worktrees" || name == ".worktrees");
    under_worktrees_dir
        && worktrees.contains(canonical)
        && path.join(".git").is_file()
        && !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink())
}

/// What of a directory trust covers besides the files that count wherever they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cover {
    /// Nothing else, unless the directory turns out to be a skill.
    Named,
    /// Every file, because it belongs to a skill.
    Skill,
}

impl Cover {
    /// What is covered of the directory at `relative`, itself covered as `self`, once it is
    /// known whether it holds a `SKILL.md`.
    ///
    /// Only a skill directly in a `skills` folder is covered whole. Anywhere else the
    /// folder may be a package with its source and build output, and each build would end
    /// the project's trust.
    fn of(self, relative: &Path, is_skill: bool) -> Self {
        let in_skills = || {
            relative
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|name| is_named(name, "skills"))
        };
        if is_skill && in_skills() {
            Self::Skill
        } else {
            self
        }
    }

    /// What is covered of the directory called `name` in one that is covered as `self`.
    fn below(self, name: &OsStr, is_skill: bool) -> Self {
        // Running a skill's script writes to these, which must not end the trust it runs
        // under. By their exact names, so that no other spelling is left out.
        if name == "__pycache__" || name == "node_modules" {
            return Self::Named;
        }
        let holds_skill_files = || {
            ["scripts", "references", "assets"]
                .iter()
                .any(|folder| is_named(name, folder))
        };
        if is_skill && holds_skill_files() {
            Self::Skill
        } else {
            self
        }
    }
}

/// Whether `name` is `lower` in any case, wherever this runs: a file system may ignore
/// case, and taking another spelling for the same name only covers more.
fn is_named(name: &OsStr, lower: &str) -> bool {
    name.to_str()
        .is_some_and(|name| folded_name(&name.to_ascii_lowercase()) == lower)
}

/// A directory the walk has found.
struct Directory {
    /// Its path below the root.
    relative: PathBuf,
    canonical: PathBuf,
    /// What the directory that lists it says of it.
    cover: Cover,
    /// The directory that lists it, or `None` for the root.
    parent: Option<Arc<Directory>>,
}

impl Directory {
    fn root(root: &Path) -> Arc<Self> {
        Arc::new(Self {
            relative: PathBuf::new(),
            // A root that cannot be resolved fails when it is read, which says why.
            canonical: fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf()),
            cover: Cover::Named,
            parent: None,
        })
    }

    /// Whether `canonical` is this directory or one on the way to it. Only those are
    /// left out as cycles: a directory that two links reach is walked for each, because
    /// a loader can open its files by either path.
    fn is_within(&self, canonical: &Path) -> bool {
        std::iter::successors(Some(self), |directory| directory.parent.as_deref())
            .any(|directory| directory.canonical == canonical)
    }
}

/// Record the trust files in `directory` and return the directories to walk below it.
///
/// The listing already says what each entry is, and a real directory's canonical path is
/// its parent's plus its name, so only a symlink is looked up. Most entries of a large
/// project are build output, and looking up each would be most of the time a walk takes.
fn read_directory(
    root: &Path,
    directory: &Arc<Directory>,
    worktrees: &Worktrees,
    files: &mut Vec<String>,
) -> Result<Vec<Arc<Directory>>, TrustError> {
    let path = root.join(&directory.relative);
    let entries = match fs::read_dir(&path) {
        Ok(entries) => entries,
        // It was there when its parent was listed, and a build may be rewriting the tree.
        // One that is gone holds nothing a loader could open.
        Err(error)
            if directory.parent.is_some() && error.kind() == std::io::ErrorKind::NotFound =>
        {
            return Ok(Vec::new());
        }
        Err(error) => return Err(content_error(&path, error)),
    };
    let is_skill = add_trust_files(root, &directory.relative, files)?;
    let cover = directory.cover.of(&directory.relative, is_skill);
    let mut found = Vec::new();
    let mut hidden = false;
    for entry in entries {
        let entry = entry.map_err(|error| content_error(&path, error))?;
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        hidden |= name.as_encoded_bytes().starts_with(b".");
        let path = entry.path();
        let listed = entry.file_type();
        let is_link = listed.as_ref().is_ok_and(fs::FileType::is_symlink);
        let kind = if is_link {
            fs::metadata(&path).map(|metadata| metadata.file_type())
        } else {
            listed
        };
        match kind {
            Ok(kind) if kind.is_dir() => {}
            Ok(_) => {
                if cover == Cover::Skill {
                    add_skill_file(root, &directory.relative, &name, files)?;
                }
                continue;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(content_error(&path, error)),
        }
        let canonical = if is_link {
            fs::canonicalize(&path).map_err(|error| content_error(&path, error))?
        } else {
            directory.canonical.join(&name)
        };
        let relative = directory.relative.join(&name);
        if is_skipped_worktree(&path, &relative, &canonical, worktrees)
            || directory.is_within(&canonical)
        {
            continue;
        }
        found.push(Arc::new(Directory {
            relative,
            canonical,
            cover: cover.below(&name, is_skill),
            parent: Some(Arc::clone(directory)),
        }));
    }
    // Looked for only beside a dot name, because this runs for every directory of
    // the project. In the root, where a start opens them, they are always looked for: a
    // filesystem can ignore a character before the dot.
    if hidden || directory.parent.is_none() {
        add_agent_files(root, &directory.relative, files)?;
    }
    Ok(found)
}

/// Record the trust files in one directory, asking for each by the name its
/// loader opens. Comparing listed names instead would miss `.SERVO.json` or
/// `skill.md` on a filesystem that ignores case, where the loader reads them. Says
/// whether the directory is a skill's.
fn add_trust_files(
    root: &Path,
    relative: &Path,
    files: &mut Vec<String>,
) -> Result<bool, TrustError> {
    add_file(root, &relative.join(PROJECT_FILE), files)?;
    let workflow = relative.join(WORKFLOW_FILE);
    if relative.components().count() == 3 && workflow_of(&workflow).is_some() {
        add_file(root, &workflow, files)?;
    }
    add_file(root, &relative.join(SKILL_FILE), files)
}

/// Whether the trust file at `relative` is config or an agent definition, which a skill's
/// folder can hold too.
///
/// The walk writes the names of both as their loaders open them, however they are spelled on
/// disk, so an exact match finds them.
fn is_config_or_agent(relative: &Path) -> bool {
    relative.file_name() == Some(OsStr::new(PROJECT_FILE)) || is_agent(relative)
}

/// Whether trusting a project covers the file at `relative` as an agent definition.
pub(crate) fn is_agent(relative: &Path) -> bool {
    let is_markdown = relative
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("md"));
    let is_in_agents = relative.parent().is_some_and(|folder| {
        servo_agent_plugin_sdk::AGENT_DEFINITION_PARENTS
            .iter()
            .any(|parent| folder.ends_with(Path::new(parent).join("agents")))
    });
    is_markdown && is_in_agents
}

/// Whether `relative` is the `SKILL.md` of a skill in a folder that a project keeps them in.
pub(crate) fn is_skill(relative: &Path) -> bool {
    let folder = relative.parent().and_then(Path::parent);
    relative.file_name() == Some(OsStr::new(SKILL_FILE))
        && folder.is_some_and(|folder| {
            let mut parents = servo_agent_plugin_sdk::SKILL_PARENTS.iter();
            parents.any(|parent| folder == Path::new(parent).join(SKILLS))
        })
}

/// Record the file listed as `name` in a directory of a skill at `relative`.
fn add_skill_file(
    root: &Path,
    relative: &Path,
    name: &OsStr,
    files: &mut Vec<String>,
) -> Result<(), TrustError> {
    if name == ".DS_Store" || is_skill_file_respelled(&root.join(relative), name) {
        return Ok(());
    }
    add_file(root, &relative.join(name), files)?;
    Ok(())
}

/// Whether `name` is another spelling of the `SKILL.md` in `directory`, which is recorded
/// by the name its loader opens. Recording both would end the trust of a project whose
/// skill has nothing but that file.
///
/// Being the same file is what decides, so where case counts a `skill.md` of its own is
/// one more file.
fn is_skill_file_respelled(directory: &Path, name: &OsStr) -> bool {
    let identity = |name: &OsStr| {
        let metadata = fs::metadata(directory.join(name)).ok()?;
        Some((metadata.dev(), metadata.ino()))
    };
    name != SKILL_FILE
        && is_named(name, "skill.md")
        && identity(name).is_some_and(|file| identity(OsStr::new(SKILL_FILE)) == Some(file))
}

/// Record the agent definitions in the folders directly below one directory. The
/// folders are opened by name for the reason [`add_trust_files`] gives, and an ending
/// is matched in any case, so no spelling a loader could accept is missed.
fn add_agent_files(
    root: &Path,
    relative: &Path,
    files: &mut Vec<String>,
) -> Result<(), TrustError> {
    for parent in servo_agent_plugin_sdk::AGENT_DEFINITION_PARENTS {
        let folder = relative.join(parent).join("agents");
        let path = root.join(&folder);
        let entries = match fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(error) => return Err(content_error(&path, error)),
        };
        for entry in entries {
            let name = entry
                .map_err(|error| content_error(&path, error))?
                .file_name();
            if Path::new(&name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
            {
                add_file(root, &folder.join(name), files)?;
            }
        }
    }
    Ok(())
}

/// Record the file at `relative`, unless there is none, and say whether there is one.
fn add_file(root: &Path, relative: &Path, files: &mut Vec<String>) -> Result<bool, TrustError> {
    let path = root.join(relative);
    match fs::metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(content_error(&path, error)),
    }
    let text = relative.to_str().ok_or_else(|| {
        TrustError::new(
            format!(
                "the project file {} has a path that is not valid UTF-8",
                path.display()
            ),
            "rename the project path so its bytes are valid UTF-8",
        )
    })?;
    files.push(text.to_owned());
    Ok(true)
}

#[derive(Clone, Debug, Default)]
struct StoreState {
    grants: BTreeMap<PathBuf, String>,
    approvals: BTreeMap<(PathBuf, String, String), String>,
}

impl StoreState {
    fn granted(&self, content: &ProjectContent) -> bool {
        self.grants
            .get(content.root.as_path())
            .is_some_and(|digest| {
                digest == content.digest.as_str()
                    || (digest == content.digest_beside_names().as_str()
                        && content
                            .names()
                            .keys()
                            .all(|name| asks_for_itself(name) || self.knows(&content.root, name)))
            })
    }

    /// Whether `name` was trusted in `root`.
    fn knows(&self, root: &ProjectRoot, (kind, name): &Name) -> bool {
        let key = (root.0.clone(), (*kind).to_owned(), name.clone());
        self.approvals.contains_key(&key)
    }

    /// Grant `content`, and say whether that changed anything. A name that was trusted before
    /// stays so when the content no longer has it, since a branch without it may be checked out.
    fn grant(&mut self, content: &ProjectContent) -> bool {
        let root = &content.root.0;
        let digest = content.digest_beside_names().as_str().to_owned();
        let mut changed = self.grants.insert(root.clone(), digest.clone()) != Some(digest);
        for ((kind, name), hash) in content.names() {
            let key = (root.clone(), kind.to_owned(), name);
            // The hash says what was trusted first. Nothing is decided by it.
            changed |= !self.approvals.contains_key(&key);
            self.approvals.entry(key).or_insert(hash);
        }
        changed
    }

    /// The approvals of plugin entries, without what is trusted by name.
    fn entries(&self) -> impl Iterator<Item = &(PathBuf, String, String)> {
        let keys = self.approvals.keys();
        keys.filter(|(_, plugin, _)| !TRUSTED_BY_NAME.contains(&plugin.as_str()))
    }

    /// Where `content` stands. `inheritance` is what [`Self::inheritance`] gives, asked
    /// for only without a grant of its own, because it walks the main checkout.
    fn standing(
        &self,
        content: &ProjectContent,
        inheritance: impl FnOnce() -> Standing,
    ) -> Standing {
        if self.granted(content) {
            Standing::Granted
        } else {
            inheritance()
        }
    }

    /// Where `content` stands and what is approved for it, from one walk of the main
    /// checkout for both, or none when neither needs one: a grant of its own says where it
    /// stands, and when nothing is approved for another root there is nothing to inherit.
    ///
    /// What `run` covers is trusted whatever the store says. What was approved there still
    /// counts, because each approval is for one exact definition.
    fn review(
        self,
        content: ProjectContent,
        walk: &ProjectWalk,
        run: Option<&RunTrust>,
    ) -> TrustReview {
        let root = &content.root.0;
        let granted = self.granted(&content);
        let run = run.filter(|run| run.covers(&content));
        let mut walked = Ok(None);
        let inheritance = if granted && self.entries().all(|(other, _, _)| other == root) {
            Standing::Untrusted(None)
        } else {
            self.inheritance_from(&content, walk, &mut walked)
        };
        let own = granted.then(|| content.root.clone());
        let checkout = match &inheritance {
            Standing::Inherited(checkout) => Some(checkout.clone()),
            _ => None,
        };
        let for_the_run = run.map(|run| [content.root.clone(), run.root().clone()]);
        let roots: Vec<ProjectRoot> = own
            .into_iter()
            .chain(checkout)
            .chain(for_the_run.into_iter().flatten())
            .collect();
        let standing = match self.standing(&content, || inheritance) {
            Standing::Untrusted(_) if run.is_some() => Standing::ForThisRun,
            standing => standing,
        };
        let mut workflows = BTreeSet::new();
        for name in content.workflows() {
            let is_known = roots.iter().any(|root| self.knows(root, &name));
            if is_known || run.is_some_and(|run| run.0.names().contains_key(&name)) {
                workflows.insert(name.1);
            }
        }
        let approvals = self
            .approvals
            .into_iter()
            .filter(|((_, plugin, _), _)| !TRUSTED_BY_NAME.contains(&plugin.as_str()))
            .filter_map(|((root, plugin, entry), definition)| {
                let root = roots.iter().find(|given| given.as_path() == root)?;
                Some(ProjectApproval {
                    root: root.clone(),
                    plugin,
                    entry,
                    definition_sha256: Sha256Hex::new(definition),
                })
            })
            .collect();
        TrustReview {
            content,
            standing,
            approvals,
            workflows,
            is_checkout_unread: walked.is_err(),
            checkout: walked.unwrap_or_default(),
        }
    }

    /// Whether `content` takes the trust of its repository's main checkout,
    /// whatever its own root was granted: `Inherited`, or `Untrusted` with why.
    fn inheritance(&self, content: &ProjectContent) -> Standing {
        self.inheritance_from(content, &ProjectWalk::default(), &mut Ok(None))
    }

    /// [`Self::inheritance`], with the checkout looked at through `walk` and left in `walked`,
    /// or why it could not be read.
    fn inheritance_from(
        &self,
        content: &ProjectContent,
        walk: &ProjectWalk,
        walked: &mut Result<Option<ProjectContent>, TrustError>,
    ) -> Standing {
        let Some(main) =
            main_checkout(content.root.as_path()).filter(|main| self.grants.contains_key(main))
        else {
            return Standing::Untrusted(None);
        };
        let worktree = format!("it is a worktree of {}", main.display());
        let untrusted = |why: String| Standing::Untrusted(Some(why));
        // The error names a path in the repository, which is not for the reason: running
        // `servo trust status` in that checkout says it.
        let checkout = ProjectRoot::resolve(&main).and_then(|root| walk.content(root, &main));
        let checkout = match checkout {
            Ok(checkout) => checkout,
            Err(error) => {
                *walked = Err(error);
                return untrusted(format!("{worktree}, which could not be read"));
            }
        };
        let standing = if !self.granted(&checkout) {
            untrusted(format!(
                "{worktree}, which has changed since it was trusted"
            ))
        } else {
            match difference(content, &checkout, |name| self.knows(&checkout.root, name)) {
                None => Standing::Inherited(checkout.root.clone()),
                Some(why) => untrusted(format!("{worktree}, but {why}")),
            }
        };
        *walked = Ok(Some(checkout));
        standing
    }
}

/// The on-disk trust store. Reads are lock-free because writes replace the file
/// atomically; mutations take an exclusive lock and rewrite it atomically.
#[derive(Clone, Debug)]
pub struct TrustStore {
    path: PathBuf,
}

impl TrustStore {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Resolve the store under the environment's `SERVO_HOME`, or
    /// `$HOME/.servo`, with the same fallback rules as config.
    pub fn for_env(env: &std::collections::BTreeMap<String, String>) -> Result<Self, TrustError> {
        let home = crate::config::servo_home(env).ok_or_else(|| {
            TrustError::new(
                "could not locate servo's trust store",
                "set SERVO_HOME or HOME to a directory for servo's state",
            )
        })?;
        Ok(Self::at(home.join(TRUST_FILE)))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Everything the store says of `content`, from one read of it and at most one walk
    /// of the main checkout. A store that cannot be read is an error, as for
    /// [`status`](Self::status).
    pub fn review(&self, content: ProjectContent) -> Result<TrustReview, TrustError> {
        self.review_for(content, &ProjectWalk::default(), None)
    }

    /// [`review`](Self::review), with the main checkout looked at through `walk`, for a run
    /// that `run` trusts content for.
    pub(crate) fn review_for(
        &self,
        content: ProjectContent,
        walk: &ProjectWalk,
        run: Option<&RunTrust>,
    ) -> Result<TrustReview, TrustError> {
        Ok(self.read_state()?.review(content, walk, run))
    }

    /// Whether this exact project content is trusted, by its own grant or an
    /// inherited one. A missing store trusts nothing; a malformed or unreadable
    /// store is an error, so callers fail closed. A version 1 store is read
    /// without error but grants no trust.
    pub fn status(&self, content: &ProjectContent) -> Result<bool, TrustError> {
        Ok(self.standing(content)?.is_trusted())
    }

    /// Where `content` stands, with what decided it.
    ///
    /// Inheritance is worked out on every call and never stored, so revoking or
    /// changing the main checkout ends it at once.
    pub fn standing(&self, content: &ProjectContent) -> Result<Standing, TrustError> {
        let state = self.read_state()?;
        Ok(state.standing(content, || state.inheritance(content)))
    }

    pub fn roots(&self) -> Result<Vec<ProjectRoot>, TrustError> {
        Ok(self
            .read_state()?
            .grants
            .into_keys()
            .map(ProjectRoot)
            .collect())
    }

    /// Each granted root, in path order, with how many entries are approved in it.
    pub fn grants(&self) -> Result<Vec<(ProjectRoot, usize)>, TrustError> {
        let state = self.read_state()?;
        let approved = |root: &Path| state.entries().filter(|key| key.0 == root).count();
        Ok(state
            .grants
            .keys()
            .map(|root| (ProjectRoot(root.clone()), approved(root)))
            .collect())
    }

    /// Record trust for this root, its content, and the names of its skills. Existing server
    /// approvals stay in place: each is bound to its own definition digest, so an unchanged
    /// definition remains approved while a changed one stops matching. Returns
    /// whether the store changed.
    pub fn grant(&self, content: &ProjectContent) -> Result<bool, TrustError> {
        self.mutate(|state| Ok(state.grant(content)))
    }

    /// Trust `after` in place of `before`, when the project is still trusted with that. Returns
    /// whether it was: it can have been revoked since.
    pub(crate) fn renew(
        &self,
        before: &ProjectContent,
        after: &ProjectContent,
    ) -> Result<bool, TrustError> {
        let mut is_trusted = false;
        self.mutate(|state| {
            let standing = state.standing(before, || state.inheritance(before));
            is_trusted = standing.is_trusted();
            Ok(is_trusted && state.grant(after))
        })?;
        Ok(is_trusted)
    }

    /// Remove trust for `root`, whatever content it was granted for, and every
    /// approval scoped to that root. Returns whether the store changed.
    pub fn revoke(&self, root: &ProjectRoot) -> Result<bool, TrustError> {
        self.mutate(|state| {
            let removed_grant = state.grants.remove(&root.0).is_some();
            let before = state.approvals.len();
            state
                .approvals
                .retain(|(stored, _, _), _| stored != &root.0);
            Ok(removed_grant || state.approvals.len() != before)
        })
    }

    /// Approve one project-scoped entry by exact definition digest.
    ///
    /// The project must be trusted for its current content. Approving in a
    /// worktree that inherits trust grants it for itself, because an approval
    /// belongs to a granted root. Approving the same digest again is idempotent; a
    /// changed digest replaces the old approval only when the person approves the
    /// new definition.
    pub fn approve(
        &self,
        content: &ProjectContent,
        plugin: &str,
        entry: &str,
        definition_sha256: &Sha256Hex,
    ) -> Result<bool, TrustError> {
        validate_approved(plugin)?;
        self.approve_any(content, plugin, entry, definition_sha256)
    }

    /// [`approve`](Self::approve), also of a name that is trusted by itself.
    fn approve_any(
        &self,
        content: &ProjectContent,
        plugin: &str,
        entry: &str,
        definition_sha256: &Sha256Hex,
    ) -> Result<bool, TrustError> {
        validate_plugin(plugin)?;
        validate_entry(entry)?;
        validate_sha256(definition_sha256.as_str(), "the approved definition hash")?;
        let root = content.root.clone();
        self.mutate(|state| {
            // Decided against the store as it is under the lock: the checkout may
            // have been revoked while this waited for it.
            let inherits = !state.granted(content)
                && matches!(state.inheritance(content), Standing::Inherited(_));
            if inherits {
                state.grant(content);
            }
            if !state.granted(content) {
                return Err(TrustError::new(
                    format!(
                        "the project {} is not trusted for its current content",
                        root
                    ),
                    format!("run servo trust grant in {root}, then approve the entry again"),
                ));
            }
            let key = (root.0.clone(), plugin.to_owned(), entry.to_owned());
            let digest = definition_sha256.as_str().to_owned();
            let approved =
                state.approvals.insert(key, digest) != Some(definition_sha256.as_str().to_owned());
            // A grant written here is a change to save, even when the same
            // approval was already recorded.
            Ok(inherits || approved)
        })
    }

    /// Trust the workflow `name` of this project from here on. The project has to be trusted
    /// as it is.
    pub fn trust_workflow(&self, content: &ProjectContent, name: &str) -> Result<bool, TrustError> {
        let hash = content.names().remove(&(WORKFLOWS, name.to_owned()));
        let hash = hash.ok_or_else(|| {
            TrustError::new(
                format!("{} has no workflow called {name}", content.root),
                "check the name of its folder in .servo/workflows",
            )
        })?;
        self.approve_any(content, WORKFLOWS, name, &Sha256Hex::new(hash))
    }

    /// Remove a single entry approval for `root`. Returns whether the store
    /// changed.
    pub fn unapprove(
        &self,
        root: &ProjectRoot,
        plugin: &str,
        entry: &str,
    ) -> Result<bool, TrustError> {
        validate_approved(plugin)?;
        validate_entry(entry)?;
        self.mutate(|state| {
            Ok(state
                .approvals
                .remove(&(root.0.clone(), plugin.to_owned(), entry.to_owned()))
                .is_some())
        })
    }

    /// Approved project-scoped entries for this project's current content.
    ///
    /// Returns an empty list when this exact content is not trusted, so a changed
    /// `.servo.json` cannot carry an old approval into new project behavior. A
    /// linked worktree that qualifies to inherit its checkout's trust has the
    /// checkout's approvals too, beside any it was given itself. Each names the
    /// root it was given in ([`ProjectApproval::root`]). An approval covers a
    /// definition, not the files it runs, so a script it names runs as the
    /// worktree's branch has it.
    pub fn approvals(&self, content: &ProjectContent) -> Result<Vec<ProjectApproval>, TrustError> {
        Ok(self.review(content.clone())?.approvals)
    }

    fn read_state(&self) -> Result<StoreState, TrustError> {
        let text = match crate::config::read_own(&self.path, MOST_STORED) {
            Ok(Some(text)) => text,
            Ok(None) => return Ok(StoreState::default()),
            Err(error) => {
                return Err(TrustError::new(
                    format!(
                        "could not read the trust store {}: {error}",
                        self.path.display()
                    ),
                    "check that the trust store is a readable file owned by you",
                ));
            }
        };
        parse_store(&text, &self.path)
    }

    fn mutate(
        &self,
        change: impl FnOnce(&mut StoreState) -> Result<bool, TrustError>,
    ) -> Result<bool, TrustError> {
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        create_private_dir(parent).map_err(|error| {
            TrustError::new(
                format!(
                    "could not create the trust store directory {}: {error}",
                    parent.display()
                ),
                "check that servo's home directory is writable by you",
            )
        })?;

        let _lock = self.lock_in(parent, LOCK_PATIENCE)?;

        let mut state = self.read_state()?;
        if !change(&mut state)? {
            return Ok(false);
        }
        self.write_state(&state)?;
        Ok(true)
    }

    /// Hold the exclusive lock on the store in `parent` until the returned guard drops,
    /// or fail when it is not free within `limit`.
    fn lock_in(&self, parent: &Path, limit: Duration) -> Result<FileLock, TrustError> {
        let lock_path = lock_beside(&parent.join(TRUST_FILE));
        let lock_file = open_private(
            &lock_path,
            OpenOptions::new().read(true).write(true).create(true),
        )
        .map_err(|error| {
            TrustError::new(
                format!(
                    "could not open the trust store lock {}: {error}",
                    lock_path.display()
                ),
                "check that servo's home directory is writable by you",
            )
        })?;
        lock_exclusive(lock_file, limit).map_err(|error| {
            let hint = match error.kind() {
                std::io::ErrorKind::TimedOut => LOCK_HELD_HINT,
                _ => "check that servo's home directory is writable by you",
            };
            TrustError::new(
                format!(
                    "could not take the trust store lock {}: {error}",
                    lock_path.display()
                ),
                hint,
            )
        })
    }

    fn write_state(&self, state: &StoreState) -> Result<(), TrustError> {
        let mut serialized = Vec::new();
        for (root, digest) in &state.grants {
            let root = root.to_str().ok_or_else(|| {
                TrustError::new(
                    "could not serialize the trust store",
                    "remove non-UTF-8 paths from the trust store",
                )
            })?;
            let mut entry = Map::new();
            entry.insert("root".to_owned(), Value::String(root.to_owned()));
            entry.insert("content_sha256".to_owned(), Value::String(digest.clone()));
            serialized.push(Value::Object(entry));
        }
        let mut object = Map::new();
        object.insert("version".to_owned(), Value::from(TRUST_VERSION));
        object.insert("trusted".to_owned(), Value::Array(serialized));
        if !state.approvals.is_empty() {
            let mut approvals = Vec::new();
            for ((root, plugin, entry), definition) in &state.approvals {
                let root = root.to_str().ok_or_else(|| {
                    TrustError::new(
                        "could not serialize the trust store",
                        "remove non-UTF-8 paths from the trust store",
                    )
                })?;
                let mut approval = Map::new();
                approval.insert("root".to_owned(), Value::String(root.to_owned()));
                approval.insert("plugin".to_owned(), Value::String(plugin.clone()));
                approval.insert("entry".to_owned(), Value::String(entry.clone()));
                approval.insert(
                    "definition_sha256".to_owned(),
                    Value::String(definition.clone()),
                );
                approvals.push(Value::Object(approval));
            }
            object.insert("approvals".to_owned(), Value::Array(approvals));
        }
        let mut text = serde_json::to_string_pretty(&Value::Object(object)).map_err(|error| {
            TrustError::new(
                format!("could not serialize the trust store: {error}"),
                "this is a bug in servo",
            )
        })?;
        text.push('\n');

        if let Err(error) = crate::durable::atomic_write(&self.path, text.as_bytes()) {
            return Err(TrustError::new(
                format!(
                    "could not write the trust store {}: {error}",
                    self.path.display()
                ),
                "check that servo's home directory is writable by you",
            ));
        }
        Ok(())
    }
}

fn parse_store(text: &str, path: &Path) -> Result<StoreState, TrustError> {
    let invalid = |detail: String| {
        TrustError::new(
            format!("the trust store {} is invalid: {detail}", path.display()),
            "fix or remove the trust store; servo trust grant makes a valid store",
        )
    };
    let value: Value = serde_json::from_str(text)
        .map_err(|error| invalid(format!("could not parse JSON: {error}")))?;
    let object = value
        .as_object()
        .ok_or_else(|| invalid("the top level is not an object".to_owned()))?;
    let version = object
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid("version is missing or not a whole number".to_owned()))?;
    if version == 1 {
        if let Some(key) = object
            .keys()
            .find(|key| !matches!(key.as_str(), "version" | "trusted_roots"))
        {
            return Err(invalid(format!("unknown field {key}")));
        }
        let entries = object
            .get("trusted_roots")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("trusted_roots is missing or not an array".to_owned()))?;
        for entry in entries {
            let value = entry
                .as_str()
                .ok_or_else(|| invalid("a trusted root is not a string".to_owned()))?;
            ProjectRoot::from_stored(value)
                .map_err(|error| invalid(format!("{} ({})", error.problem(), error.hint())))?;
        }
        // Root-only grants from version 1 are not upgraded to content-bound
        // trust: the project must be granted again under the content digest.
        return Ok(StoreState::default());
    }
    if version != TRUST_VERSION {
        return Err(TrustError::new(
            format!(
                "the trust store {} uses version {version}, but this build supports version {TRUST_VERSION}",
                path.display()
            ),
            "upgrade servo, or remove the trust store to start over",
        ));
    }
    if let Some(key) = object
        .keys()
        .find(|key| !matches!(key.as_str(), "version" | "trusted" | "approvals"))
    {
        return Err(invalid(format!("unknown field {key}")));
    }
    let entries = object
        .get("trusted")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("trusted is missing or not an array".to_owned()))?;
    let mut grants = BTreeMap::new();
    for entry in entries {
        let entry = entry
            .as_object()
            .ok_or_else(|| invalid("a trusted entry is not an object".to_owned()))?;
        if let Some(key) = entry
            .keys()
            .find(|key| !matches!(key.as_str(), "root" | "content_sha256"))
        {
            return Err(invalid(format!("unknown field {key} in a trusted entry")));
        }
        let root = entry.get("root").and_then(Value::as_str).ok_or_else(|| {
            invalid("a trusted entry's root is missing or not a string".to_owned())
        })?;
        let root = ProjectRoot::from_stored(root)
            .map_err(|error| invalid(format!("{} ({})", error.problem(), error.hint())))?;
        let digest = entry
            .get("content_sha256")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                invalid("a trusted entry's content_sha256 is missing or not a string".to_owned())
            })?;
        if digest.len() != 64
            || !digest
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err(invalid(format!(
                "the content hash {digest} is not 64 lowercase hex digits"
            )));
        }
        if grants.contains_key(root.as_path()) {
            return Err(invalid(format!(
                "the project root {root} appears more than once"
            )));
        }
        grants.insert(root.0, digest.to_owned());
    }
    let mut approvals = BTreeMap::new();
    if let Some(value) = object.get("approvals") {
        let entries = value
            .as_array()
            .ok_or_else(|| invalid("approvals is not an array".to_owned()))?;
        for entry in entries {
            let entry = entry
                .as_object()
                .ok_or_else(|| invalid("an approval is not an object".to_owned()))?;
            if let Some(key) = entry.keys().find(|key| {
                !matches!(
                    key.as_str(),
                    "root" | "plugin" | "entry" | "definition_sha256"
                )
            }) {
                return Err(invalid(format!("unknown field {key} in an approval")));
            }
            let root = entry.get("root").and_then(Value::as_str).ok_or_else(|| {
                invalid("an approval's root is missing or not a string".to_owned())
            })?;
            let root = ProjectRoot::from_stored(root)
                .map_err(|error| invalid(format!("{} ({})", error.problem(), error.hint())))?;
            if !grants.contains_key(root.as_path()) {
                return Err(invalid(format!(
                    "an approval names {root}, which is not a trusted project root"
                )));
            }
            let plugin = entry.get("plugin").and_then(Value::as_str).ok_or_else(|| {
                invalid("an approval's plugin is missing or not a string".to_owned())
            })?;
            validate_plugin(plugin)
                .map_err(|error| invalid(format!("{} ({})", error.problem(), error.hint())))?;
            let entry_name = entry.get("entry").and_then(Value::as_str).ok_or_else(|| {
                invalid("an approval's entry is missing or not a string".to_owned())
            })?;
            validate_entry(entry_name)
                .map_err(|error| invalid(format!("{} ({})", error.problem(), error.hint())))?;
            let definition = entry
                .get("definition_sha256")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    invalid("an approval's definition_sha256 is missing or not a string".to_owned())
                })?;
            validate_sha256(definition, "the approved definition hash")
                .map_err(|error| invalid(format!("{} ({})", error.problem(), error.hint())))?;
            let key = (root.0.clone(), plugin.to_owned(), entry_name.to_owned());
            if approvals.contains_key(&key) {
                return Err(invalid(format!(
                    "the project entry {plugin}/{entry_name} at {root} is approved more than once"
                )));
            }
            approvals.insert(key, definition.to_owned());
        }
    }
    Ok(StoreState { grants, approvals })
}

fn validate_plugin(plugin: &str) -> Result<(), TrustError> {
    if plugin.is_empty()
        || plugin.len() > MAX_PLUGIN_ID_LEN
        || !plugin
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(TrustError::new(
            format!("the plugin id {plugin} is not valid for an approval"),
            "use the plugin's short id, such as mcp",
        ));
    }
    Ok(())
}

/// Refuse an approval in the name of a kind that is trusted by name, which the store keeps in
/// the same place.
fn validate_approved(plugin: &str) -> Result<(), TrustError> {
    validate_plugin(plugin)?;
    if TRUSTED_BY_NAME.contains(&plugin) {
        return Err(TrustError::new(
            format!("{plugin} are trusted by name and have no entries to approve"),
            "run servo trust grant in the project to trust those it has",
        ));
    }
    Ok(())
}

fn validate_entry(entry: &str) -> Result<(), TrustError> {
    if entry.is_empty()
        || entry.len() > MAX_APPROVAL_FIELD_LEN
        || entry.trim() != entry
        || entry.chars().any(char::is_control)
    {
        return Err(TrustError::new(
            format!("the entry name {entry} is not valid for an approval"),
            "use the name of one project-scoped entry",
        ));
    }
    Ok(())
}

fn validate_sha256(hash: &str, what: &str) -> Result<(), TrustError> {
    if hash.len() != 64
        || !hash
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, 'a'..='f'))
    {
        return Err(TrustError::new(
            format!("{what} {hash} is not 64 lowercase hex digits"),
            "compute the hash from the exact definition",
        ));
    }
    Ok(())
}

/// Make `path` a folder for the owner alone, also when it is there.
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    files::private_dir(path)?;
    let mode = fs::metadata(path)?.permissions().mode();
    if mode & 0o077 != 0 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn open_private(path: &Path, options: &mut OpenOptions) -> std::io::Result<fs::File> {
    #[cfg(unix)]
    options.mode(0o600);
    let file = options.open(path)?;
    #[cfg(unix)]
    if fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Resolved trust for one project root, and the guard future project-scoped
/// registration must pass through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectTrust {
    content: ProjectContent,
    trusted: bool,
    why: Option<String>,
}

impl ProjectTrust {
    pub fn resolve(cwd: &Path, store: &TrustStore) -> Result<Self, TrustError> {
        Ok(Self::from(&store.review(ProjectContent::resolve(cwd)?)?))
    }

    pub fn new(content: ProjectContent, trusted: bool) -> Self {
        Self {
            content,
            trusted,
            why: None,
        }
    }

    /// Why a worktree of a trusted checkout is not trusted, when that is the case.
    pub fn why(&self) -> Option<&str> {
        self.why.as_deref()
    }

    pub fn root(&self) -> &ProjectRoot {
        self.content.root()
    }

    pub fn content(&self) -> &ProjectContent {
        &self.content
    }

    pub fn is_trusted(&self) -> bool {
        self.trusted
    }

    /// Refuse project-scoped registration unless the project is trusted.
    pub fn authorize_registration(&self, feature: &str) -> Result<(), TrustError> {
        if self.trusted {
            return Ok(());
        }
        Err(TrustError::new(
            format!(
                "{feature} is project-scoped, but {} is not trusted",
                self.root()
            ),
            format!(
                "run servo trust grant in {} to trust its project config",
                self.root()
            ),
        ))
    }
}

impl From<&TrustReview> for ProjectTrust {
    fn from(review: &TrustReview) -> Self {
        Self {
            content: review.content.clone(),
            trusted: review.is_trusted(),
            why: match &review.standing {
                Standing::Untrusted(why) => why.clone(),
                Standing::Granted | Standing::Inherited(_) | Standing::ForThisRun => None,
            },
        }
    }
}

#[cfg(test)]
mod tests;
