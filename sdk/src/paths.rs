//! Canonical host-owned paths and basenames shared by core and plugins.
//!
//! The sandbox protects and denies the same names the host writes, so they live
//! here rather than being spelled again in each crate.

use std::io;
use std::path::PathBuf;

/// Where the program that runs is, or the one that took its place while it ran.
///
/// # Errors
///
/// The system does not say.
pub fn this_program() -> io::Result<PathBuf> {
    std::env::current_exe().map(without_mark)
}

/// `program` without what Linux says of one that was replaced or removed while it runs.
fn without_mark(program: PathBuf) -> PathBuf {
    let marked = program.to_str();
    let gone = marked.and_then(|path| path.strip_suffix(" (deleted)"));
    gone.map(PathBuf::from).unwrap_or(program)
}

/// Project configuration file at a repository root and its ancestors.
pub const PROJECT_FILE: &str = ".servo.json";
/// Where a project has settings for the Zed editor, which can name MCP servers to start.
pub const EDITOR_SETTINGS_FILE: &str = ".zed/settings.json";
/// The MCP servers that Claude Code keeps at a project's root, which Servo reads too.
pub const PROJECT_MCP_FILE: &str = ".mcp.json";
/// The MCP servers that Cursor keeps for a project, which Servo reads too. No command in the
/// sandbox writes it. It is not among [`PROJECT_FILES`], beside which nothing is made either,
/// because its folder has rules and commands as well.
pub const CURSOR_MCP_FILE: &str = ".cursor/mcp.json";
/// The files of a project that can name programs Servo starts outside the sandbox, by
/// themselves or through an editor, so no command in it writes them, wherever they are.
pub const PROJECT_FILES: [&str; 3] = [PROJECT_FILE, PROJECT_MCP_FILE, EDITOR_SETTINGS_FILE];
/// Project trust store in the servo home.
pub const TRUST_FILE: &str = "trust.json";
/// Where a start last found the trust files of each project, in the servo home.
pub const TRUST_FILES_FILE: &str = "trust-files.json";
/// What the owner calls their projects.
pub const WORKSPACES_FILE: &str = "workspaces.json";
/// User configuration file in the servo home.
pub const CONFIG_FILE: &str = "config.json";
/// User configuration that tools share, under the user's home: the lowest layer, which
/// Servo reads and never writes.
pub const SHARED_CONFIG_FILE: &str = ".agents/servo.json";
/// User keybind file in the servo home.
pub const KEYBINDS_FILE: &str = "keybinds.json";
/// User secret store in the servo home.
pub const SECRETS_FILE: &str = "secrets.json";
/// User provider credentials in the servo home.
pub const CREDENTIALS_FILE: &str = "credentials.json";
/// Project grants the owner gave from a question, in the servo home.
pub const GRANTS_FILE: &str = "grants.json";

/// What `servo import` brought from other tools, in the servo home.
pub const IMPORTS_FILE: &str = "imports.json";

