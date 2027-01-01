//! The shadow repository: restore points for a checkout, kept in a git
//! repository the session owns.
//!
//! Every method is synchronous and blocking; a caller on an async runtime wraps
//! them in `spawn_blocking`. The checkout's own git is never run, and the one
//! thing read from its configuration is the object format, which a new shadow
//! takes so that it can borrow the checkout's objects through `alternates`.
//! Everything written goes to the shadow's own object directory.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use servo_agent_plugin_sdk::read_unlinked;

use crate::git::{self, Refusal, Repo};
use crate::settings::Settings;

/// The shadow's git settings, pinned so no machine's defaults decide them: a
/// reflog must never keep dropped rows reachable, no hook or collection may run
/// that nobody asked for, and no file may have its line endings or mode
/// rewritten on its way in or out.
const SETTINGS: [(&str, &str); 9] = [
    ("core.bare", "false"),
    ("core.logAllRefUpdates", "false"),
    ("core.hooksPath", "/dev/null"),
    ("core.fsmonitor", "false"),
    ("core.autocrlf", "false"),
    ("core.safecrlf", "false"),
    ("core.symlinks", "true"),
    ("core.filemode", "true"),
    ("gc.auto", "0"),
];

/// The line of the shadow's config that what Servo sets follows. What `git init` wrote is
/// above it, and everything below it is replaced as one.
const KEPT_BELOW: &str = "# Servo writes everything below this line.\n";

/// The attributes the shadow applies to every path, in place of the checkout's:
/// none of the conversions git can make between a file and its blob, and nothing that
/// says a file has no lines to compare.
const NEUTRAL_ATTRIBUTES: &str = "* -text -ident -filter -working-tree-encoding !diff\n";

/// Where the settings are kept in the shadow's config, for an opener that has
/// none of its own.
const MAX_HISTORY_KEY: &str = "servo.maxhistory";
const MAX_FILE_SIZE_KEY: &str = "servo.maxfilesize";
const EXCLUDE_KEY: &str = "servo.exclude";

/// The file in the repository that lists what was too large to capture, by path, each
/// ended by a zero byte.
const TOO_LARGE_FILE: &str = "servo-too-large";

/// The most that is read of the checkout's own ignore rules. People write them by hand.
const MAX_EXCLUDE_BYTES: u64 = 1024 * 1024;

/// One lock per shadow repository, shared by every handle to it in the process.
static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();

fn lock_for(repo: PathBuf) -> Arc<Mutex<()>> {
    let mut locks = LOCKS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    Arc::clone(locks.entry(repo).or_default())
}

fn io_refusal(action: &str, path: &Path, error: &std::io::Error) -> Refusal {
    Refusal::new(format!("could not {action} {}: {error}", path.display()))
}

/// Create `path` and any missing parents, readable by the user alone.
fn create_private_dir(path: &Path) -> Result<(), Refusal> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(path)
        .map_err(|error| io_refusal("create", path, &error))
}

/// Write `contents` unless `path` already holds them. Whether it wrote.
fn write_if_changed(path: &Path, contents: &[u8]) -> Result<bool, Refusal> {
    if fs::read(path).is_ok_and(|existing| existing == contents) {
        return Ok(false);
    }
    fs::write(path, contents).map_err(|error| io_refusal("write", path, &error))?;
    Ok(true)
}

/// Pin [`SETTINGS`] in the shadow's own config, and keep `settings` there when there are any.
///
/// The file is written here and not by `git config`, which takes a process for each key: a
/// session's first message waits for all of them.
fn configure(repo: &Repo, git_dir: &Path, settings: Option<&Settings>) -> Result<(), Refusal> {
    let path = git_dir.join("config");
    let read = || match fs::read(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        read => read.map_err(|error| io_refusal("read", &path, &error)),
    };
    let mut config = read()?;
    match position(&config, KEPT_BELOW) {
        // The opener has no settings of its own, and all the rest is there.
        Some(_) if settings.is_none() => return Ok(()),
        Some(kept) => config.truncate(kept),
        None if position(&config, "[servo]").is_some() => {
            // Set key by key by a Servo before this one. A later value replaces an earlier
            // one, except for the patterns, which would add up.
            if settings.is_none() {
                return Ok(());
            }
            repo.output(&["config", "--unset-all", EXCLUDE_KEY], b"")?;
            config = read()?;
        }
        None => {}
    }
    if !config.is_empty() && !config.ends_with(b"\n") {
        config.push(b'\n');
    }
    config.extend_from_slice(KEPT_BELOW.as_bytes());
    config.extend_from_slice(config_text(settings).as_bytes());
    replace_if_changed(&path, &config)
}

/// Where `text` begins in `bytes`.
fn position(bytes: &[u8], text: &str) -> Option<usize> {
    bytes
        .windows(text.len())
        .position(|window| window == text.as_bytes())
}

/// [`SETTINGS`] and `settings` as a git config file has them.
fn config_text(settings: Option<&Settings>) -> String {
    let mut set: Vec<(&str, String)> = SETTINGS
        .iter()
        .map(|(key, value)| (*key, (*value).to_owned()))
        .collect();
    if let Some(settings) = settings {
        set.push((MAX_HISTORY_KEY, settings.max_history.to_string()));
        set.push((MAX_FILE_SIZE_KEY, settings.max_file_size.to_string()));
        let patterns = settings.exclude.iter();
        set.extend(patterns.map(|pattern| (EXCLUDE_KEY, quoted(pattern))));
    }
    let mut text = String::new();
    let mut within = "";
    for (key, value) in &set {
        let (section, name) = key.split_once('.').unwrap_or(("servo", key));
        if section != within {
            text.push_str(&format!("[{section}]\n"));
            within = section;
        }
        text.push_str(&format!("\t{name} = {value}\n"));
    }
    text
}

/// `value` as a git config file quotes one, so that no character in it ends the value or
/// starts a comment.
fn quoted(value: &str) -> String {
    let mut text = String::from("\"");
    for character in value.chars() {
        match character {
            '"' => text.push_str("\\\""),
            '\\' => text.push_str("\\\\"),
            '\n' => text.push_str("\\n"),
            character => text.push(character),
        }
    }
    text.push('"');
    text
}

/// Put `contents` in place of what `path` holds, unless it already holds them. A reader, or
/// a Servo that dies here, finds one or the other whole.
fn replace_if_changed(path: &Path, contents: &[u8]) -> Result<(), Refusal> {
    let beside = path.with_extension(format!("servo-{}", std::process::id()));
    if fs::read(path).is_ok_and(|existing| existing == contents) {
        return Ok(());
    }
    fs::write(&beside, contents)
        .and_then(|()| fs::rename(&beside, path))
        .map_err(|error| {
            let _ = fs::remove_file(&beside);
            io_refusal("write", path, &error)
        })
}

/// What `configure` last kept, or the defaults where it kept nothing.
fn recorded_settings(repo: &Repo) -> Result<Settings, Refusal> {
    let mut settings = Settings::default();
    let max = repo.output(&["config", "--get", MAX_HISTORY_KEY], b"")?;
    if max.success
        && let Ok(max_history) = String::from_utf8_lossy(&max.stdout).trim().parse()
    {
        settings.max_history = max_history;
    }
    let largest = repo.output(&["config", "--get", MAX_FILE_SIZE_KEY], b"")?;
    if largest.success
        && let Ok(max_file_size) = String::from_utf8_lossy(&largest.stdout).trim().parse()
    {
        settings.max_file_size = max_file_size;
    }
    let exclude = repo.output(&["config", "-z", "--get-all", EXCLUDE_KEY], b"")?;
    if exclude.success {
        settings.exclude = exclude
            .stdout
            .split(|byte| *byte == 0)
            .filter(|pattern| !pattern.is_empty())
            .map(|pattern| String::from_utf8_lossy(pattern).into_owned())
            .collect();
    }
    Ok(settings)
}

/// The space `path` and everything below it take on disk. What cannot be read counts as
/// nothing.
fn space(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    let below = fs::read_dir(path).into_iter().flatten().flatten();
    let below: u64 = match meta.is_dir() {
        true => below.map(|entry| space(&entry.path())).sum(),
        false => 0,
    };
    below + std::os::unix::fs::MetadataExt::blocks(&meta) * 512
}

