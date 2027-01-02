//! Which paths one session may write, may never write, and may not read.

use std::path::{Component, Path, PathBuf};

use crate::ahead::Followed;
use crate::caches::Caches;
use crate::passages::Passages;
use servo_agent_plugin_sdk::{
    AUTOMATIONS_CHECKS, BIN_DIR, CACHE_DIR, CHATS_DIR, CONFIG_FILE, CURSOR_MCP_FILE, Error,
    ExecutorContext, GIT_STEERS, HOME_PROTECTED, HOME_WRITE_PROTECTED, LOCK_FILE, LOCK_SUFFIX,
    OUTPUTS_DIR, PLUGIN_STATE_DIR, PROJECT_FILES, ReadScope, Result, SERVO_HOME_DIR,
    SERVO_HOME_PROTECTED, SERVO_HOME_READABLE, SESSION_STATE_DIRS, SESSION_STATE_FILES,
    SESSION_TMP_DIR, SESSION_WRITABLE_DIRS, SESSIONS_DIR, SSH_DIR, SSH_READABLE, TURN_LOCK_FILE,
    WIDGET_STATE_DIR, WORKTREES_DIR, follow_links, lock_beside,
};

/// The paths one session's profiles name, resolved from its context.
#[derive(Debug)]
pub(crate) struct Layout {
    pub(crate) writable: Vec<PathBuf>,
    pub(crate) scratch: Vec<PathBuf>,
    pub(crate) protected: Vec<PathBuf>,
    /// What Servo keeps of its own that a command can read and never write.
    pub(crate) readable: Vec<PathBuf>,
    /// Patterns for the lock files in `readable`, which no command may read.
    pub(crate) readable_locks: Vec<String>,
    /// The folder of `ssh`, unless the owner closed all of it.
    pub(crate) ssh: Option<PathBuf>,
    /// The sockets outside that commands can connect to.
    pub(crate) passages: Passages,
    /// The project that is only read, where the shell of macOS still has to make a file for each
    /// here-document.
    pub(crate) here_documents: Option<PathBuf>,
    /// What package managers can write.
    pub(crate) caches: Caches,
    pub(crate) read_deny: Vec<PathBuf>,
    pub(crate) own_session: Option<PathBuf>,
    /// Where plugins keep what they make for every session.
    pub(crate) plugin_caches: Option<PathBuf>,
    /// Where the workspace leads, when a link someone made is on the way to it.
    /// No executor is created then.
    pub(crate) redirected: Option<PathBuf>,
    /// The workspace, when a deny in `write_denied` that holds it must stop short of it.
    pub(crate) own_folder: Option<PathBuf>,
    /// The folders of a read-only project that can be written all the same.
    pub(crate) opened: Vec<PathBuf>,
    pub(crate) write_denied: Vec<PathBuf>,
    pub(crate) write_denied_entries: Vec<PathBuf>,
    pub(crate) write_denied_patterns: Vec<String>,
    /// Patterns for Servo's lock files, which no command may read or write.
    pub(crate) locks: Vec<String>,
    /// All that can be read, when that is not everything.
    pub(crate) only: Option<Only>,
}

/// The places that a command can read when it can read no others.
#[derive(Debug, Default)]
pub(crate) struct Only {
    /// Each with what is below it, and with no link on the way.
    pub(crate) paths: Vec<PathBuf>,
    /// The links that lead to them.
    pub(crate) links: Vec<PathBuf>,
    /// What of the session's own folder can be read.
    pub(crate) of_session: Vec<PathBuf>,
    /// Whether commands work in the workspace and call the commands of the session, and do not
    /// only write their temporary files.
    pub(crate) in_workspace: bool,
}

