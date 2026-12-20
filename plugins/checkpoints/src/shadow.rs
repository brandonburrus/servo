//! The shadow repository: restore points for a checkout, kept in a git
//! repository the session owns.
//!
//! Every method is synchronous and blocking; a caller on an async runtime wraps
//! them in `spawn_blocking`. The checkout's own git is never run and its
//! configuration never read: its objects are borrowed through `alternates`, and
//! everything written goes to the shadow's own object directory.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::git::{self, Refusal, Repo};
use crate::settings::Settings;

/// The shadow's git settings, pinned so no machine's defaults decide them: a
/// reflog must never keep dropped rows reachable, no hook or collection may run
/// that nobody asked for, and no file may have its line endings or mode
/// rewritten on its way in or out.
const SETTINGS: [(&str, &str); 9] = [
    ("core.bare", "false"),
    ("core.logAllRefUpdates", "false"),
    ("gc.auto", "0"),
    ("core.hooksPath", "/dev/null"),
    ("core.fsmonitor", "false"),
    ("core.autocrlf", "false"),
    ("core.safecrlf", "false"),
    ("core.symlinks", "true"),
    ("core.filemode", "true"),
];

/// The key written last in the shadow's config, so a repository whose settings
/// were interrupted halfway is configured again rather than trusted.
const CONFIGURED: &str = "servo.configured";

/// Where the settings are kept in the shadow's config, for an opener that has
/// none of its own.
const MAX_HISTORY_KEY: &str = "servo.maxhistory";
const EXCLUDE_KEY: &str = "servo.exclude";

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

/// Write `contents` to `path` unless it already holds exactly that.
/// Write `contents` unless `path` already holds them. Whether it wrote.
fn write_if_changed(path: &Path, contents: &[u8]) -> Result<bool, Refusal> {
    if fs::read(path).is_ok_and(|existing| existing == contents) {
        return Ok(false);
    }
    fs::write(path, contents).map_err(|error| io_refusal("write", path, &error))?;
    Ok(true)
}

/// Keep `settings` in the shadow's own config.
fn record_settings(repo: &Repo, settings: &Settings) -> Result<(), Refusal> {
    repo.run(&["config", MAX_HISTORY_KEY, &settings.max_history.to_string()])?;
    // Exits non-zero when there is no such key, which is as good as cleared.
    repo.output(&["config", "--unset-all", EXCLUDE_KEY], b"")?;
    for pattern in &settings.exclude {
        repo.run(&["config", "--add", "--", EXCLUDE_KEY, pattern])?;
    }
    Ok(())
}