/// The ignore rule for the one file at `path`, relative to the checkout's root.
fn rule_for(path: &[u8]) -> Vec<u8> {
    let mut rule = vec![b'/'];
    for byte in path {
        if matches!(byte, b'\\' | b'*' | b'?' | b'[' | b' ') {
            rule.push(b'\\');
        }
        rule.push(*byte);
    }
    rule
}

/// The git directory of the checkout at `root`, and the one that every worktree of its
/// repository shares, found by reading files only: the checkout's own git is never run,
/// because its configuration is code the checkout controls. `None` when `root` has no
/// `.git`.
fn git_dirs(root: &Path) -> Result<Option<(PathBuf, PathBuf)>, Refusal> {
    let dot_git = root.join(".git");
    let metadata = match fs::metadata(&dot_git) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_refusal("read", &dot_git, &error)),
    };
    let git_dir = if metadata.is_dir() {
        dot_git
    } else {
        let text =
            fs::read_to_string(&dot_git).map_err(|error| io_refusal("read", &dot_git, &error))?;
        let target = text
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("gitdir:"))
            .map(str::trim)
            .filter(|target| !target.is_empty())
            .ok_or_else(|| {
                Refusal::new(format!(
                    "{} is not a pointer to a git directory",
                    dot_git.display()
                ))
            })?;
        // `join` keeps an absolute target as it is and resolves a relative one.
        root.join(target)
    };
    let common = match fs::read_to_string(git_dir.join("commondir")) {
        Ok(text) => git_dir.join(text.trim()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => git_dir.clone(),
        Err(error) => return Err(io_refusal("read", &git_dir.join("commondir"), &error)),
    };
    let common = fs::canonicalize(&common).map_err(|error| {
        Refusal::new(format!(
            "the git directory {} is not there: {error}",
            common.display()
        ))
    })?;
    Ok(Some((git_dir, common)))
}

/// What caused a restore point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The state a session started from.
    Start,
    /// A bash tool call.
    Call,
    /// Changes nobody checkpointed, found by the next snapshot.
    Outside,
    /// An `/undo`.
    Undo,
}

/// One restore point: the state before a change and the state after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) seq: u64,
    pub(crate) label: String,
    pub(crate) kind: Kind,
    pub(crate) call: Option<String>,
    pub(crate) prompt: Option<String>,
    pub(crate) files: usize,
    /// When the row was recorded, in seconds since the Unix epoch.
    pub(crate) at: i64,
    /// The commit holding the state before the change.
    pub(crate) before: String,
    /// The commit holding the state after it.
    pub(crate) after: String,
    /// The commit of the checkout that both states belong to, unless a Servo before this
    /// was written down made the row.
    pub(crate) checkout: Option<String>,
}

/// What an undo did to the work tree, by path relative to the checkout root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Undone {
    /// Files that existed and were put back as they were.
    pub(crate) changed_back: Vec<String>,
    /// Files that had been deleted and are back.
    pub(crate) recreated: Vec<String>,
    /// Files that had been created since and are gone.
    pub(crate) removed: Vec<String>,
    /// Paths changed outside any checkpoint before the undo, which were
    /// recorded first and then reverted with the rest.
    pub(crate) outside: Vec<String>,
    /// Files the restore point has that are too large to capture now, which stay as they
    /// are.
    pub(crate) too_large: Vec<String>,
}

/// What a snapshot did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Taken {
    /// The restore point it made. `None` when nothing changed since the last snapshot, or
    /// when this is the first one, which is the baseline and not a restore point.
    pub(crate) row: Option<Row>,
    /// Files that are left out, because they are too large.
    pub(crate) too_large: Vec<String>,
}

/// Where the newest state is.
const HEAD_REF: &str = "refs/servo/head";

/// The refs holding one row each, named by sequence number.
const ROWS_REF: &str = "refs/servo/checkpoints";

/// Every row of `repo`, newest first.
fn rows_of(repo: &Repo) -> Result<Vec<Row>, Refusal> {
    let raw = repo.output(
        &[
            "for-each-ref",
            "--format=%(refname)%01%(objectname)%01%(parent)%01%(committerdate:unix)%01%(contents)%00",
            ROWS_REF,
        ],
        b"",
    )?;
    let raw = raw.bytes()?;
    let text = String::from_utf8_lossy(&raw);
    let mut rows = text
        .split('\0')
        .filter(|record| !record.trim().is_empty())
        .map(parse_row)
        .collect::<Result<Vec<_>, _>>()?;
    rows.sort_by(|a, b| b.seq.cmp(&a.seq));
    Ok(rows)
}

/// The marker that rows were dropped, so what only they held can go.
const PRUNE_DUE: &str = "prune-due";

/// The file in the shadow that holds the number of the last row recorded before
/// the owner's latest message. It is in the repository so that a history that
/// starts over takes it along.
const MESSAGE_FILE: &str = "servo-message";

/// What a label becomes when nothing is left of it.
const UNLABELLED: &str = "(unlabelled)";

/// The longest a prompt is kept, in characters.
const PROMPT_LIMIT: usize = 60;

fn row_ref(seq: u64) -> String {
    format!("{ROWS_REF}/{seq:06}")
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Call => "call",
            Self::Outside => "outside",
            Self::Undo => "undo",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [Self::Start, Self::Call, Self::Outside, Self::Undo]
            .into_iter()
            .find(|kind| kind.as_str() == text)
    }
}

/// `text` as one line fit for a commit message: every control character, line
/// breaks among them, becomes a space. A label and a prompt are model and user
/// text, and a line break in either would let it write a trailer of its own.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// The line of a commit's message with the commit the checkout was at.
const CHECKOUT_TRAILER: &str = "Servo-Checkout";

/// That line, for a state whose files belong to `checkout`.
fn checkout_line(checkout: Option<&str>) -> String {
    checkout.map_or_else(String::new, |id| format!("{CHECKOUT_TRAILER}: {id}\n"))
}

/// What `key` says below the first paragraph of a commit's message.
fn trailer<'a>(message: &'a str, key: &str) -> Option<&'a str> {
    let (_, trailers) = message.split_once("\n\n")?;
    trailers
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(": "))
}

/// A state that a ref names, such as the newest one.
#[derive(Debug, Clone)]
struct State {
    commit: String,
    tree: String,
    /// When it was kept, in seconds since the Unix epoch.
    at: i64,
    /// The commit the checkout was at then, unless a Servo before this was written down kept
    /// the state.
    checkout: Option<String>,
}

/// How a path differs between two states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Added,
    Modified,
    Deleted,
    TypeChanged,
}

/// One path that differs between two states.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Change {
    status: Status,
    path: String,
    /// Whether the name git printed was not valid text, so `path` is a stand-in
    /// that names no file on disk.
    lossy: bool,
    /// A nested repository, which a restore never enters.
    gitlink: bool,
    /// The mode and blob id the path has in the older of the two states.
    old_mode: String,
    old_oid: String,
    /// The same in the newer one.
    new_mode: String,
    new_oid: String,
}

/// The changes `git diff-tree -r -z --raw` printed: for each, a
/// `:<old mode> <new mode> <old id> <new id> <status>` field and then the path.
fn parse_changes(raw: &[u8]) -> Result<Vec<Change>, Refusal> {
    let mut fields = raw
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    let mut changes = Vec::new();
    while let Some(meta) = fields.next() {
        let meta = String::from_utf8_lossy(meta);
        let raw_path = fields
            .next()
            .ok_or_else(|| Refusal::new("git diff-tree ended in the middle of a change"))?;
        let (path, lossy) = match std::str::from_utf8(raw_path) {
            Ok(path) => (path.to_owned(), false),
            Err(_) => (String::from_utf8_lossy(raw_path).into_owned(), true),
        };
        let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, old_oid, new_oid, status] = parts.as_slice() else {
            return Err(Refusal::new(format!("git diff-tree said {meta:?}")));
        };
        let status = match status.chars().next() {
            Some('A') => Status::Added,
            Some('M') => Status::Modified,
            Some('D') => Status::Deleted,
            Some('T') => Status::TypeChanged,
            _ => return Err(Refusal::new(format!("git diff-tree said {meta:?}"))),
        };
        changes.push(Change {
            status,
            path,
            lossy,
            gitlink: *old_mode == "160000" || *new_mode == "160000",
            old_mode: (*old_mode).to_owned(),
            old_oid: (*old_oid).to_owned(),
            new_mode: (*new_mode).to_owned(),
            new_oid: (*new_oid).to_owned(),
        });
    }
    Ok(changes)
}