impl Only {
    /// What `context` lets commands read, when that is a list.
    fn of(
        context: &ExecutorContext,
        (workspace, session, servo_home): (&PathBuf, Option<&PathBuf>, Option<&PathBuf>),
        writable: &[PathBuf],
    ) -> Option<Self> {
        match &context.reads {
            ReadScope::Only(reads) => {
                let mut only = Self::new(reads);
                only.of_session.extend(session.cloned());
                Some(only)
            }
            ReadScope::Workspace(reads) => {
                let work = [workspace.clone()];
                let mut only = Self::new(reads.iter().chain(&work).chain(writable));
                let shown = [OUTPUTS_DIR, BIN_DIR];
                only.of_session.extend(
                    session
                        .iter()
                        .flat_map(|dir| shown.map(|name| dir.join(name))),
                );
                // One that is in the Servo home is closed with that, and only a writable one is
                // opened again as such.
                let in_home = servo_home.and_then(|home| own_folder(workspace, home));
                only.of_session
                    .extend(in_home.filter(|_| context.read_only));
                only.in_workspace = true;
                Some(only)
            }
            _ => None,
        }
    }

    fn new<'a>(reads: impl IntoIterator<Item = &'a PathBuf>) -> Self {
        let mut only = Self::default();
        for path in reads {
            let (path, links) = follow_links(path);
            only.paths.push(path);
            only.links.extend(links);
        }
        only.paths.sort();
        only.paths.dedup();
        only.links.sort();
        only.links.dedup();
        only
    }
}

/// Resolve symlinks in the longest existing prefix, then append any missing
/// components lexically so an absent protected path is still enforced.
pub(crate) fn normalized(path: &Path) -> PathBuf {
    if let Ok(path) = std::fs::canonicalize(path) {
        return path;
    }
    let mut cursor = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut suffix = Vec::new();
    while !cursor.exists() {
        let Some(name) = cursor.file_name().map(std::ffi::OsStr::to_os_string) else {
            break;
        };
        suffix.push(name);
        if !cursor.pop() {
            break;
        }
    }
    let mut resolved = std::fs::canonicalize(&cursor).unwrap_or(cursor);
    for part in suffix.into_iter().rev() {
        resolved.push(part);
    }
    resolved
}

/// Whether `path` is a shared system temporary directory or below one, which
/// sandboxed commands must never be allowed to write in.
pub(crate) fn is_shared_temp(path: &Path) -> bool {
    let path = normalized(path);
    let system = normalized(&std::env::temp_dir());
    path.starts_with("/tmp") || path.starts_with("/private/tmp") || path.starts_with(&system)
}

/// Whether two paths name the same place or one contains the other.
fn overlaps(a: &Path, b: &Path) -> bool {
    a == b || a.starts_with(b) || b.starts_with(a)
}

fn git_write_roots(workspace: &Path) -> Vec<PathBuf> {
    let dot_git = workspace.join(".git");
    let mut gitdirs = Vec::new();
    if dot_git.is_dir() {
        gitdirs.push(dot_git);
    } else if dot_git.is_file() {
        let text = std::fs::read_to_string(&dot_git).unwrap_or_default();
        if let Some(rest) = text.strip_prefix("gitdir:") {
            let path = PathBuf::from(rest.trim());
            let path = if path.is_absolute() {
                path
            } else {
                workspace.join(path)
            };
            gitdirs.push(path);
        }
    }
    let mut dirs = Vec::new();
    for gitdir in gitdirs {
        let gitdir = normalized(&gitdir);
        let mut common = gitdir.clone();
        if let Ok(text) = std::fs::read_to_string(gitdir.join("commondir")) {
            let path = PathBuf::from(text.trim());
            common = normalized(&if path.is_absolute() {
                path
            } else {
                gitdir.join(path)
            });
        }
        if !dirs.contains(&common) {
            dirs.push(common);
        }
        if !dirs.contains(&gitdir) {
            dirs.push(gitdir);
        }
    }
    dirs
}