/// What `record_settings` last kept, or the defaults where it kept nothing.
fn recorded_settings(repo: &Repo) -> Result<Settings, Refusal> {
    let mut settings = Settings::default();
    let max = repo.output(&["config", "--get", MAX_HISTORY_KEY], b"")?;
    if max.success
        && let Ok(max_history) = String::from_utf8_lossy(&max.stdout).trim().parse()
    {
        settings.max_history = max_history;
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

/// The git directory every worktree of `root`'s repository shares, found by
/// reading files only: the checkout's own git is never run, because its
/// configuration is code the checkout controls. `None` when `root` has no
/// `.git`.
fn common_git_dir(root: &Path) -> Result<Option<PathBuf>, Refusal> {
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
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => git_dir,
        Err(error) => return Err(io_refusal("read", &git_dir.join("commondir"), &error)),
    };
    let common = fs::canonicalize(&common).map_err(|error| {
        Refusal::new(format!(
            "the git directory {} is not there: {error}",
            common.display()
        ))
    })?;
    Ok(Some(common))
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
}

/// Where the newest state is.
const HEAD_REF: &str = "refs/servo/head";

/// The refs holding one row each, named by sequence number.
const ROWS_REF: &str = "refs/servo/checkpoints";

/// The marker `prune_if_due` looks for: rows were dropped, and what only they
/// held can go.
pub(crate) const PRUNE_DUE: &str = "prune-due";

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

/// The newest state: the commit `refs/servo/head` names and its tree.
struct Head {
    commit: String,
    tree: String,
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
    /// A nested repository, which a restore never enters.
    gitlink: bool,
}

/// The changes `git diff-tree -r -z --raw` printed: for each, a
/// `:<old mode> <new mode> <old id> <new id> <status>` field and then the path.
fn parse_changes(raw: &[u8]) -> Result<Vec<Change>, Refusal> {
    let text = String::from_utf8_lossy(raw);
    let mut fields = text.split('\0').filter(|field| !field.is_empty());
    let mut changes = Vec::new();
    while let Some(meta) = fields.next() {
        let path = fields
            .next()
            .ok_or_else(|| Refusal::new("git diff-tree ended in the middle of a change"))?;
        let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, _, _, status] = parts.as_slice() else {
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
            path: path.to_owned(),
            gitlink: *old_mode == "160000" || *new_mode == "160000",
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
    let (label, trailers) = message.split_once("\n\n").unwrap_or((message, ""));
    let trailer = |key: &str| {
        trailers
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(": "))
    };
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

fn unix_now() -> i64 {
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
}

/// Who and what a row is for.
struct RowSpec<'a> {
    kind: Kind,
    label: &'a str,
    call: Option<&'a str>,
    prompt: Option<&'a str>,
}

/// The restore points of one checkout, kept in a shadow git repository.
#[derive(Debug)]
pub(crate) struct Shadow {
    repo: Repo,
    root: PathBuf,
    plugin_dir: PathBuf,
    max_history: usize,
    lock: Arc<Mutex<()>>,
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
        let Some(common) = common_git_dir(root)? else {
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
        create_private_dir(&git_dir)?;
        if !git_dir.join("HEAD").is_file() {
            git::init_bare(&git_dir)?;
        }
        let repo = Repo::new(
            git_dir.clone(),
            root.clone(),
            plugin_dir.join("index"),
            git::user_excludes_file(&root, overrides)?,
        );
        let settled = fs::read_to_string(git_dir.join("config"))
            .is_ok_and(|config| config.contains("[servo]"));
        if !settled {
            for (key, value) in SETTINGS {
                repo.run(&["config", key, value])?;
            }
            repo.run(&["config", CONFIGURED, "true"])?;
        }
        let settings = match settings {
            Some(settings) => {
                record_settings(&repo, settings)?;
                settings.clone()
            }
            None => recorded_settings(&repo)?,
        };

        let alternates = git_dir.join("objects/info");
        create_private_dir(&alternates)?;
        write_if_changed(
            &alternates.join("alternates"),
            format!("{objects_line}\n").as_bytes(),
        )?;
        // What the checkout's own `.git/info/exclude` ignores, then the configured
        // patterns, read afresh on every open because the user edits both.
        let info = git_dir.join("info");
        create_private_dir(&info)?;
        let mut exclude = fs::read(common.join("info/exclude")).unwrap_or_default();
        if !settings.exclude.is_empty() && !exclude.is_empty() && !exclude.ends_with(b"\n") {
            exclude.push(b'\n');
        }
        for pattern in &settings.exclude {
            exclude.extend_from_slice(pattern.as_bytes());
            exclude.push(b'\n');
        }
        let rules_changed = write_if_changed(&info.join("exclude"), &exclude)?;

        let lock = lock_for(fs::canonicalize(&git_dir).unwrap_or(git_dir));
        let shadow = Self {
            repo,
            root,
            plugin_dir,
            max_history: settings.max_history,
            lock,
        };
        if rules_changed {
            shadow.rebaseline()?;
        }
        Ok(Some(shadow))
    }

    /// Move the newest state past what the ignore rules now skip, without a row:
    /// a rule added since the last snapshot is not a change to the files.
    fn rebaseline(&self) -> Result<(), Refusal> {
        let _guard = self.guard();
        let Some(head) = self.head()? else {
            return Ok(());
        };
        let tree = self.without_ignored(&head.tree)?;
        if tree != head.tree {
            let commit = self.commit(&tree, None, "baseline", unix_now())?;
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

    /// Snapshot the work tree. `None` when nothing changed since the last
    /// snapshot, or when this is the first one, which is the baseline and not a
    /// restore point.
    pub(crate) fn snapshot(
        &self,
        kind: Kind,
        label: &str,
        call: Option<&str>,
        prompt: Option<&str>,
    ) -> Result<Option<Row>, Refusal> {
        let _guard = self.guard();
        let spec = RowSpec {
            kind,
            label,
            call,
            prompt,
        };
        Ok(self.snapshot_locked(&spec)?.recorded.map(|(row, _)| row))
    }

    /// The kept restore points, newest first.
    ///
    /// One `for-each-ref` reads every row, whatever their number: a session can
    /// keep a thousand and `/undo` lists them all.
    pub(crate) fn rows(&self) -> Result<Vec<Row>, Refusal> {
        let _guard = self.guard();
        let raw = self.repo.output(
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

        let target = self.restorable_tree(&row.before)?;
        if target == pre {
            return Ok(Undone {
                outside,
                ..Undone::default()
            });
        }
        let changes = self.changes(&pre, &target)?;
        self.refuse_to_destroy_ignored_files(&changes)?;

        // The shadow's index holds `pre` exactly, because the snapshot above
        // just wrote it from the work tree. Reusing it, rather than reading
        // `pre` into a fresh index, keeps each file's recorded stat data, so the
        // restore leaves a file alone unless it differs and a build tool does
        // not see the whole tree as modified.
        let restored = self
            .repo
            .output(&["read-tree", "--reset", "-u", &target], b"")?;
        if !restored.success {
            let problem = restored.refusal().problem;
            let rolled_back = self
                .repo
                .output(&["read-tree", "--reset", "-u", &pre], b"")?;
            return Err(Refusal::new(if rolled_back.success {
                format!("the undo failed and was rolled back: {problem}")
            } else {
                format!(
                    "the undo failed ({problem}) and rolling it back failed too: {}",
                    rolled_back.refusal().problem
                )
            }));
        }

        let head = self
            .head()?
            .ok_or_else(|| Refusal::new("the checkpoint history has no newest state"))?;
        let spec = RowSpec {
            kind: Kind::Undo,
            label: &format!("/undo to before {}", row.label),
            call: None,
            prompt: None,
        };
        self.record(&head, &spec, &pre, &target, changes.len())?;

        let mut undone = Undone {
            outside,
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
        let tree = self.capture()?;
        let Some(head) = self.head()? else {
            let baseline = self.commit(&tree, None, "baseline", unix_now())?;
            self.update_refs(&format!("create {HEAD_REF} {baseline}\n"))?;
            return Ok(Captured {
                tree,
                recorded: None,
            });
        };
        if head.tree == tree {
            return Ok(Captured {
                tree,
                recorded: None,
            });
        }
        let changes = self.changes(&head.tree, &tree)?;
        let row = self.record(&head, spec, &head.tree, &tree, changes.len())?;
        Ok(Captured {
            tree,
            recorded: Some((row, changes)),
        })
    }

    /// The tree of everything in the work tree that is not ignored.
    fn capture(&self) -> Result<String, Refusal> {
        // `add -A` keeps what the index already holds, so a file captured before
        // a rule began to ignore it would stay captured, keep producing rows, and
        // be restored over. Whatever is ignored now leaves the index first.
        let ignored = self
            .repo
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
        if !ignored.is_empty() {
            self.repo
                .output(
                    &["update-index", "--force-remove", "-z", "--stdin"],
                    &ignored,
                )?
                .bytes()?;
        }
        let added = self.repo.output(&["add", "-A", "--ignore-errors"], b"")?;
        if !added.success && !only_empty_nested_repositories(&added.stderr) {
            return Err(added.refusal());
        }
        Ok(self.repo.run(&["write-tree"])?.trim().to_owned())
    }

    fn head(&self) -> Result<Option<Head>, Refusal> {
        let line = self
            .repo
            .run(&["for-each-ref", "--format=%(objectname) %(tree)", HEAD_REF])?;
        Ok(line.trim().split_once(' ').map(|(commit, tree)| Head {
            commit: commit.to_owned(),
            tree: tree.to_owned(),
        }))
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
        let mut command = self.repo.command(&args);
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
    /// beyond the history this shadow keeps.
    ///
    /// A row is two commits, the before state with no parent and the after state
    /// on top of it, and the ref names the second. Dropping a row deletes its ref
    /// and rewrites nothing, so the rows that stay keep their ids.
    fn record(
        &self,
        head: &Head,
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

        let at = unix_now();
        let before = self.commit(before_tree, None, &format!("before: {label}\n"), at)?;
        let after = self.commit(after_tree, Some(&before), &message, at)?;

        let mut commands = format!(
            "create {} {after}\nupdate {HEAD_REF} {after} {}\n",
            row_ref(seq),
            head.commit
        );
        let dropped = (refs.len() + 1).saturating_sub(self.max_history.max(1));
        for (old_seq, commit) in refs.iter().take(dropped) {
            commands.push_str(&format!("delete {} {commit}\n", row_ref(*old_seq)));
        }
        self.update_refs(&commands)?;
        if dropped > 0 {
            let marker = self.plugin_dir.join(PRUNE_DUE);
            fs::write(&marker, b"").map_err(|error| io_refusal("write", &marker, &error))?;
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
        })
    }

    /// The tree `before` holds, once every object it needs is known to be
    /// there. Objects borrowed from the checkout can be collected by the user's
    /// own git, and a restore that found one missing halfway would leave the
    /// work tree in two states, so the check comes first.
    fn restorable_tree(&self, before: &str) -> Result<String, Refusal> {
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
        let tree = String::from_utf8_lossy(&tree.stdout).trim().to_owned();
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

    /// Refuse when a restore would put a file where a directory is and that
    /// directory holds files the checkout ignores. Git replaces the directory
    /// with everything in it, which would destroy files no checkpoint holds.
    fn refuse_to_destroy_ignored_files(&self, changes: &[Change]) -> Result<(), Refusal> {
        for change in changes
            .iter()
            .filter(|change| !change.gitlink && change.status == Status::Added)
        {
            let in_the_way = fs::symlink_metadata(self.root.join(&change.path))
                .is_ok_and(|metadata| metadata.is_dir());
            if !in_the_way {
                continue;
            }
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
        }
        Ok(())
    }

    /// Delete the objects dropped rows alone held, if a drop left a marker.
    /// Whether it ran.
    ///
    /// Objects outlive their row's ref until this runs. One that a snapshot has
    /// written but not yet pointed a ref at looks unreachable to a prune, so it
    /// takes the same lock as every other call; a second process sharing one
    /// shadow would not be held back by it.
    pub(crate) fn prune_if_due(&self) -> Result<bool, Refusal> {
        let _guard = self.guard();
        let marker = self.plugin_dir.join(PRUNE_DUE);
        if !marker.exists() {
            return Ok(false);
        }
        self.repo.run(&["prune", "--expire=now"])?;
        fs::remove_file(&marker).map_err(|error| io_refusal("remove", &marker, &error))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::git::testing::{commit, repository, run};

    /// A checkout with one commit, a directory for the shadow beside it, and the
    /// lookup of the user's global ignore file pointed at nothing.
    struct Fixture {
        _temp: tempfile::TempDir,
        base: PathBuf,
        root: PathBuf,
        plugin_dir: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().expect("temp");
            let base = fs::canonicalize(temp.path()).expect("canonical");
            let root = base.join("proj");
            repository(&root, false);
            let plugin_dir = base.join("plugin");
            fs::create_dir_all(&plugin_dir).expect("plugin dir");
            Self {
                _temp: temp,
                base,
                root,
                plugin_dir,
            }
        }

        fn open(&self, max_history: usize) -> Shadow {
            self.try_open(&self.root, max_history)
                .expect("opens")
                .expect("a checkout")
        }

        fn try_open(&self, root: &Path, max_history: usize) -> Result<Option<Shadow>, Refusal> {
            self.try_open_with_global(root, max_history, Path::new("/dev/null"))
        }

        /// Open with `global` as the user's global git configuration.
        fn try_open_with_global(
            &self,
            root: &Path,
            max_history: usize,
            global: &Path,
        ) -> Result<Option<Shadow>, Refusal> {
            let settings = Settings {
                max_history,
                ..Settings::default()
            };
            self.try_open_settings(root, Some(&settings), global)
        }

        /// The shadow as a session with these settings opens it.
        fn open_settings(&self, settings: &Settings) -> Shadow {
            self.try_open_settings(&self.root, Some(settings), Path::new("/dev/null"))
                .expect("opens")
                .expect("a checkout")
        }

        /// The shadow as an opener with no settings of its own opens it.
        fn open_recorded(&self) -> Shadow {
            self.try_open_settings(&self.root, None, Path::new("/dev/null"))
                .expect("opens")
                .expect("a checkout")
        }

        fn try_open_settings(
            &self,
            root: &Path,
            settings: Option<&Settings>,
            global: &Path,
        ) -> Result<Option<Shadow>, Refusal> {
            Shadow::open_with(
                &self.plugin_dir,
                root,
                settings,
                &[
                    ("GIT_CONFIG_GLOBAL", global),
                    ("XDG_CONFIG_HOME", Path::new("")),
                    ("HOME", &self.base),
                ],
            )
        }

        /// Run git against the shadow repository, to look at what it holds.
        fn shadow_git(&self, args: &[&str]) -> String {
            let repo = self.plugin_dir.join("repo");
            let mut all = vec!["--git-dir", repo.to_str().expect("utf8")];
            all.extend_from_slice(args);
            run(&self.base, &all)
        }

        /// The paths in the state `commit` holds.
        fn paths_in(&self, commit: &str) -> Vec<String> {
            self.shadow_git(&["ls-tree", "-r", "--name-only", commit])
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    fn write(root: &Path, relative: &str, contents: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        fs::write(path, contents).expect("write");
    }

    /// A shadow that has its baseline: the checkout as it stands.
    fn started(fx: &Fixture, max_history: usize) -> Shadow {
        let shadow = fx.open(max_history);
        let baseline = shadow
            .snapshot(Kind::Start, "start", None, None)
            .expect("snapshots");
        assert_eq!(baseline, None, "the baseline is not a restore point");
        shadow
    }

    fn call(shadow: &Shadow, label: &str) -> Row {
        shadow
            .snapshot(Kind::Call, label, None, None)
            .expect("snapshots")
            .expect("something changed")
    }

    #[test]
    fn a_root_without_a_git_entry_is_not_a_checkout() {
        let temp = tempfile::tempdir().expect("temp");
        let plugin_dir = tempfile::tempdir().expect("plugin dir");
        let opened = Shadow::open(plugin_dir.path(), temp.path(), None).expect("opens");
        assert!(opened.is_none());
    }

    #[test]
    fn a_checkout_gets_a_shadow_repository_of_its_own() {
        let fx = Fixture::new();
        fx.open(100);
        let repo = fx.plugin_dir.join("repo");
        assert!(repo.join("HEAD").is_file());
        let config = fs::read_to_string(repo.join("config")).expect("config");
        for setting in [
            "logAllRefUpdates = false",
            "auto = 0",
            "hooksPath = /dev/null",
            "fsmonitor = false",
            "autocrlf = false",
            "safecrlf = false",
            "symlinks = true",
            "filemode = true",
        ] {
            assert!(config.contains(setting), "{setting} is in\n{config}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_shadow_repository_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let fx = Fixture::new();
        fx.open(100);
        let mode = fs::metadata(fx.plugin_dir.join("repo"))
            .expect("repo")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn the_shadow_borrows_the_checkouts_objects() {
        let fx = Fixture::new();
        fx.open(100);
        let alternates = fs::read_to_string(fx.plugin_dir.join("repo/objects/info/alternates"))
            .expect("alternates");
        assert_eq!(
            alternates,
            format!("{}\n", fx.root.join(".git/objects").display())
        );
    }

    #[test]
    fn a_linked_worktree_borrows_the_common_objects() {
        let fx = Fixture::new();
        let linked = fx.base.join("linked");
        run(
            &fx.root,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "other",
                linked.to_str().expect("utf8"),
            ],
        );
        let linked = fs::canonicalize(&linked).expect("canonical");
        assert!(
            linked.join(".git").is_file(),
            "a linked worktree has a .git file"
        );
        fx.try_open(&linked, 100)
            .expect("opens")
            .expect("a checkout");
        let alternates = fs::read_to_string(fx.plugin_dir.join("repo/objects/info/alternates"))
            .expect("alternates");
        assert_eq!(
            alternates,
            format!("{}\n", fx.root.join(".git/objects").display())
        );
    }

    #[test]
    fn a_git_file_that_is_not_a_pointer_is_refused() {
        let fx = Fixture::new();
        let odd = fx.base.join("odd");
        fs::create_dir_all(&odd).expect("odd");
        fs::write(odd.join(".git"), "not a pointer\n").expect("git file");
        let refusal = fx.try_open(&odd, 100).expect_err("malformed");
        assert!(refusal.problem.contains(".git"), "{refusal}");
    }

    #[test]
    fn a_git_file_pointing_at_nothing_is_refused() {
        let fx = Fixture::new();
        let odd = fx.base.join("odd");
        fs::create_dir_all(&odd).expect("odd");
        fs::write(odd.join(".git"), "gitdir: /no/such/gitdir\n").expect("git file");
        let refusal = fx.try_open(&odd, 100).expect_err("dangling");
        assert!(refusal.problem.contains("/no/such/gitdir"), "{refusal}");
    }

    #[test]
    fn a_git_directory_without_an_object_store_is_refused() {
        let fx = Fixture::new();
        let odd = fx.base.join("odd");
        fs::create_dir_all(odd.join(".git")).expect("odd");
        let refusal = fx.try_open(&odd, 100).expect_err("no objects");
        assert!(refusal.problem.contains("objects"), "{refusal}");
    }

    #[test]
    fn a_shadow_directory_inside_the_checkout_is_refused() {
        let fx = Fixture::new();
        let inside = fx.root.join(".servo-checkpoints");
        fs::create_dir_all(&inside).expect("inside");
        let refusal =
            Shadow::open_with(&inside, &fx.root, None, &[]).expect_err("self-referential");
        assert!(refusal.problem.contains("inside the checkout"), "{refusal}");
    }

    #[test]
    fn the_checkouts_info_exclude_is_copied_into_the_shadow_on_every_open() {
        let fx = Fixture::new();
        fs::create_dir_all(fx.root.join(".git/info")).expect("info");
        fs::write(fx.root.join(".git/info/exclude"), "*.tmp\n").expect("exclude");
        fx.open(100);
        let copied = || fs::read_to_string(fx.plugin_dir.join("repo/info/exclude")).expect("copy");
        assert_eq!(copied(), "*.tmp\n");
        fs::write(fx.root.join(".git/info/exclude"), "*.bak\n").expect("exclude");
        fx.open(100);
        assert_eq!(copied(), "*.bak\n");
    }

    #[test]
    fn opening_a_checkout_with_the_real_environment_finds_it() {
        let fx = Fixture::new();
        let opened = Shadow::open(&fx.plugin_dir, &fx.root, None).expect("opens");
        assert!(opened.is_some());
    }

    #[test]
    fn the_first_snapshot_is_a_baseline_with_no_parent_and_no_row() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        assert!(shadow.rows().expect("rows").is_empty());
        let head = fx.shadow_git(&["rev-parse", "--verify", "refs/servo/head"]);
        let parents = fx.shadow_git(&["rev-list", "--parents", "-n", "1", head.trim()]);
        assert_eq!(parents.trim(), head.trim(), "a commit with no parents");
        assert_eq!(fx.paths_in(head.trim()), ["README"]);
    }

    #[test]
    fn a_snapshot_with_nothing_changed_records_no_row() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        let again = shadow
            .snapshot(Kind::Call, "nothing", None, None)
            .expect("snapshots");
        assert_eq!(again, None);
        assert!(shadow.rows().expect("rows").is_empty());
    }

    #[test]
    fn a_change_is_a_row_holding_the_states_before_and_after() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        let row = shadow
            .snapshot(
                Kind::Call,
                "write a.txt",
                Some("call-1"),
                Some("make a file"),
            )
            .expect("snapshots")
            .expect("a row");
        assert_eq!(row.seq, 1);
        assert_eq!(row.label, "write a.txt");
        assert_eq!(row.kind, Kind::Call);
        assert_eq!(row.call.as_deref(), Some("call-1"));
        assert_eq!(row.prompt.as_deref(), Some("make a file"));
        assert_eq!(row.files, 1);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_secs();
        assert!(
            row.at.unsigned_abs().abs_diff(now) <= 5,
            "{} vs {now}",
            row.at
        );
        assert_eq!(fx.paths_in(&row.before), ["README"]);
        assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
        let parents = fx.shadow_git(&["rev-list", "--parents", "-n", "1", &row.before]);
        assert_eq!(parents.trim(), row.before, "the before state has no parent");
        let parents = fx.shadow_git(&["rev-list", "--parents", "-n", "1", &row.after]);
        assert_eq!(parents.trim(), format!("{} {}", row.after, row.before));
        let at = |name: &str| fx.shadow_git(&["rev-parse", name]).trim().to_owned();
        assert_eq!(at("refs/servo/checkpoints/000001"), row.after);
        assert_eq!(at("refs/servo/head"), row.after);
        assert!(!shadow.rows().expect("rows").is_empty());
    }

    #[test]
    fn rows_are_listed_newest_first_exactly_as_they_were_recorded() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        let first = shadow
            .snapshot(Kind::Call, "first", Some("c1"), Some("do a thing"))
            .expect("snapshots")
            .expect("a row");
        write(&fx.root, "b.txt", "b\n");
        let second = shadow
            .snapshot(Kind::Outside, "second", None, None)
            .expect("snapshots")
            .expect("a row");
        assert_eq!(shadow.rows().expect("rows"), [second, first]);
    }

    #[test]
    fn a_label_cannot_forge_a_trailer() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        let row = shadow
            .snapshot(
                Kind::Call,
                "innocent\n\nServo-Kind: undo\nServo-Call: forged\r\nServo-Files: 99",
                None,
                Some("p\nServo-Kind: start"),
            )
            .expect("snapshots")
            .expect("a row");
        assert_eq!(row.kind, Kind::Call);
        assert_eq!(row.call, None);
        assert_eq!(row.files, 1);
        assert!(
            !row.label.contains('\n') && !row.label.contains('\r'),
            "{:?}",
            row.label
        );
        assert_eq!(row.prompt.as_deref(), Some("p"));
        let message = fx.shadow_git(&["log", "-1", "--format=%B", &row.after]);
        let kinds = message
            .lines()
            .filter(|line| line.starts_with("Servo-Kind:"))
            .count();
        assert_eq!(kinds, 1, "{message}");
        assert_eq!(shadow.rows().expect("rows"), [row]);
    }

    #[test]
    fn control_characters_are_cut_from_the_label_and_the_prompt_to_its_first_sixty_characters() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        let long = format!("{}\nsecond line", "é".repeat(80));
        let row = shadow
            .snapshot(Kind::Call, "esc\u{1b}[31m\u{0}x", None, Some(&long))
            .expect("snapshots")
            .expect("a row");
        assert!(!row.label.chars().any(char::is_control), "{:?}", row.label);
        assert_eq!(row.prompt, Some("é".repeat(60)));
    }

    #[test]
    fn a_blank_label_still_makes_a_readable_row() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        let row = shadow
            .snapshot(Kind::Call, " \n ", None, Some("  "))
            .expect("snapshots")
            .expect("a row");
        assert_eq!(row.label, "(unlabelled)");
        assert_eq!(row.prompt, None);
        assert_eq!(shadow.rows().expect("rows"), [row]);
    }

    #[test]
    fn row_numbers_and_history_survive_reopening_the_shadow() {
        let fx = Fixture::new();
        let first = {
            let shadow = started(&fx, 100);
            write(&fx.root, "a.txt", "a\n");
            call(&shadow, "first")
        };
        let shadow = fx.open(100);
        assert_eq!(
            shadow
                .snapshot(Kind::Start, "again", None, None)
                .expect("snapshots"),
            None,
            "a reopened shadow keeps its baseline"
        );
        write(&fx.root, "b.txt", "b\n");
        let second = call(&shadow, "second");
        assert_eq!(second.seq, 2);
        assert_eq!(shadow.rows().expect("rows"), [second, first]);
    }

    #[test]
    fn the_checkouts_git_directory_is_never_captured() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        let row = call(&shadow, "a");
        assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
    }

    #[test]
    fn a_linked_worktrees_git_file_is_never_captured() {
        let fx = Fixture::new();
        let linked = fx.base.join("linked");
        run(
            &fx.root,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "other",
                linked.to_str().expect("utf8"),
            ],
        );
        let linked = fs::canonicalize(&linked).expect("canonical");
        let shadow = fx
            .try_open(&linked, 100)
            .expect("opens")
            .expect("a checkout");
        shadow
            .snapshot(Kind::Start, "start", None, None)
            .expect("snapshots");
        write(&linked, "a.txt", "a\n");
        let row = call(&shadow, "a");
        assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
        let main_refs = run(&fx.root, &["for-each-ref"]);
        assert!(!main_refs.contains("servo"), "{main_refs}");
    }

    #[test]
    fn a_nested_repository_is_one_entry_and_its_files_are_not_captured() {
        let fx = Fixture::new();
        let nested = fx.root.join("nested");
        repository(&nested, true);
        crate::git::testing::commit(&nested, "inner.txt", "inner\n", "inner");
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        let row = call(&shadow, "a");
        assert_eq!(fx.paths_in(&row.after), ["README", "a.txt", "nested"]);
        let entry = fx.shadow_git(&["ls-tree", &row.after, "nested"]);
        assert!(entry.starts_with("160000 commit "), "{entry}");
    }

    #[test]
    fn a_nested_repository_with_no_commit_does_not_stop_snapshots() {
        let fx = Fixture::new();
        repository(&fx.root.join("fresh"), true);
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        let row = call(&shadow, "a");
        assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
    }

    #[test]
    fn a_failing_add_that_is_not_a_nested_repository_is_a_refusal() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        fs::write(fx.plugin_dir.join("index"), "not an index").expect("corrupt index");
        let refusal = shadow
            .snapshot(Kind::Call, "x", None, None)
            .expect_err("the index is damaged");
        assert!(refusal.problem.starts_with("git "), "{refusal}");
    }

    #[test]
    fn files_the_checkout_ignores_are_not_captured() {
        let fx = Fixture::new();
        write(&fx.root, ".gitignore", "*.log\n");
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        write(&fx.root, "debug.log", "noise\n");
        let row = call(&shadow, "a");
        assert_eq!(fx.paths_in(&row.after), [".gitignore", "README", "a.txt"]);
    }

    #[test]
    fn files_the_checkouts_info_exclude_ignores_are_not_captured() {
        let fx = Fixture::new();
        fs::create_dir_all(fx.root.join(".git/info")).expect("info");
        fs::write(fx.root.join(".git/info/exclude"), "*.tmp\n").expect("exclude");
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        write(&fx.root, "scratch.tmp", "noise\n");
        let row = call(&shadow, "a");
        assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
    }

    #[test]
    fn files_the_users_global_ignore_file_ignores_are_not_captured() {
        let fx = Fixture::new();
        let ignore = fx.base.join("global-ignore");
        fs::write(&ignore, "*.cache\n").expect("ignore");
        let global = fx.base.join("gitconfig");
        fs::write(
            &global,
            format!("[core]\n\texcludesFile = {}\n", ignore.display()),
        )
        .expect("config");
        let shadow = fx
            .try_open_with_global(&fx.root, 100, &global)
            .expect("opens")
            .expect("a checkout");
        shadow
            .snapshot(Kind::Start, "start", None, None)
            .expect("snapshots");
        write(&fx.root, "a.txt", "a\n");
        write(&fx.root, "build.cache", "noise\n");
        let row = call(&shadow, "a");
        assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);
    }

    #[test]
    fn a_tracked_file_the_checkout_already_holds_is_borrowed_not_copied() {
        let fx = Fixture::new();
        started(&fx, 100);
        fx.shadow_git(&["rev-parse", "--verify", "refs/servo/head"]);
        let blob = run(&fx.root, &["rev-parse", "HEAD:README"]);
        let blob = blob.trim();
        let loose = fx
            .plugin_dir
            .join("repo/objects")
            .join(&blob[..2])
            .join(&blob[2..]);
        assert!(!loose.exists(), "{} was copied", loose.display());
        let head = fx.shadow_git(&["rev-parse", "refs/servo/head"]);
        let head = head.trim();
        let own = fx
            .plugin_dir
            .join("repo/objects")
            .join(&head[..2])
            .join(&head[2..]);
        assert!(own.is_file(), "the shadow wrote its own baseline commit");
        fx.shadow_git(&["cat-file", "-e", blob]);
    }

    /// Every file under `dir`, relative to it, with its size.
    fn listing(dir: &Path) -> Vec<(PathBuf, u64)> {
        fn walk(base: &Path, dir: &Path, into: &mut Vec<(PathBuf, u64)>) {
            for entry in fs::read_dir(dir).expect("read dir") {
                let entry = entry.expect("entry");
                let path = entry.path();
                if path.is_dir() {
                    walk(base, &path, into);
                } else {
                    let size = entry.metadata().expect("metadata").len();
                    into.push((path.strip_prefix(base).expect("prefix").to_path_buf(), size));
                }
            }
        }
        let mut found = Vec::new();
        walk(dir, dir, &mut found);
        found.sort();
        found
    }

    /// What the user's own repository holds that a shadow must not change.
    #[derive(Debug, PartialEq, Eq)]
    struct RepositoryState {
        files: Vec<(PathBuf, u64)>,
        head: Vec<u8>,
        config: Vec<u8>,
        index: Vec<u8>,
        refs: String,
        status: String,
    }

    fn repository_state(root: &Path) -> RepositoryState {
        // Looking at the status refreshes the index, so it comes first.
        let status = run(root, &["status", "--porcelain"]);
        let git = root.join(".git");
        let bytes = |name: &str| fs::read(git.join(name)).expect(name);
        RepositoryState {
            files: listing(&git),
            head: bytes("HEAD"),
            config: bytes("config"),
            index: bytes("index"),
            refs: run(root, &["for-each-ref"]),
            status,
        }
    }

    #[test]
    fn a_snapshot_changes_nothing_in_the_users_repository() {
        let fx = Fixture::new();
        write(&fx.root, "tracked.txt", "tracked\n");
        run(&fx.root, &["add", "tracked.txt"]);
        let before = repository_state(&fx.root);

        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        call(&shadow, "a");
        fs::remove_file(fx.root.join("a.txt")).expect("remove");

        assert_eq!(repository_state(&fx.root), before);
    }

    #[test]
    fn an_undo_changes_nothing_in_the_users_repository() {
        let fx = Fixture::new();
        write(&fx.root, "tracked.txt", "tracked\n");
        run(&fx.root, &["add", "tracked.txt"]);
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        write(&fx.root, "dir/b.txt", "b\n");
        let row = call(&shadow, "two new files");
        let before = repository_state(&fx.root);

        shadow.undo(&row).expect("undoes");

        let after = repository_state(&fx.root);
        assert_eq!(
            after.files, before.files,
            "nothing in .git was added or changed"
        );
        assert_eq!(after.head, before.head);
        assert_eq!(after.config, before.config);
        assert_eq!(after.index, before.index);
        assert_eq!(after.refs, before.refs);
        assert_eq!(after.status, "A  tracked.txt\n");
    }

    fn read(root: &Path, relative: &str) -> String {
        fs::read_to_string(root.join(relative)).expect(relative)
    }

    #[test]
    fn an_undo_puts_a_changed_file_back() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "README", "changed\n");
        let row = call(&shadow, "edit README");
        let undone = shadow.undo(&row).expect("undoes");
        assert_eq!(read(&fx.root, "README"), "hello\n");
        assert_eq!(undone.changed_back, ["README"]);
        assert!(undone.recreated.is_empty() && undone.removed.is_empty());
        assert!(undone.outside.is_empty());
    }

    #[test]
    fn an_undo_recreates_a_file_deleted_since() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        fs::remove_file(fx.root.join("README")).expect("remove");
        let row = call(&shadow, "rm README");
        let undone = shadow.undo(&row).expect("undoes");
        assert_eq!(read(&fx.root, "README"), "hello\n");
        assert_eq!(undone.recreated, ["README"]);
        assert!(undone.changed_back.is_empty() && undone.removed.is_empty());
    }

    #[test]
    fn an_undo_removes_a_file_created_since_and_the_directories_it_leaves_empty() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "deep/er/new.txt", "new\n");
        let row = call(&shadow, "create");
        let undone = shadow.undo(&row).expect("undoes");
        assert!(!fx.root.join("deep").exists());
        assert_eq!(undone.removed, ["deep/er/new.txt"]);
        assert!(undone.changed_back.is_empty() && undone.recreated.is_empty());
    }

    #[test]
    fn an_undo_reports_each_path_once_sorted_and_relative_to_the_checkout() {
        let fx = Fixture::new();
        write(&fx.root, "b.txt", "b\n");
        write(&fx.root, "a.txt", "a\n");
        write(&fx.root, "sub/gone2.txt", "2\n");
        write(&fx.root, "sub/gone1.txt", "1\n");
        let shadow = started(&fx, 100);
        write(&fx.root, "b.txt", "b2\n");
        write(&fx.root, "a.txt", "a2\n");
        fs::remove_file(fx.root.join("sub/gone2.txt")).expect("remove");
        fs::remove_file(fx.root.join("sub/gone1.txt")).expect("remove");
        write(&fx.root, "z/new2.txt", "n\n");
        write(&fx.root, "z/new1.txt", "n\n");
        let row = call(&shadow, "everything");
        let undone = shadow.undo(&row).expect("undoes");
        assert_eq!(undone.changed_back, ["a.txt", "b.txt"]);
        assert_eq!(undone.recreated, ["sub/gone1.txt", "sub/gone2.txt"]);
        assert_eq!(undone.removed, ["z/new1.txt", "z/new2.txt"]);
    }

    #[test]
    fn changes_made_by_hand_become_an_outside_row_and_are_named_by_the_undo() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        let row = call(&shadow, "make a");
        write(&fx.root, "README", "hand edit\n");
        write(&fx.root, "hand.txt", "by hand\n");

        let undone = shadow.undo(&row).expect("undoes");

        assert_eq!(undone.outside, ["README", "hand.txt"]);
        assert!(!fx.root.join("a.txt").exists());
        assert!(!fx.root.join("hand.txt").exists());
        assert_eq!(read(&fx.root, "README"), "hello\n");
        let rows = shadow.rows().expect("rows");
        let kinds: Vec<_> = rows.iter().map(|row| row.kind).collect();
        assert_eq!(kinds, [Kind::Undo, Kind::Outside, Kind::Call]);
        assert_eq!(rows[1].label, "Changes since the last checkpoint");
        assert_eq!(rows[1].files, 2);
    }

    #[test]
    fn the_hand_made_changes_an_undo_reverted_can_themselves_be_undone() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a\n");
        let row = call(&shadow, "make a");
        write(&fx.root, "hand.txt", "by hand\n");
        shadow.undo(&row).expect("undoes");
        let outside = shadow
            .rows()
            .expect("rows")
            .into_iter()
            .find(|row| row.kind == Kind::Outside)
            .expect("an outside row");
        shadow
            .undo(&outside)
            .expect("undoes the hand-made change's absence");
        assert!(
            !fx.root.join("hand.txt").exists(),
            "back to before the hand-made file"
        );
    }

    #[test]
    fn an_undo_is_a_row_labelled_with_the_row_it_undid() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "README", "changed\n");
        let row = call(&shadow, "edit README");
        shadow.undo(&row).expect("undoes");
        let rows = shadow.rows().expect("rows");
        assert_eq!(rows[0].kind, Kind::Undo);
        assert_eq!(rows[0].label, "/undo to before edit README");
        assert_eq!(rows[0].seq, 2);
        assert_eq!(rows[0].files, 1);
    }

    #[test]
    fn undoing_an_undo_restores_the_state_before_the_undo() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "README", "changed\n");
        write(&fx.root, "a.txt", "a\n");
        let row = call(&shadow, "edit");
        shadow.undo(&row).expect("undoes");
        assert_eq!(read(&fx.root, "README"), "hello\n");
        let undo_row = shadow.rows().expect("rows").remove(0);
        assert_eq!(undo_row.kind, Kind::Undo);

        let undone = shadow.undo(&undo_row).expect("undoes the undo");

        assert_eq!(read(&fx.root, "README"), "changed\n");
        assert_eq!(read(&fx.root, "a.txt"), "a\n");
        assert_eq!(undone.changed_back, ["README"]);
        assert_eq!(undone.recreated, ["a.txt"]);
    }

    #[test]
    fn an_undo_does_not_rewrite_files_it_has_no_reason_to_touch() {
        let fx = Fixture::new();
        write(&fx.root, "keep.txt", "untouched\n");
        let shadow = started(&fx, 100);
        write(&fx.root, "README", "changed\n");
        let row = call(&shadow, "edit README");
        let modified = || {
            fs::metadata(fx.root.join("keep.txt"))
                .expect("meta")
                .modified()
                .expect("mtime")
        };
        let before = modified();
        std::thread::sleep(std::time::Duration::from_millis(50));
        shadow.undo(&row).expect("undoes");
        assert_eq!(read(&fx.root, "README"), "hello\n", "the undo did happen");
        assert_eq!(
            modified(),
            before,
            "a build tool would see keep.txt as changed"
        );
    }

    #[test]
    fn an_undo_with_nothing_to_change_records_no_row() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "README", "changed\n");
        let row = call(&shadow, "edit README");
        shadow.undo(&row).expect("undoes");
        let again = shadow.undo(&row).expect("undoes again");
        assert_eq!(again, Undone::default());
        assert_eq!(
            shadow.rows().expect("rows").len(),
            2,
            "the edit and the one undo"
        );
    }

    #[test]
    fn an_undo_needing_an_object_that_is_gone_is_refused_and_changes_nothing() {
        let fx = Fixture::new();
        write(
            &fx.root,
            "only-in-shadow.txt",
            "the checkout never committed this\n",
        );
        let shadow = started(&fx, 100);
        fs::remove_file(fx.root.join("only-in-shadow.txt")).expect("remove");
        write(&fx.root, "README", "changed\n");
        let row = call(&shadow, "delete and edit");
        let id = fx.shadow_git(&["rev-parse", &format!("{}:only-in-shadow.txt", row.before)]);
        let id = id.trim();
        let loose = fx
            .plugin_dir
            .join("repo/objects")
            .join(&id[..2])
            .join(&id[2..]);
        fs::remove_file(&loose).expect("the shadow's own copy");

        let refusal = shadow.undo(&row).expect_err("an object is gone");

        assert!(refusal.problem.contains("1 object"), "{refusal}");
        assert!(refusal.problem.contains("nothing was changed"), "{refusal}");
        assert_eq!(read(&fx.root, "README"), "changed\n");
        assert!(!fx.root.join("only-in-shadow.txt").exists());
        assert_eq!(shadow.rows().expect("rows").len(), 1, "no undo row");
    }

    #[test]
    fn an_undo_of_a_row_that_does_not_exist_is_refused_and_changes_nothing() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "README", "changed\n");
        let mut row = call(&shadow, "edit");
        row.before = "0".repeat(40);
        let refusal = shadow.undo(&row).expect_err("unknown commit");
        assert!(refusal.problem.contains("nothing was changed"), "{refusal}");
        assert_eq!(read(&fx.root, "README"), "changed\n");
    }

    #[test]
    fn an_undo_leaves_files_the_checkout_ignores_alone() {
        let fx = Fixture::new();
        write(&fx.root, ".gitignore", "*.log\nbuild/\n");
        write(&fx.root, "debug.log", "noise\n");
        write(&fx.root, "build/out.bin", "artifact\n");
        let shadow = started(&fx, 100);
        write(&fx.root, "README", "changed\n");
        write(&fx.root, "new.txt", "new\n");
        write(&fx.root, "debug.log", "more noise\n");
        write(&fx.root, "build/other.bin", "another\n");
        let row = call(&shadow, "edit");
        shadow.undo(&row).expect("undoes");
        assert_eq!(read(&fx.root, "README"), "hello\n");
        assert!(!fx.root.join("new.txt").exists());
        assert_eq!(read(&fx.root, "debug.log"), "more noise\n");
        assert_eq!(read(&fx.root, "build/out.bin"), "artifact\n");
        assert_eq!(read(&fx.root, "build/other.bin"), "another\n");
    }

    #[test]
    fn an_ignored_file_inside_a_directory_the_undo_removes_keeps_the_directory() {
        let fx = Fixture::new();
        write(&fx.root, ".gitignore", "*.log\n");
        let shadow = started(&fx, 100);
        write(&fx.root, "newdir/a.txt", "a\n");
        write(&fx.root, "newdir/cache.log", "keep me\n");
        let row = call(&shadow, "create");
        let undone = shadow.undo(&row).expect("undoes");
        assert!(!fx.root.join("newdir/a.txt").exists());
        assert_eq!(read(&fx.root, "newdir/cache.log"), "keep me\n");
        assert_eq!(undone.removed, ["newdir/a.txt"]);
    }

    #[test]
    fn a_directory_holding_ignored_files_where_a_file_must_return_is_refused_untouched() {
        let fx = Fixture::new();
        write(&fx.root, ".gitignore", "*.log\n");
        write(&fx.root, "x", "a file\n");
        let shadow = started(&fx, 100);
        fs::remove_file(fx.root.join("x")).expect("remove");
        write(&fx.root, "x/y.txt", "y\n");
        write(&fx.root, "x/z.log", "precious\n");
        let row = call(&shadow, "turn x into a directory");

        let refusal = shadow.undo(&row).expect_err("it would destroy z.log");

        assert!(refusal.problem.contains("x/z.log"), "{refusal}");
        assert!(refusal.problem.contains("nothing was changed"), "{refusal}");
        assert_eq!(read(&fx.root, "x/z.log"), "precious\n");
        assert_eq!(read(&fx.root, "x/y.txt"), "y\n");
        assert_eq!(shadow.rows().expect("rows").len(), 1);
    }

    #[test]
    fn a_nested_repository_created_since_is_left_in_place_and_not_reported() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "README", "changed\n");
        let nested = fx.root.join("nested");
        repository(&nested, true);
        crate::git::testing::commit(&nested, "inner.txt", "inner\n", "inner");
        let row = call(&shadow, "edit and clone");

        let undone = shadow.undo(&row).expect("undoes");

        assert_eq!(read(&fx.root, "README"), "hello\n");
        assert_eq!(read(&nested, "inner.txt"), "inner\n");
        assert!(nested.join(".git").is_dir());
        assert_eq!(undone.changed_back, ["README"]);
        assert!(undone.removed.is_empty(), "{undone:?}");
    }

    #[test]
    fn a_nested_repository_that_moved_on_is_left_as_it_is() {
        let fx = Fixture::new();
        let nested = fx.root.join("nested");
        repository(&nested, true);
        crate::git::testing::commit(&nested, "inner.txt", "first\n", "first");
        let shadow = started(&fx, 100);
        write(&fx.root, "README", "changed\n");
        crate::git::testing::commit(&nested, "inner.txt", "second\n", "second");
        let row = call(&shadow, "edit and commit inside");

        let undone = shadow.undo(&row).expect("undoes");

        assert_eq!(read(&fx.root, "README"), "hello\n");
        assert_eq!(read(&nested, "inner.txt"), "second\n");
        assert_eq!(undone.changed_back, ["README"]);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_and_the_executable_bit_survive_an_undo() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let fx = Fixture::new();
        write(&fx.root, "run.sh", "#!/bin/sh\n");
        fs::set_permissions(fx.root.join("run.sh"), fs::Permissions::from_mode(0o755))
            .expect("chmod");
        symlink("README", fx.root.join("link")).expect("symlink");
        let shadow = started(&fx, 100);
        fs::set_permissions(fx.root.join("run.sh"), fs::Permissions::from_mode(0o644))
            .expect("chmod");
        fs::remove_file(fx.root.join("link")).expect("remove");
        write(&fx.root, "link", "now a plain file\n");
        let row = call(&shadow, "break both");

        let undone = shadow.undo(&row).expect("undoes");

        let mode = fs::metadata(fx.root.join("run.sh"))
            .expect("meta")
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "executable again");
        assert_eq!(
            fs::read_link(fx.root.join("link")).expect("a symlink"),
            Path::new("README")
        );
        assert_eq!(undone.changed_back, ["link", "run.sh"]);
    }

    /// Makes a directory writable again when dropped, so a failing test does not
    /// leave a temporary directory that cannot be removed.
    #[cfg(unix)]
    struct Unlock(PathBuf);

    #[cfg(unix)]
    impl Drop for Unlock {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_restore_that_fails_partway_is_rolled_back_and_the_refusal_says_both() {
        use std::os::unix::fs::PermissionsExt;
        let fx = Fixture::new();
        write(&fx.root, "a.txt", "a1\n");
        write(&fx.root, "sub/file.txt", "f\n");
        let shadow = started(&fx, 100);
        write(&fx.root, "a.txt", "a2\n");
        fs::remove_file(fx.root.join("sub/file.txt")).expect("remove");
        let row = call(&shadow, "edit a and delete sub/file.txt");
        let sub = fx.root.join("sub");
        let _unlock = Unlock(sub.clone());
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o555)).expect("lock");
        if fs::write(sub.join("probe"), "").is_ok() {
            // Running as a user permissions do not bind: the failure cannot be made.
            return;
        }

        let refusal = shadow
            .undo(&row)
            .expect_err("sub/file.txt cannot be created");

        assert!(refusal.problem.contains("Permission denied"), "{refusal}");
        assert!(refusal.problem.contains("rolled back"), "{refusal}");
        assert_eq!(
            read(&fx.root, "a.txt"),
            "a2\n",
            "a.txt is back to before the undo"
        );
        assert!(!sub.join("file.txt").exists());
        assert_eq!(shadow.rows().expect("rows").len(), 1, "no undo row");
    }

    /// Whether the shadow repository can read the object `id`.
    fn has_object(fx: &Fixture, id: &str) -> bool {
        let repo = fx.plugin_dir.join("repo");
        std::process::Command::new("git")
            .arg("--git-dir")
            .arg(&repo)
            .args(["cat-file", "-e", id])
            .status()
            .expect("git runs")
            .success()
    }

    /// A shadow keeping `max_history` rows over a file the checkout does not
    /// track, taken through `versions` changes. The blob ids of every version,
    /// the first one included, come back with it.
    fn through_versions(
        fx: &Fixture,
        max_history: usize,
        versions: usize,
    ) -> (Shadow, Vec<String>) {
        let id = |fx: &Fixture| run(&fx.root, &["hash-object", "f.txt"]).trim().to_owned();
        write(&fx.root, "f.txt", "v0\n");
        let mut ids = vec![id(fx)];
        let shadow = started(fx, max_history);
        for n in 1..=versions {
            write(&fx.root, "f.txt", &format!("v{n}\n"));
            ids.push(id(fx));
            call(&shadow, &format!("change {n}"));
        }
        (shadow, ids)
    }

    #[test]
    fn retention_keeps_the_newest_rows_and_the_oldest_kept_one_still_undoes() {
        let fx = Fixture::new();
        let (shadow, _) = through_versions(&fx, 3, 5);
        let rows = shadow.rows().expect("rows");
        assert_eq!(
            rows.iter().map(|row| row.seq).collect::<Vec<_>>(),
            [5, 4, 3]
        );
        let refs = fx.shadow_git(&[
            "for-each-ref",
            "--format=%(refname)",
            "refs/servo/checkpoints",
        ]);
        assert_eq!(
            refs,
            "refs/servo/checkpoints/000003\nrefs/servo/checkpoints/000004\nrefs/servo/checkpoints/000005\n"
        );
        assert!(fx.plugin_dir.join("prune-due").is_file());

        shadow
            .undo(&rows[2])
            .expect("the oldest kept row still undoes");

        assert_eq!(read(&fx.root, "f.txt"), "v2\n");
    }

    #[test]
    fn a_history_limit_of_zero_still_keeps_the_newest_row() {
        let fx = Fixture::new();
        let (shadow, _) = through_versions(&fx, 0, 3);
        let rows = shadow.rows().expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].seq, 3);
    }

    #[test]
    fn a_shadow_that_dropped_nothing_has_nothing_to_prune() {
        let fx = Fixture::new();
        let (shadow, _) = through_versions(&fx, 3, 2);
        assert!(!fx.plugin_dir.join("prune-due").exists());
        assert!(!shadow.prune_if_due().expect("prunes"));
    }

    #[test]
    fn pruning_deletes_only_what_dropped_rows_alone_held_and_then_the_marker() {
        let fx = Fixture::new();
        let (shadow, ids) = through_versions(&fx, 3, 5);
        assert!(
            has_object(&fx, &ids[0]),
            "dropping a row deletes no object by itself"
        );

        assert!(shadow.prune_if_due().expect("prunes"));

        assert!(!has_object(&fx, &ids[0]), "v0 was only in the dropped rows");
        assert!(!has_object(&fx, &ids[1]), "v1 was only in the dropped rows");
        for kept in &ids[2..] {
            assert!(has_object(&fx, kept), "{kept} is in a kept row");
        }
        assert!(!fx.plugin_dir.join("prune-due").exists());
        assert!(!shadow.prune_if_due().expect("nothing is due"));
    }

    #[test]
    fn reading_rows_takes_the_same_number_of_git_runs_however_many_there_are() {
        let fx = Fixture::new();
        let (shadow, _) = through_versions(&fx, 1000, 2);
        let few = {
            let before = git::runs();
            shadow.rows().expect("rows");
            git::runs() - before
        };
        for n in 3..=25 {
            write(&fx.root, "f.txt", &format!("v{n}\n"));
            call(&shadow, &format!("change {n}"));
        }
        let many = {
            let before = git::runs();
            assert_eq!(shadow.rows().expect("rows").len(), 25);
            git::runs() - before
        };
        assert_eq!((few, many), (1, 1));
    }

    #[test]
    fn snapshots_from_two_handles_at_once_never_interleave() {
        let fx = Fixture::new();
        let first = started(&fx, 1000);
        let second = fx.open(1000);
        std::thread::scope(|scope| {
            for (name, shadow) in [("one", &first), ("two", &second)] {
                let root = &fx.root;
                scope.spawn(move || {
                    for n in 0..8 {
                        write(root, &format!("{name}-{n}.txt"), "x\n");
                        shadow
                            .snapshot(Kind::Call, &format!("{name} {n}"), None, None)
                            .expect("snapshots");
                    }
                });
            }
        });

        let rows = first.rows().expect("rows");
        let seqs: Vec<u64> = rows.iter().map(|row| row.seq).collect();
        let count = u64::try_from(rows.len()).expect("count");
        assert!((1..=16).contains(&count), "{count} rows");
        assert_eq!(
            seqs,
            (1..=count).rev().collect::<Vec<_>>(),
            "contiguous numbers"
        );
        let tree = |commit: &str| fx.shadow_git(&["rev-parse", &format!("{commit}^{{tree}}")]);
        for pair in rows.windows(2) {
            assert_eq!(
                tree(&pair[0].before),
                tree(&pair[1].after),
                "an unbroken chain"
            );
        }
        assert_eq!(
            fx.paths_in("refs/servo/head").len(),
            1 + 16,
            "every file, once"
        );
        fx.shadow_git(&["fsck", "--no-dangling"]);
    }

    #[test]
    fn a_ref_that_is_not_a_row_makes_the_listing_refuse_rather_than_guess() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        let baseline = fx.shadow_git(&["rev-parse", "refs/servo/head"]);
        fx.shadow_git(&[
            "update-ref",
            "refs/servo/checkpoints/000009",
            baseline.trim(),
        ]);
        let refusal = shadow.rows().expect_err("a commit with no trailers");
        assert!(refusal.problem.contains("unreadable"), "{refusal}");
    }

    #[test]
    fn a_row_with_a_kind_nobody_wrote_makes_the_listing_refuse() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        let head = shadow.head().expect("head").expect("a baseline");
        let forged = shadow
            .commit(
                &head.tree,
                None,
                "x\n\nServo-Kind: bogus\nServo-Files: 1\n",
                1_700_000_000,
            )
            .expect("commit");
        fx.shadow_git(&["update-ref", "refs/servo/checkpoints/000009", &forged]);
        let refusal = shadow.rows().expect_err("an unknown kind");
        assert!(refusal.problem.contains("000009 has no kind"), "{refusal}");
    }

    #[test]
    fn a_file_that_becomes_ignored_stops_being_captured_and_is_left_alone_by_an_undo() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "out.log", "v1\n");
        let first = call(&shadow, "a build writes out.log");
        write(&fx.root, ".gitignore", "*.log\n");
        let second = call(&shadow, "ignore logs");
        assert_eq!(fx.paths_in(&second.after), [".gitignore", "README"]);

        write(&fx.root, "out.log", "v2\n");
        let unchanged = shadow
            .snapshot(Kind::Call, "the build runs again", None, None)
            .expect("snapshots");
        assert_eq!(unchanged, None, "an ignored file's change is not a change");

        shadow.undo(&first).expect("undoes");
        assert_eq!(
            read(&fx.root, "out.log"),
            "v2\n",
            "an ignored file is never touched"
        );
        assert!(!fx.root.join(".gitignore").exists());
    }

    #[test]
    fn files_ignored_by_info_exclude_or_the_global_file_are_left_alone_by_an_undo() {
        let fx = Fixture::new();
        fs::create_dir_all(fx.root.join(".git/info")).expect("info");
        fs::write(fx.root.join(".git/info/exclude"), "*.tmp\n").expect("exclude");
        let ignore = fx.base.join("global-ignore");
        fs::write(&ignore, "*.cache\n").expect("ignore");
        let global = fx.base.join("gitconfig");
        fs::write(
            &global,
            format!("[core]\n\texcludesFile = {}\n", ignore.display()),
        )
        .expect("config");
        let shadow = fx
            .try_open_with_global(&fx.root, 100, &global)
            .expect("opens")
            .expect("a checkout");
        shadow
            .snapshot(Kind::Start, "start", None, None)
            .expect("snapshots");
        write(&fx.root, "scratch.tmp", "keep\n");
        write(&fx.root, "build.cache", "keep\n");
        write(&fx.root, "a.txt", "a\n");
        let row = call(&shadow, "make files");

        shadow.undo(&row).expect("undoes");

        assert!(!fx.root.join("a.txt").exists());
        assert_eq!(read(&fx.root, "scratch.tmp"), "keep\n");
        assert_eq!(read(&fx.root, "build.cache"), "keep\n");
    }

    #[test]
    fn a_file_the_checkout_starts_to_ignore_is_never_put_back_by_an_older_restore_point() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "notes.local", "v1\n");
        call(&shadow, "write notes");
        write(&fx.root, "a.txt", "a\n");
        let second = call(&shadow, "write a");

        // The checkout starts ignoring a file that earlier rows captured, then it
        // moves on, as a session resumed later finds it.
        fs::create_dir_all(fx.root.join(".git/info")).expect("info");
        fs::write(fx.root.join(".git/info/exclude"), "notes.local\n").expect("exclude");
        write(&fx.root, "notes.local", "v2\n");
        let shadow = fx.open(100);

        let undone = shadow.undo(&second).expect("undoes");
        assert_eq!(
            read(&fx.root, "notes.local"),
            "v2\n",
            "an ignored file is left alone"
        );
        assert!(!fx.root.join("a.txt").exists());
        assert_eq!(undone.removed, ["a.txt"]);
        assert!(
            undone.changed_back.is_empty() && undone.recreated.is_empty(),
            "{undone:?}"
        );
    }

    fn excluding(patterns: &[&str]) -> Settings {
        Settings {
            exclude: patterns.iter().map(|&pattern| pattern.to_owned()).collect(),
            ..Settings::default()
        }
    }

    #[test]
    fn excluded_files_are_neither_captured_nor_put_back() {
        let fx = Fixture::new();
        let shadow = fx.open_settings(&excluding(&["data/", "*.db", "-notes"]));
        shadow
            .snapshot(Kind::Start, "start", None, None)
            .expect("snapshots");
        write(&fx.root, "data/big.bin", "v1\n");
        write(&fx.root, "app.db", "v1\n");
        write(&fx.root, "-notes", "v1\n");
        write(&fx.root, "a.txt", "a\n");
        let row = call(&shadow, "make files");
        assert_eq!(fx.paths_in(&row.after), ["README", "a.txt"]);

        write(&fx.root, "data/big.bin", "v2\n");
        write(&fx.root, "app.db", "v2\n");
        let undone = shadow.undo(&row).expect("undoes");
        assert_eq!(undone.removed, ["a.txt"]);
        assert_eq!(read(&fx.root, "data/big.bin"), "v2\n");
        assert_eq!(read(&fx.root, "app.db"), "v2\n");
        assert_eq!(
            read(&fx.root, "-notes"),
            "v1\n",
            "a pattern that starts with a dash"
        );
    }

    #[test]
    fn a_file_the_checkout_tracks_is_skipped_when_a_pattern_matches_it() {
        let fx = Fixture::new();
        commit(&fx.root, "vendor.lock", "1\n", "vendor");
        let shadow = fx.open_settings(&excluding(&["vendor.lock"]));
        shadow
            .snapshot(Kind::Start, "start", None, None)
            .expect("snapshots");
        write(&fx.root, "vendor.lock", "2\n");

        let changed = shadow
            .snapshot(Kind::Call, "bump", None, None)
            .expect("snapshots");
        assert_eq!(changed, None, "a skipped file's change is not a change");
    }

    #[test]
    fn a_pattern_added_after_capture_keeps_older_rows_from_putting_a_file_back() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "data/x", "v1\n");
        call(&shadow, "write data");
        write(&fx.root, "a.txt", "a\n");
        let second = call(&shadow, "write a");

        let shadow = fx.open_settings(&excluding(&["data/"]));
        write(&fx.root, "data/x", "v2\n");
        let undone = shadow.undo(&second).expect("undoes");

        assert_eq!(read(&fx.root, "data/x"), "v2\n");
        assert_eq!(undone.removed, ["a.txt"]);
        assert!(
            undone.changed_back.is_empty() && undone.recreated.is_empty(),
            "{undone:?}"
        );
    }

    #[test]
    fn a_pattern_added_between_sessions_records_no_row_of_its_own() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "data/x", "v1\n");
        call(&shadow, "write data");

        let shadow = fx.open_settings(&excluding(&["data/"]));
        let again = shadow
            .snapshot(Kind::Outside, "outside", None, None)
            .expect("snapshots");

        assert_eq!(again, None, "nothing was changed by skipping it");
        assert_eq!(shadow.rows().expect("rows").len(), 1);
    }

    #[test]
    fn the_global_ignore_file_added_after_capture_keeps_older_rows_from_putting_a_file_back() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "build.cache", "v1\n");
        call(&shadow, "build");
        write(&fx.root, "a.txt", "a\n");
        let second = call(&shadow, "write a");

        let ignore = fx.base.join("global-ignore");
        fs::write(&ignore, "*.cache\n").expect("ignore");
        let global = fx.base.join("gitconfig");
        fs::write(
            &global,
            format!("[core]\n\texcludesFile = {}\n", ignore.display()),
        )
        .expect("config");
        write(&fx.root, "build.cache", "v2\n");
        let shadow = fx
            .try_open_with_global(&fx.root, 100, &global)
            .expect("opens")
            .expect("a checkout");
        shadow.undo(&second).expect("undoes");

        assert_eq!(read(&fx.root, "build.cache"), "v2\n");
    }

    #[test]
    fn a_gitignore_negation_beats_a_pattern_for_both_capture_and_restore() {
        let fx = Fixture::new();
        write(&fx.root, ".gitignore", "!keep.db\n");
        let shadow = fx.open_settings(&excluding(&["*.db"]));
        shadow
            .snapshot(Kind::Start, "start", None, None)
            .expect("snapshots");
        write(&fx.root, "keep.db", "v1\n");
        call(&shadow, "write db");
        write(&fx.root, "keep.db", "v2\n");
        let second = call(&shadow, "change db");

        shadow.undo(&second).expect("undoes");

        assert_eq!(read(&fx.root, "keep.db"), "v1\n");
    }

    #[test]
    fn a_gitignore_rule_the_undone_change_added_does_not_keep_the_file_from_returning() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "config.txt", "v1\n");
        call(&shadow, "add config");
        write(&fx.root, ".gitignore", "config.txt\n");
        write(&fx.root, "config.txt", "v2\n");
        let second = call(&shadow, "ignore and change it");

        shadow.undo(&second).expect("undoes");

        assert_eq!(read(&fx.root, "config.txt"), "v1\n");
        assert!(!fx.root.join(".gitignore").exists());
    }

    #[test]
    fn an_opener_with_no_settings_uses_what_was_last_recorded() {
        let fx = Fixture::new();
        fx.open_settings(&excluding(&["a*"]));
        let shadow = fx.open_settings(&Settings {
            max_history: 2,
            ..excluding(&["*.db", "b \"quoted\"\\x"])
        });
        drop(shadow);

        let shadow = fx.open_recorded();
        assert_eq!(shadow.max_history, 2);
        shadow
            .snapshot(Kind::Start, "start", None, None)
            .expect("snapshots");
        write(&fx.root, "app.db", "x\n");
        write(&fx.root, "apple", "x\n");
        let row = call(&shadow, "make");
        assert_eq!(
            fx.paths_in(&row.after),
            ["README", "apple"],
            "the earlier patterns were replaced, not added to"
        );
    }

    #[test]
    fn an_opener_that_finds_no_record_uses_the_defaults() {
        let fx = Fixture::new();
        let shadow = fx.open_recorded();
        assert_eq!(shadow.max_history, Settings::default().max_history);
    }

    #[test]
    fn a_linked_worktree_keeps_its_git_file_through_an_undo() {
        let fx = Fixture::new();
        let linked = fx.base.join("linked");
        run(
            &fx.root,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "other",
                linked.to_str().expect("utf8"),
            ],
        );
        let linked = fs::canonicalize(&linked).expect("canonical");
        let pointer = fs::read(linked.join(".git")).expect("git file");
        let shadow = fx
            .try_open(&linked, 100)
            .expect("opens")
            .expect("a checkout");
        shadow
            .snapshot(Kind::Start, "start", None, None)
            .expect("snapshots");
        write(&linked, "a.txt", "a\n");
        write(&linked, "README", "changed\n");
        let row = call(&shadow, "edit");

        shadow.undo(&row).expect("undoes");

        assert!(!linked.join("a.txt").exists());
        assert_eq!(read(&linked, "README"), "hello\n");
        assert_eq!(fs::read(linked.join(".git")).expect("git file"), pointer);
        assert_eq!(run(&linked, &["status", "--porcelain"]), "");
    }

    #[test]
    fn a_row_naming_a_ref_instead_of_a_commit_id_is_refused() {
        let fx = Fixture::new();
        let shadow = started(&fx, 100);
        write(&fx.root, "README", "changed\n");
        let mut row = call(&shadow, "edit");
        row.before = "refs/servo/head".to_owned();
        let refusal = shadow.undo(&row).expect_err("not a commit id");
        assert!(refusal.problem.contains("nothing was changed"), "{refusal}");
        assert_eq!(read(&fx.root, "README"), "changed\n");
    }
}