/// Default directory name for the servo home under the user's home.
pub const SERVO_HOME_DIR: &str = ".servo";
/// User themes under the servo home.
pub const THEMES_DIR: &str = "themes";
/// The folders of chats, each named after its session, under the servo home.
pub const CHATS_DIR: &str = "app/chats";
/// Where worktrees go under the servo home when `worktree.root` is unset.
pub const WORKTREES_DIR: &str = "worktrees";
/// Session state under the servo home.
pub const SESSIONS_DIR: &str = "sessions";
/// Where a session's directory is moved before its files are removed, beside
/// [`SESSIONS_DIR`] so nothing lists what is on its way out.
pub const DELETED_DIR: &str = "deleted";
/// Command history under the servo home.
pub const HISTORY_DIR: &str = "history";
/// What deleted sessions used, under the servo home.
pub const USAGE_DIR: &str = "usage";
/// The file of it in [`USAGE_DIR`], one line for each session.
pub const KEPT_FILE: &str = "kept.jsonl";
/// Logs under the servo home.
pub const LOGS_DIR: &str = "logs";
/// Host-wide sandbox network denial audit log under [`LOGS_DIR`].
pub const NETWORK_DENIALS_FILE: &str = "network-denials.jsonl";
/// Caches under the servo home. A plugin keeps what it makes for every session in a folder of
/// its own there, called by its id. Each folder in that one can be opened to one process of the
/// plugin, as those of its state in a session can.
pub const CACHE_DIR: &str = "cache";
/// What package managers keep of what they fetched for sandboxed commands, under the servo home.
pub const PACKAGE_CACHE_DIR: &str = "package-cache";
/// Runtime sockets under the servo home.
pub const RUN_DIR: &str = "run";
/// Automations under the servo home: their files, and what the owner approved of them.
pub const AUTOMATIONS_DIR: &str = "automations";
/// Where the checks of automations have what is their own, under the servo home.
pub const AUTOMATIONS_CHECKS: &str = "automations/checks";
/// The owner's widgets under the servo home, one folder each.
pub const WIDGETS_DIR: &str = "widgets";
/// Which widgets are on, and what each one runs from and writes, under the servo home.
pub const WIDGET_STATE_DIR: &str = "widget-state";
/// Installed Agent Plugins under the servo home, with the record of them.
pub const PACKAGES_DIR: &str = "packages";
/// What the programs of Agent Plugins write, under the servo home.
pub const PACKAGES_DATA_DIR: &str = "packages-data";
/// Locks under the servo home for what is kept somewhere else.
pub const LOCKS_DIR: &str = "locks";

/// What the name of a lock file directly in the servo home ends with.
///
/// A lock is taken on a file that is only open for reading, so whoever can read one
/// can have Servo wait for it. The sandbox therefore refuses commands every file there
/// that is named like this, all of [`LOCKS_DIR`], and every file named like this or
/// [`LOCK_FILE`] below one of [`SERVO_HOME_READABLE`]. A lock file anywhere else in the
/// servo home has to be below one of [`SERVO_HOME_PROTECTED`].
pub const LOCK_SUFFIX: &str = ".lock";

/// What Servo locks a git worktree with while its files are being written or removed. What
/// is missing from one is nobody's work, and the Linux sandbox lets no command write to its
/// entry in the repository.
pub const WORKTREE_MARK: &str = "servo is making or removing this worktree";

/// Sandbox state under a session directory.
pub const BLOBS_DIR: &str = "blobs";
/// Command outputs under a session directory.
pub const OUTPUTS_DIR: &str = "outputs";
/// Running command records under a session directory.
pub const SESSION_RUN_DIR: &str = "run";
/// Background job logs under a session directory.
pub const JOBS_DIR: &str = "jobs";
/// Hosted command shims under a session directory.
pub const BIN_DIR: &str = "bin";
/// Per-plugin state under a session directory.
pub const PLUGIN_STATE_DIR: &str = "plugins";
/// Per-session temporary directory.
pub const SESSION_TMP_DIR: &str = "tmp";
/// What the model keeps beside its work, for as long as the session.
pub const SESSION_SCRATCH_DIR: &str = "scratch";
/// The folders of the plans under a session directory, each named by its number.
pub const SESSION_PLAN_DIR: &str = "plan";
/// The folders of a session that its commands can write.
pub const SESSION_WRITABLE_DIRS: &[&str] =
    &[SESSION_TMP_DIR, SESSION_SCRATCH_DIR, SESSION_PLAN_DIR];

/// What the browser of the Mac app keeps, such as sign-ins.
pub const BROWSER_DIR: &str = "browser";
/// Who is signed in to the web interface.
pub const WEB_DIR: &str = "web";
/// The ports that the web interface was at, in [`WEB_DIR`].
pub const WEB_PORTS_FILE: &str = "ports.json";