/// Where a commit from a linked worktree writes, outside the worktree itself:
/// its own git directory, and the parts of the repository's that hold history.
/// The rest of that directory belongs to the other checkouts.
///
/// A `.git` file is only a claim about where those are. It is followed when the
/// repository points back at this workspace, which a workspace cannot arrange
/// without already being able to write there.
fn linked_worktree_writes(workspace: &Path) -> Vec<PathBuf> {
    let pointer = workspace.join(".git");
    let roots = git_write_roots(workspace);
    let [common, gitdir] = roots.as_slice() else {
        return Vec::new();
    };
    let points_back = std::fs::read_to_string(gitdir.join("gitdir")).is_ok_and(|text| {
        let path = PathBuf::from(text.trim());
        let path = if path.is_absolute() {
            path
        } else {
            gitdir.join(path)
        };
        normalized(&path) == normalized(&pointer)
    });
    // A link would lend this workspace another checkout's own pointer back.
    let is_plain_file =
        std::fs::symlink_metadata(&pointer).is_ok_and(|metadata| metadata.file_type().is_file());
    if !is_plain_file
        || gitdir.parent() != Some(common.join("worktrees").as_path())
        || !common.join("HEAD").is_file()
        || !points_back
    {
        return Vec::new();
    }
    let mut writes: Vec<PathBuf> = [
        "objects",
        "refs",
        "logs",
        "packed-refs",
        "packed-refs.lock",
        "packed-refs.new",
    ]
    .map(|name| common.join(name))
    .to_vec();
    writes.push(gitdir.clone());
    writes
}

fn git_write_denied(workspace: &Path) -> Vec<PathBuf> {
    let mut denied = Vec::new();
    for dir in git_write_roots(workspace) {
        denied.push(dir.join("config"));
        denied.push(dir.join("config.worktree"));
        denied.push(dir.join("hooks"));
        denied.push(dir.join("commondir"));
        // A linked worktree's pointer back at its checkout.
        if dir.join("commondir").is_file() {
            denied.push(dir.join("gitdir"));
            // git reads it to list worktrees, and fails on some of what can be there.
            denied.push(dir.join("locked"));
        }
    }
    denied
}

/// `recorded` with the system's own links followed: the ones in `/`, such as
/// `/tmp` and `/var`. No command can make or change those, so a workspace that
/// resolves anywhere else goes through a link someone made.
///
/// The host records a session's directory resolved, so such a link came later.
/// The pin on a workspace binds only that session's commands: one rooted higher
/// up can put a link where a subdirectory session started.
fn past_system_links(recorded: &Path) -> PathBuf {
    let recorded = std::path::absolute(recorded).unwrap_or_else(|_| recorded.to_path_buf());
    let mut parts = recorded.components();
    if let (Some(Component::RootDir), Some(first)) = (parts.next(), parts.next())
        && let Ok(target) = std::fs::read_link(Path::new("/").join(first))
    {
        return Path::new("/").join(target).join(parts.as_path());
    }
    recorded
}

/// The workspace, when it is in a linked worktree under the Servo home's
/// `worktrees` directory, or is the folder of a chat: the parts of the Servo home a
/// session may write besides its scratch. Without the worktree test, a session started
/// in `worktrees` itself would open every checkout there.
fn own_folder(workspace: &Path, servo_home: &Path) -> Option<PathBuf> {
    // With no link on the way to it, which could lead to the state of another session.
    let chats = normalized(servo_home).join(CHATS_DIR);
    if workspace.parent() == Some(chats.as_path()) && normalized(&chats) == chats {
        return Some(workspace.to_path_buf());
    }
    let root = normalized(&servo_home.join(WORKTREES_DIR));
    let linked = workspace
        .ancestors()
        .take_while(|dir| *dir != root && dir.starts_with(&root))
        .any(|dir| !linked_worktree_writes(dir).is_empty());
    linked.then(|| workspace.to_path_buf())
}

/// The project files in each directory Servo reads one from for a session in
/// `workspace`: every directory from the nearest repository root down to
/// `workspace`, or `workspace` alone outside a repository. This is the rule of
/// core's `project_files`, which a plugin cannot depend on; the tests of both are
/// held to the cases in `testing/project-walk/cases.rs`.
///
/// A project file can name processes Servo starts outside the sandbox, and a
/// project is trusted by its root rather than by what its files say. The files
/// need not exist: a rule for the name also stops a command creating one.
fn project_config_files(workspace: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<&Path> = workspace.ancestors().collect();
    // A linked worktree's `.git` is a file, so existence is the test.
    let kept = dirs
        .iter()
        .position(|dir| dir.join(".git").exists())
        .map_or(1, |root| root + 1);
    dirs.truncate(kept);
    dirs.into_iter()
        .flat_map(|dir| PROJECT_FILES.map(|name| dir.join(name)))
        .collect()
}