/// A row from a `for-each-ref` record: the ref, the commit it names, that
/// commit's parent, its committer date, and its message.
fn parse_row(record: &str) -> Result<Row, Refusal> {
    let damaged = |what: &str| {
        Refusal::hinted(
            format!("a checkpoint is unreadable: {what}"),
            "the checkpoint store may have been edited",
        )
    };
    let fields: Vec<&str> = record.trim_start_matches('\n').split('\u{1}').collect();
    let [name, after, before, at, message] = fields.as_slice() else {
        return Err(damaged("a record has the wrong shape"));
    };
    let seq = name
        .rsplit('/')
        .next()
        .and_then(|seq| seq.parse().ok())
        .ok_or_else(|| damaged(name))?;
    let label = message
        .split_once("\n\n")
        .map_or(*message, |(label, _)| label);
    let trailer = |key: &str| trailer(message, key);
    Ok(Row {
        seq,
        label: label.trim().to_owned(),
        kind: trailer("Servo-Kind")
            .and_then(Kind::parse)
            .ok_or_else(|| damaged(&format!("{name} has no kind")))?,
        call: trailer("Servo-Call").map(str::to_owned),
        prompt: trailer("Servo-Prompt").map(str::to_owned),
        files: trailer("Servo-Files")
            .and_then(|files| files.parse().ok())
            .ok_or_else(|| damaged(&format!("{name} has no file count")))?,
        at: at
            .parse()
            .map_err(|_| damaged(&format!("{name} has no date")))?,
        before: (*before).to_owned(),
        after: (*after).to_owned(),
        checkout: trailer(CHECKOUT_TRAILER).map(str::to_owned),
    })
}

/// Whether the only errors in `stderr` are nested repositories with no commit,
/// which git cannot record and which `git add --ignore-errors` skips.
fn only_empty_nested_repositories(stderr: &str) -> bool {
    let errors: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("error:") || line.starts_with("fatal:"))
        .collect();
    !errors.is_empty()
        && errors.iter().all(|line| {
            line.contains("does not have a commit checked out")
                || line.contains("unable to index file")
        })
}

pub(crate) fn unix_now() -> i64 {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    i64::try_from(seconds).unwrap_or(i64::MAX)
}

/// What a snapshot found: the work tree's state, and the row it made when that
/// state was new.
struct Captured {
    tree: String,
    recorded: Option<(Row, Vec<Change>)>,
    /// Files that are left out, because they are too large.
    too_large: Vec<String>,
}

/// Who and what a row is for.
struct RowSpec<'a> {
    kind: Kind,
    label: &'a str,
    call: Option<&'a str>,
    prompt: Option<&'a str>,
}

/// The file in the plugin's directory that names the checkout a history is of.
const CHECKOUT_FILE: &str = "checkout";

/// The file in the plugin's directory that says an earlier history was removed to free
/// disk space. It outlives the removal, which a new history would otherwise hide.
const REMOVED_FILE: &str = "history-removed";

/// Whether restore points that this session had were removed to free disk space.
///
/// Servo removes the repository of a session that is closed, and nothing else here, so a
/// checkout that is named beside no repository had one.
pub(crate) fn history_was_removed(plugin_dir: &Path) -> bool {
    plugin_dir.join(REMOVED_FILE).exists()
        || (plugin_dir.join(CHECKOUT_FILE).exists() && !plugin_dir.join("repo").is_dir())
}

/// Drop the history under `plugin_dir` when it is of another checkout than
/// `root`: a session that was moved must not have an undo write the old folder's
/// files over the new ones. A history that names none is taken to be of `root`,
/// and whoever moves a session names it first ([`remember_checkout`]).
fn start_over_in_another_checkout(plugin_dir: &Path, root: &Path) -> Result<(), Refusal> {
    let lock = lock_for(plugin_dir.join("repo"));
    let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
    let marker = plugin_dir.join(CHECKOUT_FILE);
    let named = root.as_os_str().as_encoded_bytes();
    match fs::read(&marker) {
        Ok(of) if of == named => {
            if history_was_removed(plugin_dir) {
                let removed = plugin_dir.join(REMOVED_FILE);
                fs::write(&removed, "").map_err(|error| io_refusal("write", &removed, &error))?;
            }
            return Ok(());
        }
        Ok(_) => {
            let repo = plugin_dir.join("repo");
            match fs::remove_dir_all(&repo) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(io_refusal("remove", &repo, &error));
                }
                _ => {}
            }
            for file in ["index", REMOVED_FILE] {
                let file = plugin_dir.join(file);
                match fs::remove_file(&file) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        return Err(io_refusal("remove", &file, &error));
                    }
                    _ => {}
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_refusal("read", &marker, &error)),
    }
    fs::write(&marker, named).map_err(|error| io_refusal("write", &marker, &error))
}

/// Name `checkout` as the one the history under `plugin_dir` is of, when there is
/// a history that names none.
///
/// # Errors
///
/// The name could not be written.
pub(crate) fn remember_checkout(plugin_dir: &Path, checkout: &Path) -> std::io::Result<()> {
    let marker = plugin_dir.join(CHECKOUT_FILE);
    if !plugin_dir.join("repo").is_dir() || marker.exists() {
        return Ok(());
    }
    let checkout = fs::canonicalize(checkout).unwrap_or_else(|_| checkout.to_path_buf());
    fs::write(marker, checkout.as_os_str().as_encoded_bytes())
}

mod arrived;

pub(crate) mod compared;

pub(crate) use compared::{Compared, Now, Since};

mod compact;

pub(crate) use compact::compacting_is_due;

/// The restore points of one checkout, kept in a shadow git repository.
#[derive(Debug)]
pub(crate) struct Shadow {
    repo: Repo,
    root: PathBuf,
    plugin_dir: PathBuf,
    /// The checkout's own git directory, where its `HEAD` is.
    git_dir: PathBuf,
    /// The git directory shared by its worktrees, where its own
    /// `info/exclude` is.
    common: PathBuf,
    max_history: usize,
    max_file_size: u64,
    /// The configured patterns written after the checkout's own ignore rules.
    exclude: Vec<String>,
    lock: Arc<Mutex<()>>,
    /// What this handle last found, so that a look at files that have not changed since is
    /// one look and not a capture.
    last: Mutex<Last>,
}

/// What a handle remembers. Each part names what on disk it holds for, since another handle
/// to the same repository can move it on.
#[derive(Debug, Default)]
struct Last {
    captured: Option<CapturedIndex>,
    head: Option<State>,
}

/// The tree that the index held when it was last captured.
#[derive(Debug)]
struct CapturedIndex {
    index: Stamp,
    tree: String,
    /// The nested repositories, which git keeps finding because no capture has them.
    nested: BTreeSet<Vec<u8>>,
}

/// Which version of a file this is.
#[derive(Debug, PartialEq, Eq)]
struct Stamp {
    inode: u64,
    size: u64,
    changed: (i64, i64),
}