/// Session index file.
pub const META_FILE: &str = "meta.json";
/// Session event log.
pub const EVENTS_FILE: &str = "events.jsonl";
/// What a session used, saved beside its log so a report need not read the whole log.
pub const SESSION_USAGE_FILE: &str = "usage.json";
/// Session writer lock.
pub const LOCK_FILE: &str = "lock";
/// Held while a session runs a turn, and by whoever changes its files from outside.
pub const TURN_LOCK_FILE: &str = "turn.lock";
/// Dropped-log accounting sidecar.
pub const DROPPED_FILE: &str = "dropped";
/// Pending reap accounting sidecar.
pub const REAPED_FILE: &str = "reaped";
/// Marks a session of a run that is not saved, and names the run's top session.
pub const UNSAVED_FILE: &str = "unsaved";
/// How the last work in a session ended, when no surface showed the session.
pub const ENDED_FILE: &str = "ended.json";
/// When the owner last saw a session.
pub const SEEN_FILE: &str = "seen";

/// What was trimmed from a session, and whether the person keeps it.
pub const STORAGE_FILE: &str = "storage.json";

/// Entries under the servo home that a sandboxed command can neither read nor write: they hold
/// secrets, reach a running session, or belong to another program. The whole servo home is
/// write-denied; escalation never grants any of these.
pub const SERVO_HOME_PROTECTED: &[&str] = &[
    SECRETS_FILE,
    CREDENTIALS_FILE,
    DELETED_DIR,
    RUN_DIR,
    LOCKS_DIR,
    "automations/state.json",
    "automations/log",
    AUTOMATIONS_CHECKS,
    WIDGET_STATE_DIR,
    PACKAGES_DATA_DIR,
    BROWSER_DIR,
    WEB_DIR,
];

/// Entries under the servo home that a sandboxed command can read and never write, whatever it
/// is granted, because Servo acts on them outside the sandbox. A lock file in one stays closed
/// for reading too (see [`LOCK_SUFFIX`]).
pub const SERVO_HOME_READABLE: &[&str] = &[
    CONFIG_FILE,
    KEYBINDS_FILE,
    TRUST_FILE,
    TRUST_FILES_FILE,
    GRANTS_FILE,
    WORKSPACES_FILE,
    IMPORTS_FILE,
    SESSIONS_DIR,
    USAGE_DIR,
    HISTORY_DIR,
    LOGS_DIR,
    AUTOMATIONS_DIR,
    WIDGETS_DIR,
    PLUGIN_STATE_DIR,
];

/// Host-owned directories inside a session directory that a sandboxed command
/// must never write. Everything under the session directory is denied by the
/// whole servo-home write rule; the list is what escalation must never grant.
pub const SESSION_STATE_DIRS: &[&str] = &[
    BLOBS_DIR,
    OUTPUTS_DIR,
    SESSION_RUN_DIR,
    JOBS_DIR,
    BIN_DIR,
    PLUGIN_STATE_DIR,
];

/// Host-owned files inside a session directory, including the temporary copies
/// the host renames into place.
pub const SESSION_STATE_FILES: &[&str] = &[
    META_FILE,
    "meta.json.tmp",
    EVENTS_FILE,
    "events.jsonl.tmp",
    SESSION_USAGE_FILE,
    "usage.json.tmp",
    LOCK_FILE,
    TURN_LOCK_FILE,
    DROPPED_FILE,
    "dropped.tmp",
    REAPED_FILE,
    "reaped.tmp",
    UNSAVED_FILE,
    ENDED_FILE,
    SEEN_FILE,
    STORAGE_FILE,
];