/// A pattern for a project file at any depth below `workspace`. Servo can be
/// started in any subdirectory of a trusted project and reads the file there,
/// so the walk of [`project_config_files`] is not enough. Matches the exact names
/// only, so `x.servo.json` and `.servo.json.d` stay writable.
///
/// A rule names a path, so a directory tree holding a project file can still be
/// built elsewhere and moved into the workspace; the `.git` patterns share that
/// limit.
pub(crate) fn project_file_pattern(workspace: &Path) -> Option<String> {
    let workspace = regex_escape(workspace.to_str()?.trim_end_matches('/'));
    let names = PROJECT_FILES.iter().chain([&CURSOR_MCP_FILE]);
    let names: Vec<String> = names.map(|name| any_case(&regex_escape(name))).collect();
    let names = names.join("|");
    Some(format!("^{workspace}/(.*/)?({names})$"))
}

/// A pattern for every lock file directly in `folder`, those of a later version too.
fn lock_pattern(folder: &Path) -> Option<String> {
    let folder = regex_escape(folder.to_str()?.trim_end_matches('/'));
    Some(format!("^{folder}/[^/]*{}$", regex_escape(LOCK_SUFFIX)))
}

/// A pattern for every lock file at any depth below `folder`.
fn lock_below(folder: &Path) -> Option<String> {
    let folder = regex_escape(folder.to_str()?.trim_end_matches('/'));
    Some(format!("^{folder}/(.*/)?([^/]*\\.)?{LOCK_FILE}$"))
}

/// Patterns for what is in the folder of `ssh` and is no key.
pub(crate) fn ssh_patterns(ssh: &Path) -> Option<[String; 2]> {
    let ssh = regex_escape(ssh.to_str()?.trim_end_matches('/'));
    let names = SSH_READABLE.join("|");
    Some([format!("^{ssh}/({names})$"), format!("^{ssh}/[^/]*\\.pub$")])
}

pub(crate) fn regex_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if matches!(
            character,
            '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|' | '\\'
        ) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// `pattern` for any case of its letters: on most Macs, a file can be made under one case and
/// opened under another.
pub(crate) fn any_case(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len() * 4);
    for letter in pattern.chars() {
        if letter.is_ascii_alphabetic() {
            let (upper, lower) = (letter.to_ascii_uppercase(), letter.to_ascii_lowercase());
            out.extend(['[', upper, lower, ']']);
        } else {
            out.push(letter);
        }
    }
    out
}

pub(crate) fn git_write_patterns(workspace: &Path) -> Vec<String> {
    let Some(workspace_text) = workspace.to_str() else {
        return Vec::new();
    };
    let escaped_workspace = regex_escape(workspace_text.trim_end_matches('/'));
    // Only what Servo writes here has its letters doubled: a folder that is there is always
    // checked under the name it has on the disk.
    let git = format!("(.*/)?[^/]*{}", any_case("\\.git"));
    let steering = GIT_STEERS.map(regex_escape).join("|");
    let steers = any_case(&format!("({steering})"));
    let modules = any_case("modules");
    let mut patterns = vec![
        format!("^{escaped_workspace}/{git}$"),
        format!("^{escaped_workspace}/{git}/{steers}(/.*)?$"),
        format!("^{escaped_workspace}/{git}/{modules}/(.*/)?{steers}(/.*)?$"),
    ];
    // Another worktree's configuration and pointers decide what git runs there,
    // and moving its directory would take them out from under these rules.
    let folder = any_case("worktrees");
    let pointers = any_case(&format!("({steering}|gitdir|locked)"));
    let worktrees = |dir: &str| {
        [
            format!("^{dir}/{folder}(/[^/]+)?$"),
            format!("^{dir}/{folder}/[^/]+/{pointers}(/.*)?$"),
        ]
    };
    patterns.extend(worktrees(&format!("{escaped_workspace}/{git}")));
    for dir in git_write_roots(workspace) {
        let Some(dir) = dir.to_str() else {
            continue;
        };
        let dir = regex_escape(dir.trim_end_matches('/'));
        patterns.push(format!("^{dir}/{steers}(/.*)?$"));
        patterns.push(format!("^{dir}/{modules}/(.*/)?{steers}(/.*)?$"));
        patterns.extend(worktrees(&dir));
    }
    patterns.sort();
    patterns.dedup();
    patterns
}

