//! Canonical host-owned paths and basenames shared by core and plugins.
//!
//! The sandbox protects and denies the same names the host writes, so they live
//! here rather than being spelled again in each crate.

/// Project configuration file at a repository root and its ancestors.
pub const PROJECT_FILE: &str = ".servo.json";
/// Project trust store in the servo home.
pub const TRUST_FILE: &str = "trust.json";
/// User configuration file in the servo home.
pub const CONFIG_FILE: &str = "config.json";
/// User keybind file in the servo home.
pub const KEYBINDS_FILE: &str = "keybinds.json";
/// User secret store in the servo home.
pub const SECRETS_FILE: &str = "secrets.json";
/// User provider credentials in the servo home.
pub const CREDENTIALS_FILE: &str = "credentials.json";

/// Default directory name for the servo home under the user's home.
pub const SERVO_HOME_DIR: &str = ".servo";
/// User themes under the servo home.
pub const THEMES_DIR: &str = "themes";
/// Session state under the servo home.
pub const SESSIONS_DIR: &str = "sessions";
/// Command history under the servo home.
pub const HISTORY_DIR: &str = "history";
/// Logs under the servo home.
pub const LOGS_DIR: &str = "logs";
/// Host-wide sandbox network denial audit log under [`LOGS_DIR`].
pub const NETWORK_DENIALS_FILE: &str = "network-denials.jsonl";
/// Caches under the servo home.
pub const CACHE_DIR: &str = "cache";
/// Runtime sockets under the servo home.
pub const RUN_DIR: &str = "run";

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

/// Session index file.
pub const META_FILE: &str = "meta.json";
/// Session event log.
pub const EVENTS_FILE: &str = "events.jsonl";
/// Session writer lock.
pub const LOCK_FILE: &str = "lock";
/// Dropped-log accounting sidecar.
pub const DROPPED_FILE: &str = "dropped";
/// Pending reap accounting sidecar.
pub const REAPED_FILE: &str = "reaped";

/// Host-owned entries under the servo home that are protected from sandboxed
/// reads and writes. The whole servo home is write-denied; this list is the
/// never-grant and read-protection set shared by core and plugins.
pub const SERVO_HOME_PROTECTED: &[&str] = &[
    CONFIG_FILE,
    KEYBINDS_FILE,
    SECRETS_FILE,
    CREDENTIALS_FILE,
    TRUST_FILE,
    SESSIONS_DIR,
    HISTORY_DIR,
    LOGS_DIR,
    RUN_DIR,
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
    LOCK_FILE,
    DROPPED_FILE,
    "dropped.tmp",
    REAPED_FILE,
    "reaped.tmp",
];

/// Relative paths under the user's home that hold credentials or shell history
/// and are refused to sandboxed reads by default.
///
/// A user who needs a tool to read one of these can remove it from
/// `sandbox.read_deny`; the core protections (`.ssh`, `.gnupg`, keychains, and
/// servo's own state) are enforced separately and cannot be removed.
pub const DEFAULT_READ_DENY: &[&str] = &[
    "~/.aws",
    "~/.azure",
    "~/.boto",
    "~/.cargo/credentials",
    "~/.cargo/credentials.toml",
    "~/.config/doctl",
    "~/.config/gcloud",
    "~/.config/gh",
    "~/.config/heroku",
    "~/.config/hub",
    "~/.config/op",
    "~/.config/pip/pip.conf",
    "~/.docker/config.json",
    "~/.git-credentials",
    "~/.kube",
    "~/.my.cnf",
    "~/.netrc",
    "~/.npmrc",
    "~/.pgpass",
    "~/.pypirc",
    "~/.s3cfg",
    "~/.bash_history",
    "~/.zsh_history",
    "~/.sh_history",
    "~/.local/share/fish/fish_history",
];

/// Path of the host-wide sandbox network denial audit log under `servo_home`.
#[must_use]
pub fn network_denials_path(servo_home: &std::path::Path) -> std::path::PathBuf {
    servo_home.join(LOGS_DIR).join(NETWORK_DENIALS_FILE)
}

/// `path` with every link in the part of it that exists followed.
///
/// The rest is kept as it is, so a file that is not there yet still gets the path
/// it will have. A relative path is taken from the process's directory.
#[must_use]
pub fn resolve_links(path: &std::path::Path) -> std::path::PathBuf {
    let mut existing = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut missing = Vec::new();
    loop {
        if let Ok(mut resolved) = std::fs::canonicalize(&existing) {
            resolved.extend(missing.iter().rev());
            return resolved;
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