/// Relative paths under the user's home that hold credentials, the history of a
/// shell or a prompt, or what a browser keeps of its owner. They are refused to sandboxed
/// reads by default.
///
/// Left out are files that a build fails without when it can see them and not read them, as
/// `~/.yarnrc.yml`, `~/.m2/settings.xml` and `~/.gradle/gradle.properties` are.
///
/// A user who needs a tool to read one of these can remove it from
/// `sandbox.read_deny`; the core protections (`.ssh`, `.gnupg`, keychains, and
/// servo's own state) are enforced separately and cannot be removed.
pub const DEFAULT_READ_DENY: &[&str] = &[
    "~/.aws",
    "~/.azure",
    "~/.boto",
    "~/.cache/huggingface/token",
    "~/.cargo/credentials",
    "~/.cargo/credentials.toml",
    "~/.claude.json",
    "~/.claude/.credentials.json",
    "~/.codex/auth.json",
    "~/.codex/config.toml",
    "~/.config/containers/auth.json",
    "~/.config/doctl",
    "~/.config/gcloud",
    "~/.config/gh",
    "~/.config/git/credentials",
    "~/.config/github-copilot",
    "~/.config/glab-cli",
    "~/.config/heroku",
    "~/.config/hub",
    "~/.config/op",
    "~/.config/opencode/opencode.json",
    "~/.config/opencode/opencode.jsonc",
    "~/.config/pip/pip.conf",
    "~/.config/rclone",
    "~/.config/sops",
    "~/.config/stripe",
    "~/.copilot/mcp-config.json",
    "~/.cursor/mcp.json",
    "~/.databrickscfg",
    "~/.docker/config.json",
    "~/.fly/config.yml",
    "~/.gem/credentials",
    "~/.gemini/oauth_creds.json",
    "~/.git-credentials",
    "~/.kaggle",
    "~/.kube",
    "~/.local/share/opencode/auth.json",
    "~/.my.cnf",
    "~/.netrc",
    "~/.npmrc",
    "~/.pgpass",
    "~/.pi/agent/mcp.json",
    "~/.pypirc",
    "~/.s3cfg",
    "~/.terraform.d/credentials.tfrc.json",
    "~/.vault-token",
    "~/.bash_history",
    "~/.zsh_history",
    "~/.zsh_sessions",
    "~/.sh_history",
    "~/.local/share/fish/fish_history",
    "~/.irb_history",
    "~/.mysql_history",
    "~/.node_repl_history",
    "~/.psql_history",
    "~/.python_history",
    "~/.rediscli_history",
    "~/.sqlite_history",
    "~/Library/Application Support/Arc",
    "~/Library/Application Support/BraveSoftware",
    "~/Library/Application Support/Chromium",
    "~/Library/Application Support/Firefox",
    "~/Library/Application Support/Google/Chrome",
    "~/Library/Application Support/Google/Chrome Beta",
    "~/Library/Application Support/Google/Chrome Canary",
    "~/Library/Application Support/Google/Chrome Dev",
    "~/Library/Application Support/Microsoft Edge",
    "~/Library/Application Support/Vivaldi",
    "~/Library/Application Support/com.operasoftware.Opera",
    "~/Library/Cookies",
    "~/Library/Safari",
];

/// Relative paths under the user's home that hold keys. The sandbox always refuses them,
/// whether or not they exist, and no configuration removes one.
pub const HOME_PROTECTED: &[&str] = &[SSH_DIR, ".gnupg", "Library/Keychains"];

/// Where `ssh` keeps its keys, under the user's home.
pub const SSH_DIR: &str = ".ssh";

/// What is in [`SSH_DIR`] that is no key, and that a sandboxed command can read. So are the
/// public keys, `*.pub`.
pub const SSH_READABLE: &[&str] = &["config", "known_hosts"];

/// Relative paths under the user's home that say what the system or Servo starts for them,
/// outside of any sandbox. The sandbox lets nothing write there, whatever else it is given.
pub const HOME_WRITE_PROTECTED: &[&str] = &["Library/LaunchAgents", SHARED_CONFIG_FILE];

/// The paths that a file a person attaches in a terminal may not be read from: what the
/// sandbox always protects or lets a command only read, since an attached file is sent as it
/// is, then `read_deny`, which is resolved already.
///
/// They hold whether or not a sandbox runs. A path is given as it is spelled, so whoever
/// checks a file against one compares what the two are, not their names.
#[must_use]
pub fn attachment_read_denied(
    home: Option<&std::path::Path>,
    servo_home: Option<&std::path::Path>,
    user_config: Option<&std::path::Path>,
    read_deny: &[std::path::PathBuf],
) -> Vec<std::path::PathBuf> {
    // The names of the stored secrets stay in the default home when `SERVO_HOME` names
    // another.
    let default_home = home.map(|home| home.join(SERVO_HOME_DIR));
    let homes = [servo_home, default_home.as_deref()];
    let mut denied: Vec<std::path::PathBuf> = home
        .iter()
        .flat_map(|home| {
            let names = HOME_PROTECTED.iter().chain([&SHARED_CONFIG_FILE]);
            names.map(|name| home.join(name))
        })
        .chain(homes.iter().flatten().flat_map(|home| {
            let names = SERVO_HOME_PROTECTED.iter().chain(SERVO_HOME_READABLE);
            names.map(|name| home.join(name))
        }))
        .chain(user_config.map(std::path::Path::to_path_buf))
        .chain(read_deny.iter().cloned())
        .collect();
    let mut seen = std::collections::HashSet::new();
    denied.retain(|path| seen.insert(path.clone()));
    denied
}