/// What a read-only session may not write: the checkout `workspace` is in, and what
/// it shares with the repository's other checkouts. For a linked worktree that is the
/// main checkout, or the git directory alone when the repository is bare.
///
/// A `.git` file is only a claim about where that is, but a false one closes more.
fn project_roots(workspace: &Path) -> Vec<PathBuf> {
    let checkout = workspace
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(workspace);
    let mut roots = vec![checkout.to_path_buf()];
    for dir in git_write_roots(checkout) {
        let root = match dir.parent() {
            Some(main) if dir.ends_with(".git") => main.to_path_buf(),
            _ => dir,
        };
        if !roots.iter().any(|known| root.starts_with(known)) {
            roots.push(root);
        }
    }
    roots
}

/// The folders of a read-only project that `context` leaves open, without those that a command
/// of an ordinary session could not write, or could reach something `closed` from.
fn opened(
    context: &ExecutorContext,
    workspace: &Path,
    servo_home: Option<&Path>,
    closed: [&Vec<PathBuf>; 4],
) -> Vec<PathBuf> {
    let asked = context.read_only_except.iter().flatten();
    // The Servo home is closed as a whole, but for the folder of a session that works in it.
    let is_open = servo_home.is_none_or(|home| {
        !workspace.starts_with(normalized(home)) || own_folder(workspace, home).is_some()
    });
    asked
        .filter(|_| context.read_only && is_open)
        .filter(|path| {
            *path != workspace
                && path.starts_with(workspace)
                && path.is_dir()
                // With no link on the way to it.
                && normalized(path) == **path
        })
        .filter(|path| {
            let mut closed = closed.into_iter().flatten();
            !closed.any(|closed| {
                closed.starts_with(path)
                    || path.starts_with(closed) && !workspace.starts_with(closed)
            })
        })
        .cloned()
        .collect()
}

/// `path` and every folder above it, none of which may be renamed or removed: a
/// rule names a path, so moving what holds it would take it out from under the
/// rule. A grant can make any of those folders writable.
fn push_entry_with_ancestors(entries: &mut Vec<PathBuf>, path: &Path) {
    entries.extend(
        path.ancestors()
            .filter(|entry| entry.parent().is_some())
            .map(Path::to_path_buf),
    );
}

impl Layout {
    pub(crate) fn from_context(context: &ExecutorContext) -> Self {
        Self::after(context, &Followed::take())
    }