impl Stamp {
    fn of(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt as _;
        let meta = fs::metadata(path).ok()?;
        Some(Self {
            inode: meta.ino(),
            size: meta.size(),
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

/// How the work tree differs from the index, as paths that each end in a zero byte.
struct Found {
    /// Files of the index that were changed or removed, and ones that were only touched.
    changed: Vec<u8>,
    /// What the index does not have and no rule skips.
    others: Vec<u8>,
    /// What the index has though a rule skips it now.
    ignored: Vec<u8>,
}

fn paths(listed: &[u8]) -> impl Iterator<Item = &[u8]> {
    listed
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
}

/// The most changed files that are captured one by one. Beyond it git looks at every file.
const FEW: usize = 1_000;

/// The work tree, ready to be captured.
struct Synced {
    /// How it differs from the index, unless the rules changed after that was asked.
    found: Option<Found>,
    /// The files that are too large, by path.
    too_large: Vec<String>,
}

impl Shadow {
    /// The shadow for the checkout at `root`, kept under `plugin_dir`, which
    /// must exist. `None` when `root` is not a git checkout.
    ///
    /// `Some` settings are recorded in the shadow and used; `None` uses what was
    /// last recorded. The hooks, which hold the session's config, record it, and
    /// `/undo` reads it: the build of the plugin that registers `/undo` may have
    /// been made for another directory, whose settings are not this session's.
    pub(crate) fn open(
        plugin_dir: &Path,
        root: &Path,
        settings: Option<&Settings>,
    ) -> Result<Option<Self>, Refusal> {
        Self::open_with(plugin_dir, root, settings, &[])
    }

    /// [`Shadow::open`] with `overrides` replacing environment variables in the
    /// lookup of the user's global ignore file.
    fn open_with(
        plugin_dir: &Path,
        root: &Path,
        settings: Option<&Settings>,
        overrides: &[(&str, &Path)],
    ) -> Result<Option<Self>, Refusal> {
        let Some((checkout_git, common)) = git_dirs(root)? else {
            return Ok(None);
        };
        let root = fs::canonicalize(root).map_err(|error| io_refusal("read", root, &error))?;
        let plugin_dir =
            fs::canonicalize(plugin_dir).map_err(|error| io_refusal("read", plugin_dir, &error))?;
        // A shadow inside the work tree would be snapshotted into itself, and
        // every snapshot would differ from the last.
        if plugin_dir.starts_with(&root) {
            return Err(Refusal::new(format!(
                "the checkpoint directory {} is inside the checkout {}",
                plugin_dir.display(),
                root.display()
            )));
        }
        let objects = common.join("objects");
        if !objects.is_dir() {
            return Err(Refusal::new(format!(
                "{} is not a directory, so there are no objects to borrow",
                objects.display()
            )));
        }
        // Alternates is a line-per-path file: a path with a line break in it
        // would name two.
        let objects_line = objects.to_string_lossy();
        if objects_line.contains('\n') {
            return Err(Refusal::new(format!(
                "{objects_line:?} has a line break in it, which the shadow cannot borrow from"
            )));
        }

        let git_dir = plugin_dir.join("repo");
        start_over_in_another_checkout(&plugin_dir, &root)?;
        create_private_dir(&git_dir)?;
        if !git_dir.join("HEAD").is_file() {
            // Alternates are only usable between repositories of one format.
            git::init_bare(&root, &git_dir, git::object_format(&root, &common)?)?;
        }
        let repo = Repo::new(
            git_dir.clone(),
            root.clone(),
            plugin_dir.join("index"),
            git::user_excludes_file(&root, overrides)?,
        );
        let lock = lock_for(fs::canonicalize(&git_dir).unwrap_or_else(|_| git_dir.clone()));
        {
            let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
            configure(&repo, &git_dir, settings)?;
        }
        let settings = match settings {
            Some(settings) => settings.clone(),
            None => recorded_settings(&repo)?,
        };

        let alternates = git_dir.join("objects/info");
        create_private_dir(&alternates)?;
        write_if_changed(
            &alternates.join("alternates"),
            format!("{objects_line}\n").as_bytes(),
        )?;
        let info = git_dir.join("info");
        create_private_dir(&info)?;
        // The checkout's attributes would convert line endings, expand `$Id$`, or
        // re-encode a file on its way in or out, so what an undo wrote back would
        // not be what it recorded. `info/attributes` outranks every other source.
        write_if_changed(&info.join("attributes"), NEUTRAL_ATTRIBUTES.as_bytes())?;

        let shadow = Self {
            repo,
            root,
            plugin_dir,
            git_dir: checkout_git,
            common,
            max_history: settings.max_history,
            max_file_size: settings.max_file_size,
            exclude: settings.exclude,
            lock,
            last: Mutex::default(),
        };
        {
            let _guard = shadow.guard();
            shadow.sync_rules()?;
        }
        Ok(Some(shadow))
    }

    /// Bring the shadow's ignore rules up to date with the checkout's own
    /// `.git/info/exclude`, then the configured patterns and the files that are too large. Run on every snapshot,
    /// because the person edits the first while a session runs. A command can write that
    /// one too, and read the copy, so a link in its place is not followed. The caller
    /// holds the lock.
    fn sync_rules(&self) -> Result<(), Refusal> {
        let mut exclude = read_unlinked(&self.common, Path::new("info/exclude"), MAX_EXCLUDE_BYTES)
            .unwrap_or_default();
        let too_large = self.too_large();
        let more = !self.exclude.is_empty() || !too_large.is_empty();
        if more && !exclude.is_empty() && !exclude.ends_with(b"\n") {
            exclude.push(b'\n');
        }
        for pattern in &self.exclude {
            exclude.extend_from_slice(pattern.as_bytes());
            exclude.push(b'\n');
        }
        for path in &too_large {
            exclude.extend(rule_for(path));
            exclude.push(b'\n');
        }
        let info = self.plugin_dir.join("repo/info");
        if write_if_changed(&info.join("exclude"), &exclude)? {
            self.rebaseline_locked()?;
        }
        Ok(())
    }

    /// The files that were found to be too large, relative to the checkout's root.
    fn too_large(&self) -> Vec<Vec<u8>> {
        let listed = fs::read(self.plugin_dir.join("repo").join(TOO_LARGE_FILE));
        listed
            .unwrap_or_default()
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .map(<[u8]>::to_vec)
            .collect()
    }

    /// Bring the ignore rules up to date before a capture, with what is too large for
    /// one. The caller holds the lock.
    fn sync(&self) -> Result<Synced, Refusal> {
        self.sync_rules()?;
        let found = self.look()?;
        self.leave_out_too_large(found)
    }

    /// Compare the work tree with the index. A command waits for this, so git is asked for
    /// everything at once.
    fn look(&self) -> Result<Found, Refusal> {
        let ask = |args: &[&str]| self.repo.output(args, b"")?.bytes();
        let (changed, others, ignored) = std::thread::scope(|scope| {
            // Unlike `ls-files --modified` it looks at the files on several threads. What
            // changed inside a submodule is not captured, so nobody has to look there.
            let args = [
                "diff-files",
                "--name-only",
                "--ignore-submodules=dirty",
                "-z",
            ];
            let changed = scope.spawn(move || ask(&args));
            let ignored = scope.spawn(|| {
                ask(&[
                    "ls-files",
                    "--cached",
                    "--ignored",
                    "--exclude-standard",
                    "-z",
                ])
            });
            let others = ask(&["ls-files", "--others", "--exclude-standard", "-z"]);
            (changed.join(), others, ignored.join())
        });
        let broken = |_| Refusal::new("asking git broke down");
        Ok(Found {
            changed: changed.map_err(broken)??,
            others: others?,
            ignored: ignored.map_err(broken)??,
        })
    }

    /// Leave out what has grown past the size a checkpoint captures, and answer which
    /// files are that large. The caller holds the lock and has synced the rules.
    ///
    /// One that shrinks again stays out: captured anew, it would look like a file that a
    /// call made, and undoing that call would remove it. Only when it is gone is a file of
    /// that name another one.
    ///
    /// A `!` rule in a `.gitignore` that names such a file still has it captured.
    fn leave_out_too_large(&self, found: Found) -> Result<Synced, Refusal> {
        let meta_of = |path: &[u8]| {
            let path = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(path);
            fs::symlink_metadata(self.root.join(path)).ok()
        };
        let is_large = |path: &[u8]| {
            meta_of(path).is_some_and(|meta| meta.is_file() && meta.len() > self.max_file_size)
        };
        let before = self.too_large();
        let mut listed = before.clone();
        listed.retain(|path| meta_of(path).is_some());
        // Exactly what a capture would read and store.
        for path in paths(&found.changed).chain(paths(&found.others)) {
            // A rule is one line, so a name with a line break in it cannot have one.
            if is_large(path)
                && !path.contains(&b'\n')
                && !listed.iter().any(|listed| listed == path)
            {
                listed.push(path.to_vec());
            }
        }
        let same = listed == before;
        if !same {
            let mut text = listed.join(&0);
            text.push(0);
            let file = self.plugin_dir.join("repo").join(TOO_LARGE_FILE);
            fs::write(&file, text).map_err(|error| io_refusal("write", &file, &error))?;
            self.sync_rules()?;
        }
        let too_large = listed.iter().filter(|path| is_large(path));
        Ok(Synced {
            too_large: too_large
                .map(|path| String::from_utf8_lossy(path).into_owned())
                .collect(),
            found: same.then_some(found),
        })
    }

    /// Move the newest state past what the ignore rules now skip, without a row:
    /// a rule added since the last snapshot is not a change to the files. The
    /// caller holds the lock.
    fn rebaseline_locked(&self) -> Result<(), Refusal> {
        let Some(head) = self.head()? else {
            return Ok(());
        };
        let tree = self.without_ignored(&head.tree)?;
        if tree != head.tree {
            let commit = self.baseline(&tree, head.checkout.as_deref(), head.at)?;
            self.update_refs(&format!("update {HEAD_REF} {commit} {}\n", head.commit))?;
        }
        Ok(())
    }

    /// `tree` without the files that a rule no checkpoint holds now skips: the
    /// checkout's `info/exclude`, the user's global ignore file, and the
    /// configured patterns. Such a rule was never part of the state being
    /// restored, so it holds for every restore point, the old ones too. A rule in
    /// a `.gitignore` travels with the state instead, so a restore that takes the
    /// rule back takes the file back with it, and a `!` rule in one still wins.
    fn without_ignored(&self, tree: &str) -> Result<String, Refusal> {
        let scratch = self.repo.with_index(self.plugin_dir.join("restore-index"));
        scratch.run(&["read-tree", tree])?;
        // git lets the later file's rule win, and `info/exclude` outranks the
        // global file.
        let mut args = vec![
            "ls-files".to_owned(),
            "--cached".to_owned(),
            "--ignored".to_owned(),
            "-z".to_owned(),
        ];
        if let Some(global) = self.repo.excludes() {
            args.push(format!("--exclude-from={}", global.display()));
        }
        args.push(format!(
            "--exclude-from={}",
            self.plugin_dir.join("repo/info/exclude").display()
        ));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let unversioned = scratch.output(&args, b"")?.bytes()?;
        if unversioned.is_empty() {
            return Ok(tree.to_owned());
        }
        let ignored = scratch
            .output(
                &[
                    "ls-files",
                    "--cached",
                    "--ignored",
                    "--exclude-standard",
                    "-z",
                ],
                b"",
            )?
            .bytes()?;
        let ignored: BTreeSet<&[u8]> = ignored.split(|byte| *byte == 0).collect();
        let mut skipped = Vec::new();
        for path in unversioned.split(|byte| *byte == 0) {
            if !path.is_empty() && ignored.contains(path) {
                skipped.extend_from_slice(path);
                skipped.push(0);
            }
        }
        if skipped.is_empty() {
            return Ok(tree.to_owned());
        }
        scratch
            .output(
                &["update-index", "--force-remove", "-z", "--stdin"],
                &skipped,
            )?
            .bytes()?;
        Ok(scratch
            .run(&["write-tree", "--missing-ok"])?
            .trim()
            .to_owned())
    }

    /// [`take`](Self::take), for a caller that only wants the restore point.
    pub(crate) fn snapshot(
        &self,
        kind: Kind,
        label: &str,
        call: Option<&str>,
        prompt: Option<&str>,
    ) -> Result<Option<Row>, Refusal> {
        Ok(self.take(kind, label, call, prompt)?.row)
    }

    /// Snapshot the work tree.
    pub(crate) fn take(
        &self,
        kind: Kind,
        label: &str,
        call: Option<&str>,
        prompt: Option<&str>,
    ) -> Result<Taken, Refusal> {
        let _guard = self.guard();
        let spec = RowSpec {
            kind,
            label,
            call,
            prompt,
        };
        let captured = self.snapshot_locked(&spec)?;
        Ok(Taken {
            row: captured.recorded.map(|(row, _)| row),
            too_large: captured.too_large,
        })
    }

    /// Drop the oldest restore points until about `bytes` are free or there are no more to
    /// drop. The ones since the owner's latest message stay, unless they `spoke` after all
    /// of them. The space that freed.
    pub(crate) fn drop_oldest(&self, bytes: u64, spoke: bool) -> Result<u64, Refusal> {
        let _guard = self.guard();
        let git_dir = self.plugin_dir.join("repo");
        let before = space(&git_dir);
        // What the store can give without losing a restore point goes first.
        self.compact()?;
        let mut freed = before.saturating_sub(space(&git_dir));
        // What a row alone holds is only known once it is gone. Doubling the number keeps
        // the walks of the repository few, whatever the rows hold.
        let mut count = 1;
        while freed < bytes {
            let refs = self.row_refs()?;
            let keep_from = match spoke {
                true => None,
                false => self.first_since_message(&refs),
            };
            let old = refs
                .iter()
                .take_while(|(seq, _)| keep_from.is_none_or(|keep| *seq < keep));
            let old: Vec<_> = old.take(count).collect();
            if old.is_empty() {
                break;
            }
            let mut commands = String::new();
            for (seq, commit) in &old {
                commands.push_str(&format!("delete {} {commit}\n", row_ref(*seq)));
            }
            // The newest state still has the state before it as its parent.
            if old.len() == refs.len()
                && let Some(head) = self.head()?
            {
                let alone = self.baseline(&head.tree, head.checkout.as_deref(), head.at)?;
                commands.push_str(&format!("update {HEAD_REF} {alone} {}\n", head.commit));
            }
            // First, so that a crash cannot leave a shorter history that says nothing.
            let removed = self.plugin_dir.join(REMOVED_FILE);
            fs::write(&removed, "").map_err(|error| io_refusal("write", &removed, &error))?;
            // Rows are numbered from 1 again, and all of those come after the message.
            if old.len() == refs.len() && self.message_file().exists() {
                write_if_changed(&self.message_file(), b"0")?;
            }
            self.update_refs(&commands)?;
            let _ = fs::write(self.plugin_dir.join(PRUNE_DUE), b"");
            self.compact()?;
            freed = before.saturating_sub(space(&git_dir));
            count *= 2;
        }
        Ok(freed)
    }

    /// Note that the owner has just spoken: the next row recorded is the way back
    /// to here, and it is kept until they speak again.
    pub(crate) fn mark_message(&self) -> Result<(), Refusal> {
        let _guard = self.guard();
        let last = self.row_refs()?.last().map_or(0, |(seq, _)| *seq);
        write_if_changed(&self.message_file(), last.to_string().as_bytes()).map(drop)
    }

    fn message_file(&self) -> PathBuf {
        self.plugin_dir.join("repo").join(MESSAGE_FILE)
    }

    /// The first of `refs` recorded since the owner's latest message.
    fn first_since_message(&self, refs: &[(u64, String)]) -> Option<u64> {
        let last: u64 = fs::read_to_string(self.message_file())
            .ok()?
            .trim()
            .parse()
            .ok()?;
        refs.iter().map(|(seq, _)| *seq).find(|seq| *seq > last)
    }

    /// The kept restore points, newest first.
    ///
    /// One `for-each-ref` reads every row, whatever their number: a session can
    /// keep a thousand and `/undo` lists them all.
    pub(crate) fn rows(&self) -> Result<Vec<Row>, Refusal> {
        let _guard = self.guard();
        rows_of(&self.repo)
    }

    /// Put the work tree back as it was before `row`.
    ///
    /// Anything changed since the last snapshot is recorded first, as a row of
    /// its own, so an undo never destroys work that no row holds. Files the
    /// checkout ignores are never touched. The undo is itself a row, so it can
    /// be undone.
    pub(crate) fn undo(&self, row: &Row) -> Result<Undone, Refusal> {
        let _guard = self.guard();
        let spec = RowSpec {
            kind: Kind::Outside,
            label: "Changes since the last checkpoint",
            call: None,
            prompt: None,
        };
        let captured = self.snapshot_locked(&spec)?;
        let pre = captured.tree;
        let mut outside: Vec<String> = captured
            .recorded
            .map(|(_, changes)| changes)
            .unwrap_or_default()
            .into_iter()
            .filter(|change| !change.gitlink)
            .map(|change| change.path)
            .collect();
        outside.sort();

        let target = self.restorable_tree(row)?;
        let too_large = self.too_large_in(&row.before)?;
        if target == pre {
            return Ok(Undone {
                outside,
                too_large,
                ..Undone::default()
            });
        }
        let changes = self.changes(&pre, &target)?;
        self.refuse_to_destroy_ignored_files(&changes)?;
        // Read before anything is restored: once the files have moved, a failure
        // has to be a rollback and not a reason to stop.
        let head = self
            .head()?
            .ok_or_else(|| Refusal::new("the checkpoint history has no newest state"))?;

        // The shadow's index holds `pre` exactly, because the snapshot above
        // just wrote it from the work tree. Reusing it, rather than reading
        // `pre` into a fresh index, keeps each file's recorded stat data, so the
        // restore leaves a file alone unless it differs and a build tool does
        // not see the whole tree as modified.
        let restored = self
            .repo
            .output(&["read-tree", "--reset", "-u", &target], b"")?;
        if !restored.success {
            return Err(self.rolled_back(&pre, &restored.refusal().problem));
        }

        let spec = RowSpec {
            kind: Kind::Undo,
            label: &format!("/undo to before {}", row.label),
            call: None,
            prompt: None,
        };
        // An undo with no row of its own could not be undone and would not be
        // reported, so a failure here puts the files back too.
        if let Err(refusal) = self.record(&head, &spec, &pre, &target, changes.len()) {
            return Err(self.rolled_back(&pre, &refusal.problem));
        }

        let mut undone = Undone {
            outside,
            too_large,
            ..Undone::default()
        };
        // A nested repository is not entered by a restore, so a change to one
        // is not reported as undone.
        for change in changes.into_iter().filter(|change| !change.gitlink) {
            match change.status {
                Status::Modified | Status::TypeChanged => undone.changed_back.push(change.path),
                Status::Added => undone.recreated.push(change.path),
                Status::Deleted => undone.removed.push(change.path),
            }
        }
        undone.changed_back.sort();
        undone.recreated.sort();
        undone.removed.sort();
        Ok(undone)
    }

    /// The files that are too large to capture now, of those that `commit` has.
    fn too_large_in(&self, commit: &str) -> Result<Vec<String>, Refusal> {
        let listed = self.too_large();
        if listed.is_empty() {
            return Ok(Vec::new());
        }
        let held = self
            .repo
            .output(&["ls-tree", "-r", "-z", "--name-only", commit], b"")?
            .bytes()?;
        let held: BTreeSet<&[u8]> = held.split(|byte| *byte == 0).collect();
        Ok(listed
            .iter()
            .filter(|path| held.contains(path.as_slice()))
            .map(|path| String::from_utf8_lossy(path).into_owned())
            .collect())
    }

    /// Put the work tree back to `pre` after an undo failed with `problem`, and
    /// say what happened to both.
    fn rolled_back(&self, pre: &str, problem: &str) -> Refusal {
        let back = self
            .repo
            .output(&["read-tree", "--reset", "-u", pre], b"")
            .and_then(|output| {
                if output.success {
                    Ok(())
                } else {
                    Err(output.refusal())
                }
            });
        Refusal::new(match back {
            Ok(()) => format!("the undo failed and was rolled back: {problem}"),
            Err(refusal) => format!(
                "the undo failed ({problem}) and rolling it back failed too: {}",
                refusal.problem
            ),
        })
    }

    /// The per-repository lock, held for a whole public call so two callers
    /// never interleave their reads and ref updates. A holder that panicked
    /// left nothing half-written that the next call cannot see, so poison is
    /// ignored.
    fn guard(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Record the work tree's state as a row when it differs from the newest
    /// state. The caller holds the lock.
    fn snapshot_locked(&self, spec: &RowSpec<'_>) -> Result<Captured, Refusal> {
        let Synced { found, too_large } = self.sync()?;
        let tree = self.capture(found)?;
        let Some(head) = self.head()? else {
            let baseline = self.baseline(&tree, self.checkout().as_deref(), unix_now())?;
            self.update_refs(&format!("create {HEAD_REF} {baseline}\n"))?;
            return Ok(Captured {
                tree,
                recorded: None,
                too_large,
            });
        };
        if head.tree == tree {
            return Ok(Captured {
                tree,
                recorded: None,
                too_large,
            });
        }
        // What a pull brought is no change to go back over, and with nothing else there is
        // no restore point.
        let before = self.brought_to(&head, None)?;
        if before == tree {
            let baseline = self.baseline(&tree, self.checkout().as_deref(), unix_now())?;
            self.update_refs(&format!("update {HEAD_REF} {baseline} {}\n", head.commit))?;
            return Ok(Captured {
                tree,
                recorded: None,
                too_large,
            });
        }
        let changes = self.changes(&before, &tree)?;
        let row = self.record(&head, spec, &before, &tree, changes.len())?;
        Ok(Captured {
            tree,
            recorded: Some((row, changes)),
            too_large,
        })
    }

    /// The tree of everything in the work tree that is not ignored, `found` being how it
    /// differs from the index where that is known.
    ///
    /// Most commands change nothing, and the index still holds what was captured last. A few
    /// files are put in it one by one, and only what is left has git look at them all.
    fn capture(&self, found: Option<Found>) -> Result<String, Refusal> {
        let index = self.plugin_dir.join("index");
        let last = self.last().captured.take();
        let last = last.filter(|last| Stamp::of(&index).as_ref() == Some(&last.index));
        let (tree, nested) = match (found, last) {
            (Some(found), Some(last)) if found.ignored.is_empty() => {
                let mut files = found.changed;
                let mut nested = BTreeSet::new();
                for path in paths(&found.others) {
                    // Files are listed one by one, so a folder is a nested repository.
                    if path.ends_with(b"/") {
                        nested.insert(path.to_vec());
                    } else {
                        files.extend_from_slice(path);
                        files.push(0);
                    }
                }
                let known = nested.is_subset(&last.nested);
                if known && files.is_empty() {
                    (last.tree, nested)
                } else if known && paths(&files).count() <= FEW && self.put_in(&files)? {
                    (self.write_tree()?, nested)
                } else {
                    (self.capture_all(None)?, nested)
                }
            }
            (Some(found), _) => {
                let nested = paths(&found.others).filter(|path| path.ends_with(b"/"));
                let nested = nested.map(<[u8]>::to_vec).collect();
                (self.capture_all(Some(found.ignored))?, nested)
            }
            (None, _) => (self.capture_all(None)?, BTreeSet::new()),
        };
        self.last().captured = Stamp::of(&index).map(|index| CapturedIndex {
            index,
            tree: tree.clone(),
            nested,
        });
        Ok(tree)
    }

    /// Bring `files` of the index up to date with the work tree. Whether git could: it stops
    /// at a file it cannot read.
    fn put_in(&self, files: &[u8]) -> Result<bool, Refusal> {
        let args = [
            "update-index",
            "--add",
            "--remove",
            "--replace",
            "-z",
            "--stdin",
        ];
        let all = self.repo.output(&args, files)?.success;
        // A path can have become a repository since it was listed as a file.
        self.leave_out_nested()?;
        Ok(all)
    }

    fn write_tree(&self) -> Result<String, Refusal> {
        Ok(self.repo.run(&["write-tree"])?.trim().to_owned())
    }

    /// The same by a look at every file, `ignored` being what a rule skips now of what the
    /// index has, where that is known.
    fn capture_all(&self, ignored: Option<Vec<u8>>) -> Result<String, Refusal> {
        // `add -A` keeps what the index already holds, so a file captured before
        // a rule began to ignore it would stay captured, keep producing rows, and
        // be restored over. Whatever is ignored now leaves the index first.
        let ignored = match ignored {
            Some(ignored) => ignored,
            None => {
                let args = [
                    "ls-files",
                    "--cached",
                    "--ignored",
                    "--exclude-standard",
                    "-z",
                ];
                self.repo.output(&args, b"")?.bytes()?
            }
        };
        if !ignored.is_empty() {
            self.repo
                .output(
                    &["update-index", "--force-remove", "-z", "--stdin"],
                    &ignored,
                )?
                .bytes()?;
        }
        // Git looks into a nested repository that the index has, by that repository's own
        // configuration, so none is in it when git looks at the work tree.
        self.leave_out_nested()?;
        let added = self.repo.output(&["add", "-A", "--ignore-errors"], b"")?;
        self.leave_out_nested()?;
        if !added.success && !only_empty_nested_repositories(&added.stderr) {
            return Err(added.refusal());
        }
        self.write_tree()
    }

    /// Take nested repositories out of the index, each of which git records as one entry
    /// naming its commit.
    ///
    /// A restore never enters one, so a row whose only change is such an entry could not
    /// be undone and would still use up the history.
    fn leave_out_nested(&self) -> Result<(), Refusal> {
        let staged = self
            .repo
            .output(&["ls-files", "--stage", "-z"], b"")?
            .bytes()?;
        let mut nested = Vec::new();
        for entry in paths(&staged) {
            // `<mode> <id> <stage>\t<path>`
            if entry.starts_with(b"160000 ")
                && let Some(tab) = entry.iter().position(|byte| *byte == b'\t')
            {
                nested.extend_from_slice(&entry[tab + 1..]);
                nested.push(0);
            }
        }
        if !nested.is_empty() {
            let args = ["update-index", "--force-remove", "-z", "--stdin"];
            self.repo.output(&args, &nested)?.bytes()?;
        }
        Ok(())
    }

    /// Whether the newest state holds each of `paths` as it is now, and the next one
    /// would hold what is written there: none is skipped by a rule, in a nested
    /// repository, or a folder with something in it that is.
    ///
    /// It asks git and does not repeat its rules, except that a tracked file an ignore
    /// rule also names counts as skipped, as it is by [`Shadow::capture`].
    pub(crate) fn holds(&self, paths: &[PathBuf]) -> Result<bool, Refusal> {
        let _guard = self.guard();
        let mut args = vec!["ls-files", "--others", "--modified", "-z", "--"];
        let mut specs = Vec::new();
        let mut ruled = Vec::new();
        for path in paths {
            let Some(name) = self.name_in_root(path) else {
                return Ok(false);
            };
            // A path that is not there yet may become a folder, and some rules are
            // for folders alone.
            let absent = self.root.join(&name).symlink_metadata().is_err();
            for ending in ["\0", "/\0"].iter().take(1 + usize::from(absent)) {
                ruled.extend_from_slice(name.as_bytes());
                ruled.extend_from_slice(ending.as_bytes());
            }
            specs.push(format!(":(literal){name}"));
        }
        args.extend(specs.iter().map(String::as_str));
        // A command waits for this, so git is asked for everything at once.
        let (head, changed, matched) = std::thread::scope(|scope| {
            let head = scope.spawn(|| self.head());
            let changed = scope.spawn(|| self.repo.output(&args, b""));
            let matched = self
                .repo
                .output(&["check-ignore", "--no-index", "-z", "--stdin"], &ruled);
            (head.join(), changed.join(), matched)
        });
        let broken = |_| Refusal::new("asking git broke down");
        if head.map_err(broken)??.is_none() || !changed.map_err(broken)??.bytes()?.is_empty() {
            return Ok(false);
        }
        // It fails when no rule matches, and says why only when something is wrong.
        let matched = matched?;
        Ok(!matched.success && matched.stdout.is_empty() && matched.stderr.trim().is_empty())
    }

    /// `path` from the root, with the links before its last part followed. `None` for
    /// the root itself, for what is outside it, and for what git keeps to itself.
    fn name_in_root(&self, path: &Path) -> Option<String> {
        let mut parent = path.parent()?;
        let mut missing = vec![path.file_name()?];
        let real = loop {
            match fs::canonicalize(parent) {
                Ok(real) => break real,
                // A link to nothing is not a folder still to be made.
                Err(_) if parent.symlink_metadata().is_ok() => return None,
                Err(_) => {
                    missing.push(parent.file_name()?);
                    parent = parent.parent()?;
                }
            }
        };
        let mut at = real;
        at.extend(missing.into_iter().rev());
        let name = at.strip_prefix(&self.root).ok()?.to_owned();
        let inner = |part: std::path::Component<'_>| match part {
            std::path::Component::Normal(part) => !part.eq_ignore_ascii_case(".git"),
            _ => false,
        };
        if name.as_os_str().is_empty() || !name.components().all(inner) {
            return None;
        }
        let nested = at
            .ancestors()
            .take_while(|folder| *folder != self.root)
            .any(|folder| folder.join(".git").symlink_metadata().is_ok());
        (!nested)
            .then(|| name.to_str().map(str::to_owned))
            .flatten()
    }

    fn head(&self) -> Result<Option<State>, Refusal> {
        // A commit never has another tree, so git is asked only once the ref names another
        // one. A ref that git packed has no file.
        if let Ok(named) = fs::read_to_string(self.plugin_dir.join("repo").join(HEAD_REF))
            && let Some(head) = &self.last().head
            && head.commit == named.trim_end()
        {
            return Ok(Some(head.clone()));
        }
        let head = self.state(HEAD_REF)?;
        self.last().head.clone_from(&head);
        Ok(head)
    }

    /// The state that the ref `name` names.
    fn state(&self, name: &str) -> Result<Option<State>, Refusal> {
        let format = "--format=%(objectname) %(tree) %(committerdate:unix) %(contents)";
        let found = self.repo.run(&["for-each-ref", format, name])?;
        let mut fields = found.splitn(4, ' ');
        let (Some(commit), Some(tree), Some(at), Some(message)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Ok(None);
        };
        Ok(Some(State {
            commit: commit.to_owned(),
            tree: tree.to_owned(),
            at: at.parse().unwrap_or_default(),
            checkout: trailer(message, CHECKOUT_TRAILER).map(str::to_owned),
        }))
    }

    /// The commit of a state with no change before it.
    fn baseline(&self, tree: &str, checkout: Option<&str>, at: i64) -> Result<String, Refusal> {
        let message = format!("baseline\n\n{}", checkout_line(checkout));
        self.commit(tree, None, &message, at)
    }

    fn last(&self) -> MutexGuard<'_, Last> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The row refs, oldest first, as sequence number and the commit each names.
    fn row_refs(&self) -> Result<Vec<(u64, String)>, Refusal> {
        let listing = self.repo.run(&[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            ROWS_REF,
        ])?;
        let mut refs = listing
            .lines()
            .filter_map(|line| {
                let (name, commit) = line.split_once(' ')?;
                let seq = name.rsplit('/').next()?.parse().ok()?;
                Some((seq, commit.to_owned()))
            })
            .collect::<Vec<_>>();
        refs.sort_unstable();
        Ok(refs)
    }

    fn changes(&self, old: &str, new: &str) -> Result<Vec<Change>, Refusal> {
        let raw = self
            .repo
            .output(
                &["diff-tree", "-r", "-z", "--raw", "--no-renames", old, new],
                b"",
            )?
            .bytes()?;
        parse_changes(&raw)
    }

    /// A commit of `tree` dated `at`, in seconds since the Unix epoch.
    ///
    /// The date a row reports is the one its commit carries, so the caller reads
    /// the clock once and passes it to both commits of a row.
    fn commit(
        &self,
        tree: &str,
        parent: Option<&str>,
        message: &str,
        at: i64,
    ) -> Result<String, Refusal> {
        let mut args = vec!["commit-tree", tree];
        if let Some(parent) = parent {
            args.extend(["-p", parent]);
        }
        args.extend(["-F", "-"]);
        let mut command = self.repo.command(&args)?;
        let when = format!("{at} +0000");
        command
            .env("GIT_AUTHOR_DATE", &when)
            .env("GIT_COMMITTER_DATE", &when);
        let made = git::execute(command, "commit-tree", message.as_bytes())?.text()?;
        Ok(made.trim().to_owned())
    }

    /// Apply ref updates, one command a line, all or none.
    fn update_refs(&self, commands: &str) -> Result<(), Refusal> {
        self.repo
            .run_stdin(&["update-ref", "--stdin"], commands.as_bytes())
            .map(drop)
    }

    /// Make a row whose before state is `before_tree` and after state is
    /// `after_tree`, move the newest state to it, and drop the oldest rows
    /// beyond the history this shadow keeps. The first row since the owner's
    /// latest message stays beside them, so a long run can always be taken back
    /// to where they left it.
    ///
    /// A row is two commits, the before state with no parent and the after state
    /// on top of it, and the ref names the second. Dropping a row deletes its ref
    /// and rewrites nothing, so the rows that stay keep their ids.
    fn record(
        &self,
        head: &State,
        spec: &RowSpec<'_>,
        before_tree: &str,
        after_tree: &str,
        files: usize,
    ) -> Result<Row, Refusal> {
        let refs = self.row_refs()?;
        let seq = refs.last().map_or(1, |(seq, _)| seq + 1);
        let label = match one_line(spec.label) {
            label if label.is_empty() => UNLABELLED.to_owned(),
            label => label,
        };
        let call = spec.call.map(one_line).filter(|call| !call.is_empty());
        let prompt = spec
            .prompt
            .and_then(|prompt| prompt.lines().next())
            .map(|first| {
                one_line(first)
                    .chars()
                    .take(PROMPT_LIMIT)
                    .collect::<String>()
            })
            .map(|first| first.trim().to_owned())
            .filter(|first| !first.is_empty());
        let mut message = format!("{label}\n\nServo-Kind: {}\n", spec.kind.as_str());
        if let Some(call) = &call {
            message.push_str(&format!("Servo-Call: {call}\n"));
        }
        if let Some(prompt) = &prompt {
            message.push_str(&format!("Servo-Prompt: {prompt}\n"));
        }
        message.push_str(&format!("Servo-Files: {files}\n"));
        let checkout = self.checkout();
        message.push_str(&checkout_line(checkout.as_deref()));

        let at = unix_now();
        let before = self.commit(before_tree, None, &format!("before: {label}\n"), at)?;
        let after = self.commit(after_tree, Some(&before), &message, at)?;

        let mut commands = format!(
            "create {} {after}\nupdate {HEAD_REF} {after} {}\n",
            row_ref(seq),
            head.commit
        );
        let beyond = (refs.len() + 1).saturating_sub(self.max_history.max(1));
        let kept = self.first_since_message(&refs);
        let mut dropped = false;
        for (old_seq, commit) in refs.iter().take(beyond) {
            if Some(*old_seq) != kept {
                commands.push_str(&format!("delete {} {commit}\n", row_ref(*old_seq)));
                dropped = true;
            }
        }
        self.update_refs(&commands)?;
        if dropped {
            // The refs have moved, so the row stands whatever happens here. A
            // marker that cannot be written only leaves the dropped rows' content
            // on disk until a later drop writes it.
            let _ = fs::write(self.plugin_dir.join(PRUNE_DUE), b"");
        }
        Ok(Row {
            seq,
            label,
            kind: spec.kind,
            call,
            prompt,
            files,
            at,
            before,
            after,
            checkout,
        })
    }

    /// The tree from before `row`, with what git brought into the checkout since, once every
    /// object it needs is known to be there. Objects borrowed from the checkout can be collected by the user's
    /// own git, and a restore that found one missing halfway would leave the
    /// work tree in two states, so the check comes first.
    fn restorable_tree(&self, row: &Row) -> Result<String, Refusal> {
        let before = &row.before;
        let gone = |why: &str| {
            Refusal::new(format!(
                "that checkpoint is no longer available ({why}); nothing was changed"
            ))
        };
        // A row is a plain value a caller can build, so an id that is not one
        // is refused before git can read it as a ref name or an option.
        if before.is_empty() || !before.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(gone("it is not a commit id"));
        }
        let tree = self.repo.output(
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{before}^{{tree}}"),
            ],
            b"",
        )?;
        if !tree.success {
            return Err(gone("it is not in the checkpoint history"));
        }
        let mut tree = String::from_utf8_lossy(&tree.stdout).trim().to_owned();
        if row.checkout.is_some() {
            let state = State {
                commit: before.clone(),
                tree,
                at: row.at,
                checkout: row.checkout.clone(),
            };
            tree = self.brought_to(&state, None)?;
        }
        let tree = self.without_ignored(&tree)?;
        let listing = self.repo.output(&["ls-tree", "-r", "-z", &tree], b"")?;
        if !listing.success {
            return Err(gone(&listing.refusal().problem));
        }
        let listing = String::from_utf8_lossy(&listing.stdout);
        // `<mode> <type> <id>\t<path>`: a nested repository's commit is not
        // ours to have, so only blobs are checked.
        let ids: Vec<&str> = listing
            .split('\0')
            .filter_map(|entry| {
                let mut meta = entry.split_once('\t')?.0.split(' ');
                let (_mode, kind, id) = (meta.next()?, meta.next()?, meta.next()?);
                (kind == "blob").then_some(id)
            })
            .collect();
        let checked = self
            .repo
            .run_stdin(&["cat-file", "--batch-check"], ids.join("\n").as_bytes())?;
        let missing = checked
            .lines()
            .filter(|line| line.ends_with(" missing"))
            .count();
        if missing > 0 {
            let (noun, verb) = if missing == 1 {
                ("object", "is")
            } else {
                ("objects", "are")
            };
            return Err(Refusal::new(format!(
                "{missing} {noun} that checkpoint needs {verb} gone from the shadow store; nothing was changed"
            )));
        }
        Ok(tree)
    }

    /// Refuse a restore that would write over something no row holds.
    ///
    /// A path the restore would bring back (`Added`) was not in the work tree
    /// when it was captured, or it would be in `pre` already. So anything found
    /// there is ignored now, and its content is in no checkpoint: a directory
    /// holding ignored files, which git would replace with everything in it, or a
    /// file that is not the one the restore would write.
    fn refuse_to_destroy_ignored_files(&self, changes: &[Change]) -> Result<(), Refusal> {
        for change in changes
            .iter()
            .filter(|change| !change.gitlink && change.status == Status::Added)
        {
            if change.lossy {
                return Err(Refusal::new(format!(
                    "{} is not valid text, so the undo cannot tell whether it would write over something there; nothing was changed",
                    change.path
                )));
            }
            let Ok(metadata) = fs::symlink_metadata(self.root.join(&change.path)) else {
                continue;
            };
            if metadata.is_dir() {
                let ignored = self.repo.run(&[
                    "ls-files",
                    "--others",
                    "--ignored",
                    "--exclude-standard",
                    "-z",
                    "--",
                    &format!(":(literal){}", change.path),
                ])?;
                if let Some(first) = ignored.split('\0').find(|path| !path.is_empty()) {
                    return Err(Refusal::new(format!(
                        "{} is a directory holding ignored files such as {first}, and the undo needs a file there; nothing was changed",
                        change.path
                    )));
                }
            } else if !self.already_holds(change, &metadata)? {
                return Err(Refusal::new(format!(
                    "{} is ignored and holds content no checkpoint has, and the undo would write over it; move it aside and undo again; nothing was changed",
                    change.path
                )));
            }
        }
        Ok(())
    }

    /// Whether the file or link at `change`'s path is already what the restore
    /// would write there, so writing it loses nothing.
    fn already_holds(&self, change: &Change, metadata: &fs::Metadata) -> Result<bool, Refusal> {
        let held = if metadata.file_type().is_symlink() {
            let Ok(target) = fs::read_link(self.root.join(&change.path)) else {
                return Ok(false);
            };
            if change.new_mode != "120000" {
                return Ok(false);
            }
            self.repo.run_stdin(
                &["hash-object", "--stdin"],
                target.as_os_str().as_encoded_bytes(),
            )?
        } else if metadata.is_file() {
            self.repo
                .run(&["hash-object", "--no-filters", "--", &change.path])?
        } else {
            return Ok(false);
        };
        Ok(held.trim() == change.new_oid)
    }
}

#[cfg(test)]
mod tests;