/// Path of the host-wide sandbox network denial audit log under `servo_home`.
#[must_use]
pub fn network_denials_path(servo_home: &std::path::Path) -> std::path::PathBuf {
    servo_home.join(LOGS_DIR).join(NETWORK_DENIALS_FILE)
}

/// The lock file for `path` that is beside it.
#[must_use]
pub fn lock_beside(path: &std::path::Path) -> std::path::PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(LOCK_SUFFIX);
    path.with_file_name(name)
}

/// `path` with every link in it followed.
///
/// What is not there is kept as it is, so a file that is not there yet still gets
/// the path it will have. A relative path is taken from the process's directory.
#[must_use]
pub fn resolve_links(path: &std::path::Path) -> std::path::PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| follow_links(path).0)
}

/// Where `path` leads, as [`resolve_links`] says it, and every link on the way
/// there. A link that leads to nothing yet is followed all the same, since what is
/// put there later is what the path will name.
#[must_use]
pub fn follow_links(path: &std::path::Path) -> (std::path::PathBuf, Vec<std::path::PathBuf>) {
    use std::path::{Component, PathBuf};

    /// As many as the kernel follows in one path.
    const MOST: usize = 32;

    let mut rest = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut reached = PathBuf::new();
    let mut links = Vec::new();
    loop {
        let mut parts = rest.components();
        let Some(part) = parts.next() else { break };
        let after = parts.as_path().to_path_buf();
        rest = match part {
            Component::CurDir => after,
            Component::ParentDir => {
                reached.pop();
                after
            }
            part => match std::fs::read_link(reached.join(part)) {
                Ok(target) if links.len() < MOST => {
                    links.push(as_stored(&reached).join(part));
                    target.join(after)
                }
                _ => {
                    reached.push(part);
                    after
                }
            },
        };
    }
    (as_stored(&reached), links)
}

/// `path`, which holds no link, with the part of it that exists spelled as the
/// disk has it.
fn as_stored(path: &std::path::Path) -> std::path::PathBuf {
    let mut existing = path.to_path_buf();
    let mut missing = Vec::new();
    loop {
        if let Ok(mut stored) = std::fs::canonicalize(&existing) {
            stored.extend(missing.iter().rev());
            return stored;
        }
        let Some(name) = existing.file_name().map(std::ffi::OsStr::to_os_string) else {
            return path.to_path_buf();
        };
        missing.push(name);
        existing.pop();
    }
}

/// The default `sandbox.read_deny` entries, as configuration strings.
#[must_use]
pub fn default_read_deny() -> Vec<String> {
    DEFAULT_READ_DENY
        .iter()
        .map(|path| (*path).to_owned())
        .collect()
}

/// Resolve configured `sandbox.read_deny` entries against `home`.
///
/// `~/` entries are skipped when there is no home; relative entries are kept
/// as-is only for callers that already resolved them, so configuration rejects
/// them before this is reached.
#[must_use]
pub fn resolve_read_deny(
    home: Option<&std::path::Path>,
    entries: &[String],
) -> Vec<std::path::PathBuf> {
    use std::path::PathBuf;
    entries
        .iter()
        .filter_map(|entry| {
            if let Some(rest) = entry.strip_prefix("~/") {
                let home = home?;
                let relative = rest.trim_start_matches('/');
                if relative.is_empty() {
                    Some(home.to_path_buf())
                } else {
                    Some(home.join(relative))
                }
            } else if entry == "~" {
                home.map(std::path::Path::to_path_buf)
            } else {
                Some(PathBuf::from(entry))
            }
        })
        .collect()
}

#[cfg(all(test, unix))]
mod tests;