    /// The same, with the paths that were followed before.
    fn after(context: &ExecutorContext, ahead: &Followed) -> Self {
        let servo_home = resolved_servo_home(context);
        let mut links = Vec::new();
        let mut follow = |path: &Path| {
            let (path, on_the_way) = ahead.follow(path);
            links.extend(on_the_way);
            path
        };
        let plugin_caches = servo_home
            .as_ref()
            .map(|home| follow(&home.join(CACHE_DIR)));
        let mut protected = Vec::new();
        let mut readable = Vec::new();
        let mut readable_locks = Vec::new();
        if let Some(home) = &context.home {
            for relative in HOME_PROTECTED {
                protected.push(follow(&home.join(relative)));
            }
        }
        if let Some(servo_home) = &servo_home {
            for relative in SERVO_HOME_PROTECTED {
                protected.push(follow(&servo_home.join(relative)));
            }
            for relative in SERVO_HOME_READABLE {
                let path = follow(&servo_home.join(relative));
                // The ones without an extension are folders, there or not.
                if Path::new(relative).extension().is_none() {
                    readable_locks.extend(lock_below(&path));
                }
                readable.push(path);
            }
        }
        if let Some(config) = &context.user_config {
            readable.push(follow(config));
        }
        readable.dedup();
        // The names of the stored secrets, and with them their lock, stay in the default
        // home when `SERVO_HOME` names another.
        let default_home = context.home.as_ref().map(|home| home.join(SERVO_HOME_DIR));
        let mut lock_folders: Vec<PathBuf> = servo_home
            .iter()
            .chain(&default_home)
            .map(|folder| follow(folder))
            .collect();
        lock_folders.dedup();
        // The user config can be kept elsewhere, and its lock is beside the file a write
        // replaces. That folder is not Servo's, so only this one name in it is.
        let config = servo_home.as_ref().map(|home| home.join(CONFIG_FILE));
        let mut config_locks = Vec::new();
        for config in config.iter().chain(&context.user_config) {
            let config = follow(config);
            let lock = follow(&lock_beside(&config));
            let in_a_home = lock
                .parent()
                .is_some_and(|folder| lock_folders.iter().any(|home| home == folder));
            if !in_a_home {
                config_locks.push(lock);
            }
        }
        let mut read_deny: Vec<PathBuf> =
            context.read_deny.iter().map(|path| follow(path)).collect();
        let ssh = context
            .home
            .as_ref()
            .map(|home| follow(&home.join(SSH_DIR)));
        let ssh = ssh.filter(|ssh| !read_deny.contains(ssh));
        // One of these that the owner names is closed as a whole, and not by a rule that comes
        // after what opens the session's own directory.
        let (closed, readable): (Vec<_>, Vec<_>) = readable
            .into_iter()
            .partition(|path| read_deny.contains(path));
        protected.extend(closed);
        protected.dedup();
        read_deny.retain(|path| !protected.contains(path));
        read_deny.sort();
        read_deny.dedup();
        let workspace = normalized(&context.workspace);
        // Judged on the very resolution the rules name, so a link swapped between
        // two looks cannot get past.
        let redirected =
            (workspace != past_system_links(&context.workspace)).then(|| workspace.clone());
        let own_session = context.session_dir.as_ref().map(|path| normalized(path));
        let (history, project) = if context.read_only {
            (Vec::new(), project_roots(&workspace))
        } else if matches!(context.reads, ReadScope::Workspace(_)) {
            // Whoever writes in the workspace is a stranger, who can write a repository there
            // that points anywhere.
            (Vec::new(), Vec::new())
        } else {
            (linked_worktree_writes(&workspace), Vec::new())
        };
        let mut write_denied = Vec::new();
        let mut write_denied_entries = Vec::new();
        if let Some(session) = &own_session {
            push_entry_with_ancestors(&mut write_denied_entries, session);
            // Host-owned state: `plugins/` holds per-plugin state a plugin later
            // trusts, such as the checkpoint repository `/undo` restores from, and
            // `jobs/` holds the logs background job output is read from.
            for name in SESSION_STATE_DIRS {
                let path = session.join(name);
                write_denied.push(path.clone());
                push_entry_with_ancestors(&mut write_denied_entries, &path);
            }
            for name in SESSION_STATE_FILES {
                let path = session.join(name);
                write_denied.push(path.clone());
                push_entry_with_ancestors(&mut write_denied_entries, &path);
            }
        }
        // What is read besides the workspace can be inside of it. The next session reads that
        // again, and must find the same there.
        if let ReadScope::Workspace(reads) = &context.reads {
            for read in reads {
                let (path, links) = follow_links(read);
                let within = links.into_iter().chain([path.clone()]);
                for place in within.filter(|place| place.starts_with(&workspace)) {
                    push_entry_with_ancestors(&mut write_denied_entries, &place);
                }
                if path.starts_with(&workspace) {
                    write_denied.push(path);
                }
            }
        }
        if let Some(home) = &context.home {
            for relative in HOME_WRITE_PROTECTED {
                let path = follow(&home.join(relative));
                push_entry_with_ancestors(&mut write_denied_entries, &path);
                write_denied.push(path);
            }
        }
        let kept = protected.iter().chain(&readable);
        for path in kept.chain(&lock_folders).chain(&config_locks) {
            push_entry_with_ancestors(&mut write_denied_entries, path);
        }
        // The next session follows these again, and one that led elsewhere by
        // then would leave what it leads to now without a rule.
        for link in &links {
            push_entry_with_ancestors(&mut write_denied_entries, link);
        }
        // The whole servo home holds host-owned state, including trust, keybinds,
        // session logs, and the runtime socket directory. Only the session's own
        // scratch directory and worktree are writable, and nothing under it is
        // ever granted. A read-only session writes no worktree either.
        let own_folder = servo_home
            .as_ref()
            .filter(|_| !context.read_only)
            .and_then(|home| own_folder(&workspace, home));
        if let Some(servo_home) = &servo_home {
            let servo_home = normalized(servo_home);
            write_denied.push(servo_home.clone());
            push_entry_with_ancestors(&mut write_denied_entries, &servo_home);
        }
        // By name too, since the owner may keep one elsewhere behind a link.
        for path in &readable {
            let covered = write_denied.iter().any(|denied| path.starts_with(denied));
            if !covered {
                write_denied.push(path.clone());
            }
        }
        for path in git_write_denied(&workspace) {
            if !write_denied.contains(&path) {
                write_denied.push(path.clone());
            }
            push_entry_with_ancestors(&mut write_denied_entries, &path);
        }
        let opened = opened(
            context,
            &workspace,
            servo_home.as_deref(),
            [&protected, &readable, &read_deny, &write_denied],
        );
        for path in &opened {
            push_entry_with_ancestors(&mut write_denied_entries, path);
        }
        // Denied and not only left out of the writable paths: these denies come after
        // any grant, and a grant is never offered inside one.
        for path in project {
            push_entry_with_ancestors(&mut write_denied_entries, &path);
            write_denied.push(path);
        }
        // Pinning the directories keeps the working directory from being moved
        // away and back, which would swap the file under its rule.
        for path in project_config_files(&workspace) {
            push_entry_with_ancestors(&mut write_denied_entries, &path);
        }
        // Writable in what they hold, but not to be moved or swapped for a link
        // that host git would then write through.
        for path in history.iter().filter(|path| path.is_dir()) {
            push_entry_with_ancestors(&mut write_denied_entries, path);
        }
        // The workspace keeps its place too; only what is above it is pinned.
        if let Some(parent) = workspace.parent() {
            push_entry_with_ancestors(&mut write_denied_entries, parent);
        }
        // Closed as a whole where a list says what can be read, and what is open in it is named.
        let in_workspace = matches!(context.reads, ReadScope::Workspace(_));
        let closed_home = servo_home.as_ref().filter(|_| in_workspace);
        let closed_home = closed_home.map(|home| normalized(home));
        protected.extend(closed_home.clone());
        write_denied.dedup();
        write_denied_entries.sort();
        write_denied_entries.dedup();
        let mut scratch = Vec::new();
        let sessions_root = servo_home
            .as_ref()
            .map(|home| normalized(&home.join(SESSIONS_DIR)));
        if let Some(session) = &own_session {
            // The only protected ancestor these may sit under is the
            // sessions directory in the servo home, or for the check of an automation
            // or a widget the one of those; a symlink elsewhere still cannot open another
            // protected directory.
            let closed = context.reads != ReadScope::Open;
            let own_of = |folder| {
                let home = servo_home.as_ref().filter(|_| closed)?;
                Some(normalized(&home.join(folder)))
            };
            let may_hold = [
                sessions_root,
                own_of(AUTOMATIONS_CHECKS),
                own_of(WIDGET_STATE_DIR),
                closed_home,
            ];
            // What can read only a list writes nothing but its temporary files.
            let own = match context.reads {
                ReadScope::Only(_) | ReadScope::Workspace(_) => &[SESSION_TMP_DIR],
                _ => SESSION_WRITABLE_DIRS,
            };
            for name in own {
                let expected = session.join(name);
                let candidate = normalized(&expected);
                let state_conflict = SESSION_STATE_DIRS
                    .iter()
                    .chain(SESSION_STATE_FILES)
                    .map(|name| normalized(&session.join(name)))
                    .any(|path| overlaps(&candidate, &path));
                let protected_conflict = protected.iter().any(|path| {
                    overlaps(&candidate, path) && !may_hold.contains(&Some(path.clone()))
                });
                if candidate == expected && !state_conflict && !protected_conflict {
                    scratch.push(candidate);
                }
            }
        }
        // The fallback temp directory is writable only if it is not shared
        // system temp and cannot overlap anything the profile protects.
        let temp = normalized(&context.temp_dir);
        if !is_shared_temp(&temp)
            && !overlaps(&temp, &workspace)
            && !history.iter().any(|path| overlaps(&temp, path))
            && !protected.iter().any(|path| overlaps(&temp, path))
            && !write_denied.iter().any(|path| overlaps(&temp, path))
        {
            scratch.push(temp);
        }
        scratch.sort();
        scratch.dedup();
        let mut writable = Vec::new();
        if !context.read_only {
            writable.push(workspace.clone());
        }
        writable.extend(scratch.iter().cloned());
        writable.extend(history.iter().cloned());
        writable.extend(opened.iter().cloned());
        let caches = Caches::new(context, servo_home.as_deref());
        writable.extend(caches.own.clone());
        writable.dedup();
        let only = Only::of(
            context,
            (&workspace, own_session.as_ref(), servo_home.as_ref()),
            &writable,
        );
        let here_documents = context.read_only.then(|| workspace.clone());
        let passages = Passages::new(context, &writable, &read_deny);
        let mut write_denied_patterns = git_write_patterns(&workspace);
        write_denied_patterns.extend(project_file_pattern(&workspace));
        let own_locks: Vec<PathBuf> = own_session
            .iter()
            .flat_map(|session| [LOCK_FILE, TURN_LOCK_FILE].map(|lock| session.join(lock)))
            .collect();
        let locks = lock_folders
            .iter()
            .filter_map(|folder| lock_pattern(folder))
            .chain(
                config_locks
                    .iter()
                    .chain(&own_locks)
                    .filter_map(|lock| Some(format!("^{}$", regex_escape(lock.to_str()?)))),
            )
            .collect();
        Self {
            writable,
            scratch,
            protected,
            readable,
            readable_locks,
            ssh,
            passages,
            here_documents,
            caches,
            read_deny,
            own_session,
            plugin_caches,
            redirected,
            own_folder,
            opened,
            write_denied,
            write_denied_entries,
            write_denied_patterns,
            locks,
            only,
        }
    }
}

impl Layout {
    /// Whether a grant can open `path`, which no protection does.
    #[cfg(target_os = "linux")]
    pub(crate) fn can_grant(&self, path: &Path) -> bool {
        let kept = self.protected.iter().chain(&self.write_denied);
        let mut kept = kept.chain(&self.read_deny);
        path.parent().is_some() && !kept.any(|kept| path.starts_with(kept))
    }

    /// `own`, when it is a folder inside the state folder of one of this session's plugins, or
    /// one directly in the cache of a plugin, and no link is on the way to it.
    pub(crate) fn plugin_state(&self, own: &Path) -> Result<PathBuf> {
        let state = self
            .own_session
            .as_ref()
            .and_then(|session| own.strip_prefix(session.join(PLUGIN_STATE_DIR)).ok())
            // The plugin's own folder comes first, and is never open as a whole.
            .filter(|below| below.components().count() > 1);
        let cached = self
            .plugin_caches
            .as_ref()
            .and_then(|caches| own.strip_prefix(caches).ok())
            .filter(|below| below.components().count() == 2);
        state
            .or(cached)
            .filter(|_| own.is_dir() && normalized(own) == own)
            .map(|_| own.to_path_buf())
            .ok_or_else(|| {
                Error::Invalid(format!(
                    "{} is not a folder in the state of a plugin of this session",
                    own.display()
                ))
            })
    }
}

pub(crate) fn resolved_servo_home(context: &ExecutorContext) -> Option<PathBuf> {
    context
        .servo_home
        .clone()
        .or_else(|| context.home.as_ref().map(|home| home.join(".servo")))
}

#[cfg(test)]
mod tests;
