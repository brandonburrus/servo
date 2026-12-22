//! Host-process sandbox executors, starting with macOS containment through `sandbox-exec`.
//!
//! Commands run under a generated seatbelt profile that permits writes only to
//! the workspace, the session directory, and temporary storage, denies reads of
//! protected user paths, and enforces the session network policy. The process
//! group guard and reap machinery comes from the SDK, so a confined command is
//! stopped on timeout and reconciled on resume exactly like an unconfined one.

mod denials;
mod grant;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{
    IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD as URL64};
#[cfg(unix)]
use servo_agent_sdk::ProcessExecutor;
use servo_agent_sdk::{
    AuditSink, Capabilities, Denial, Error, ExecChild, Executor, ExecutorContext, ExecutorFactory,
    ExecutorInfo, ExitStatus, Grant, HostPort, Manifest, NetworkDenial, NetworkGrant, NetworkMode,
    NetworkPolicy, PROJECT_FILE, Plugin, PluginConfig, ProcessSignal, Registry, Result,
    SERVO_HOME_PROTECTED, SESSION_STATE_DIRS, SESSION_STATE_FILES, SESSION_TMP_DIR, SESSIONS_DIR,
    SandboxPosture, SessionId, Signal, SpawnSpec, TextRedactor,
};

use crate::denials::REFUSALS_DROPPED;
use crate::denials::Watcher;
use crate::grant::{DNS_SOCKET, PROXY_DENIED, PROXY_REFUSAL, Rules, narrow_grant};

/// The manifest id.
pub const PLUGIN_ID: &str = "sandbox";
/// The `sandbox.mode` value this plugin implements.
pub const EXECUTOR_ID: &str = "macos";

const SUMMARY: &str = "macOS seatbelt: workspace, scratch, and linked history writes only";

#[cfg(target_os = "macos")]
const O_NOFOLLOW: i32 = 0x0100;
#[cfg(target_os = "linux")]
const O_NOFOLLOW: i32 = 0o400_000;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
const O_NOFOLLOW: i32 = 0x0100;

/// The base sandbox plugin, for the CLI composition root.
#[must_use]
pub fn sandbox_plugin() -> Arc<dyn Plugin> {
    Arc::new(Sandbox)
}

#[derive(Clone, Copy, Debug, Default)]
struct Sandbox;

impl Plugin for Sandbox {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Host-process sandbox executors (macOS sandbox-exec)",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.executor(Arc::new(MacosExecutorFactory));
        Ok(())
    }
}

#[derive(Debug)]
struct Layout {
    writable: Vec<PathBuf>,
    scratch: Vec<PathBuf>,
    protected: Vec<PathBuf>,
    read_deny: Vec<PathBuf>,
    own_session: Option<PathBuf>,
    write_denied: Vec<PathBuf>,
    write_denied_entries: Vec<PathBuf>,
    write_denied_patterns: Vec<String>,
}

/// Resolve symlinks in the longest existing prefix, then append any missing
/// components lexically so an absent protected path is still enforced.
fn normalized(path: &Path) -> PathBuf {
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
        }
    }
    denied
}

/// The project file in each directory Servo reads one from for a session in
/// `workspace`: every directory from the nearest repository root down to
/// `workspace`, or `workspace` alone outside a repository. This is the rule of
/// core's `project_files`, which a plugin cannot depend on.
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
    dirs.into_iter().map(|dir| dir.join(PROJECT_FILE)).collect()
}

/// A pattern for a project file at any depth below `workspace`. Servo can be
/// started in any subdirectory of a trusted project and reads the file there,
/// so the walk of [`project_config_files`] is not enough. Matches the exact name
/// only, so `x.servo.json` and `.servo.json.d` stay writable.
///
/// A rule names a path, so a directory tree holding a project file can still be
/// built elsewhere and moved into the workspace; the `.git` patterns share that
/// limit.
fn project_file_pattern(workspace: &Path) -> Option<String> {
    let workspace = regex_escape(workspace.to_str()?.trim_end_matches('/'));
    Some(format!(
        "^{workspace}/(.*/)?{}$",
        regex_escape(PROJECT_FILE)
    ))
}

fn regex_escape(value: &str) -> String {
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

fn git_write_patterns(workspace: &Path) -> Vec<String> {
    let Some(workspace_text) = workspace.to_str() else {
        return Vec::new();
    };
    let escaped_workspace = regex_escape(workspace_text.trim_end_matches('/'));
    let mut patterns = vec![
        format!("^{escaped_workspace}/(.*/)?[^/]*\\.git$"),
        format!(
            "^{escaped_workspace}/(.*/)?[^/]*\\.git/(config\\.worktree|config|hooks|commondir)(/.*)?$"
        ),
        format!(
            "^{escaped_workspace}/(.*/)?[^/]*\\.git/modules/(.*/)?(config\\.worktree|config|hooks|commondir)(/.*)?$"
        ),
    ];
    // Another worktree's configuration and pointers decide what git runs there,
    // and moving its directory would take them out from under these rules.
    let worktrees = |dir: &str| {
        [
            format!("^{dir}/worktrees(/[^/]+)?$"),
            format!(
                "^{dir}/worktrees/[^/]+/(config\\.worktree|config|hooks|commondir|gitdir)(/.*)?$"
            ),
        ]
    };
    patterns.extend(worktrees(&format!("{escaped_workspace}/(.*/)?[^/]*\\.git")));
    for dir in git_write_roots(workspace) {
        let Some(dir) = dir.to_str() else {
            continue;
        };
        let dir = regex_escape(dir.trim_end_matches('/'));
        patterns.push(format!(
            "^{dir}/(config\\.worktree|config|hooks|commondir)(/.*)?$"
        ));
        patterns.push(format!(
            "^{dir}/modules/(.*/)?(config\\.worktree|config|hooks|commondir)(/.*)?$"
        ));
        patterns.extend(worktrees(&dir));
    }
    patterns.sort();
    patterns.dedup();
    patterns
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
    fn from_context(context: &ExecutorContext) -> Self {
        let servo_home = resolved_servo_home(context);
        let mut protected = Vec::new();
        if let Some(home) = &context.home {
            for relative in [".ssh", ".gnupg", "Library/Keychains"] {
                protected.push(normalized(&home.join(relative)));
            }
        }
        if let Some(servo_home) = &servo_home {
            for relative in SERVO_HOME_PROTECTED {
                protected.push(normalized(&servo_home.join(relative)));
            }
        }
        if let Some(config) = &context.user_config {
            protected.push(normalized(config));
        }
        protected.dedup();
        let mut read_deny: Vec<PathBuf> = context
            .read_deny
            .iter()
            .map(|path| normalized(path))
            .collect();
        read_deny.retain(|path| !protected.contains(path));
        read_deny.sort();
        read_deny.dedup();
        let workspace = normalized(&context.workspace);
        let own_session = context.session_dir.as_ref().map(|path| normalized(path));
        let history = linked_worktree_writes(&workspace);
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
        for path in &protected {
            push_entry_with_ancestors(&mut write_denied_entries, path);
        }
        // The whole servo home holds host-owned state, including trust, keybinds,
        // session logs, and the runtime socket directory. Only the session's own
        // scratch directory is writable, and nothing under it is ever granted.
        if let Some(servo_home) = &servo_home {
            let servo_home = normalized(servo_home);
            write_denied.push(servo_home.clone());
            push_entry_with_ancestors(&mut write_denied_entries, &servo_home);
        }
        for path in git_write_denied(&workspace) {
            if !write_denied.contains(&path) {
                write_denied.push(path.clone());
            }
            push_entry_with_ancestors(&mut write_denied_entries, &path);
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
        write_denied.dedup();
        write_denied_entries.sort();
        write_denied_entries.dedup();
        let mut scratch = Vec::new();
        let sessions_root = servo_home
            .as_ref()
            .map(|home| normalized(&home.join(SESSIONS_DIR)));
        if let Some(session) = &own_session {
            let candidate = normalized(&session.join(SESSION_TMP_DIR));
            let expected = session.join(SESSION_TMP_DIR);
            let state_conflict = SESSION_STATE_DIRS
                .iter()
                .chain(SESSION_STATE_FILES)
                .map(|name| normalized(&session.join(name)))
                .any(|path| overlaps(&candidate, &path));
            // The only protected ancestor the scratch may sit under is the
            // sessions directory in the servo home; a symlink elsewhere still
            // cannot open another protected directory.
            let protected_conflict = protected
                .iter()
                .any(|path| overlaps(&candidate, path) && Some(path) != sessions_root.as_ref());
            if candidate == expected && !state_conflict && !protected_conflict {
                scratch.push(candidate);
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
        let mut writable = vec![workspace.clone()];
        writable.extend(scratch.iter().cloned());
        writable.extend(history.iter().cloned());
        writable.dedup();
        let mut write_denied_patterns = git_write_patterns(&workspace);
        write_denied_patterns.extend(project_file_pattern(&workspace));
        Self {
            writable,
            scratch,
            protected,
            read_deny,
            own_session,
            write_denied,
            write_denied_entries,
            write_denied_patterns,
        }
    }
}

struct MacosExecutorFactory;

impl ExecutorFactory for MacosExecutorFactory {
    fn id(&self) -> &str {
        EXECUTOR_ID
    }

    fn availability(&self) -> Result<()> {
        if !cfg!(target_os = "macos") {
            return Err(Error::Invalid(
                "the macos executor runs only on macOS".to_owned(),
            ));
        }
        if !Path::new("/usr/bin/sandbox-exec").exists() {
            return Err(Error::Invalid(
                "`/usr/bin/sandbox-exec` is not installed".to_owned(),
            ));
        }
        Ok(())
    }

    fn create(&self, context: &ExecutorContext) -> Result<Arc<dyn Executor>> {
        validate_policy(&context.policy)?;
        self.availability().map_err(|reason| {
            Error::Invalid(format!(
                "the macos executor is unavailable: {}",
                reason.message()
            ))
        })?;
        #[cfg(not(unix))]
        return Err(Error::Invalid(
            "the macos executor is unavailable: this build has no process executor".to_owned(),
        ));
        #[cfg(unix)]
        {
            let layout = Layout::from_context(context);
            let broker = if context.policy.mode == NetworkMode::Allowlist {
                let audit_path = context.audit_path.clone().or_else(|| {
                    resolved_servo_home(context)
                        .map(|home| servo_agent_sdk::network_denials_path(&home))
                });
                Some(Arc::new(Broker::start(
                    context.policy.clone(),
                    audit_path,
                    context.audit.clone(),
                    context.session_id.clone(),
                    context.redactor.clone(),
                )?))
            } else {
                None
            };
            let profile = Profile {
                writable: layout.writable,
                protected: layout.protected,
                read_deny: layout.read_deny,
                own_session: layout.own_session,
                scratch: layout.scratch,
                write_denied: layout.write_denied,
                write_denied_entries: layout.write_denied_entries,
                write_denied_patterns: layout.write_denied_patterns,
                policy: context.policy.clone(),
                broker_port: broker.as_ref().map(|broker| broker.port),
            };
            let watcher = Arc::new(watcher(context.audit.clone())?);
            Ok(Arc::new(MacosExecutor {
                inner: ProcessExecutor::new(EXECUTOR_ID, ExecutorInfo::new(true, SUMMARY)),
                profile,
                home: context.home.as_deref().map(normalized),
                broker,
                watcher,
                grants: AtomicU32::new(0),
            }))
        }
    }

    fn posture(&self, context: &ExecutorContext) -> Result<SandboxPosture> {
        validate_policy(&context.policy)?;
        self.availability().map_err(|reason| {
            Error::Invalid(format!(
                "the macos executor is unavailable: {}",
                reason.message()
            ))
        })?;
        let layout = Layout::from_context(context);
        Ok(SandboxPosture::new(
            EXECUTOR_ID.to_owned(),
            true,
            true,
            SUMMARY.to_owned(),
            None,
            layout.writable,
            layout.protected,
            context.policy.clone(),
            (context.policy.mode == NetworkMode::Allowlist)
                .then(|| "per-session loopback".to_owned()),
            true,
            0,
        ))
    }
}

/// Reject a policy the seatbelt profile or broker cannot enforce.
fn validate_policy(policy: &NetworkPolicy) -> Result<()> {
    if policy.mode == NetworkMode::Open && !policy.deny.is_empty() {
        return Err(Error::Invalid(
            "sandbox.network.deny cannot be enforced with sandbox.network.mode `open`; \
             use `allowlist` to enforce deny rules, or remove the deny rules"
                .to_owned(),
        ));
    }
    Ok(())
}

fn resolved_servo_home(context: &ExecutorContext) -> Option<PathBuf> {
    context
        .servo_home
        .clone()
        .or_else(|| context.home.as_ref().map(|home| home.join(".servo")))
}

/// The reader of this executor's refusals from the unified log.
#[cfg(unix)]
fn watcher(sink: Option<Arc<dyn AuditSink>>) -> Result<Watcher> {
    let mut bytes = [0_u8; 9];
    getrandom::fill(&mut bytes)
        .map_err(|error| Error::Process(format!("could not tag the sandbox: {error}")))?;
    let nonce = URL64.encode(bytes);
    let predicate = format!(
        // Only the kernel logs as process 0: a command can name its own
        // binary `Sandbox`, and can read the nonce from this process's arguments.
        "sender == \"Sandbox\" AND processID == 0 AND eventMessage CONTAINS \"{}\"",
        denials::tag_prefix(&nonce)
    );
    let stream = [
        "/usr/bin/log",
        "stream",
        "--style",
        "ndjson",
        "--predicate",
        &predicate,
    ]
    .map(str::to_owned)
    .to_vec();
    Ok(Watcher::new(
        nonce,
        stream,
        Box::new(emit_canary),
        Box::new(move |message| match &sink {
            Some(sink) => sink.warning(message),
            None => eprintln!("{message}"),
        }),
    ))
}

/// Cause one refusal carrying `tag`, by writing a file under a profile that
/// denies every write: this runs outside the sandbox, in a directory the sandbox
/// can plant links in.
#[cfg(unix)]
fn emit_canary(tag: &str) {
    let path = std::env::temp_dir().join(tag);
    let profile = format!(
        "(version 1)(allow default)(deny file-write* (with message {}))",
        quote(tag)
    );
    // A failure shows up as the canary never arriving, which is reported.
    let _ = std::process::Command::new("/usr/bin/sandbox-exec")
        .args(["-p", &profile, "/usr/bin/touch"])
        .arg(&path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

struct MacosExecutor {
    #[cfg(unix)]
    inner: ProcessExecutor,
    profile: Profile,
    home: Option<PathBuf>,
    broker: Option<Arc<Broker>>,
    watcher: Arc<Watcher>,
    /// Spawns given more than the policy allows.
    grants: AtomicU32,
}

/// A confined child, which can say what it was refused.
struct SandboxedChild {
    inner: Box<dyn ExecChild>,
    tag: String,
    watcher: Arc<Watcher>,
    broker: Option<Arc<Broker>>,
    token: Option<String>,
}

#[async_trait::async_trait]
impl ExecChild for SandboxedChild {
    fn stdin(&mut self) -> Option<Box<dyn tokio::io::AsyncWrite + Send + Unpin>> {
        self.inner.stdin()
    }

    fn output(&mut self) -> Box<dyn tokio::io::AsyncRead + Send + Unpin> {
        self.inner.output()
    }

    fn signal_group(&self, sig: Signal) -> Result<()> {
        self.inner.signal_group(sig)
    }

    fn signal_handle(&self) -> Option<std::sync::Arc<dyn ProcessSignal>> {
        self.inner.signal_handle()
    }

    fn guard(&self, path: &Path) -> Result<()> {
        self.inner.guard(path)
    }

    async fn wait(&mut self) -> Result<ExitStatus> {
        self.inner.wait().await
    }

    async fn denials(&mut self) -> Vec<Denial> {
        let mut denials = self
            .broker
            .as_ref()
            .zip(self.token.as_deref())
            .map(|(broker, token)| broker.refusals(token))
            .unwrap_or_default();
        let watcher = Arc::clone(&self.watcher);
        let tag = self.tag.clone();
        // Reading the log blocks until the canary arrives.
        let logged = tokio::task::spawn_blocking(move || watcher.collect(&tag)).await;
        denials.extend(logged.unwrap_or_default());
        denials
    }
}

impl Drop for SandboxedChild {
    fn drop(&mut self) {
        // A credential must not outlive its spawn: a child left in the
        // background would keep the allowlist or its extra hosts.
        if let Some(broker) = &self.broker
            && let Some(token) = &self.token
        {
            broker.revoke(token);
        }
    }
}

impl std::fmt::Debug for MacosExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacosExecutor")
            .field("profile", &self.profile)
            .finish()
    }
}

impl Drop for MacosExecutor {
    fn drop(&mut self) {
        if let Some(broker) = &self.broker {
            broker.stop();
        }
    }
}

impl Executor for MacosExecutor {
    fn id(&self) -> &str {
        EXECUTOR_ID
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, SUMMARY)
    }

    fn posture(&self) -> SandboxPosture {
        SandboxPosture::new(
            EXECUTOR_ID.to_owned(),
            true,
            true,
            SUMMARY.to_owned(),
            None,
            self.profile.writable.clone(),
            self.profile.protected.clone(),
            self.profile.policy.clone(),
            self.broker
                .as_ref()
                .map(|broker| format!("127.0.0.1:{}", broker.port)),
            true,
            self.grants.load(Ordering::Relaxed),
        )
    }

    fn prepare(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        // The handshake with the log waits on the kernel and on a child
        // process, so it runs where waiting is allowed.
        let watcher = Arc::clone(&self.watcher);
        Box::pin(async move {
            let _ = tokio::task::spawn_blocking(move || watcher.start()).await;
        })
    }

    fn grant_for(&self, denials: &[Denial]) -> Option<Capabilities> {
        narrow_grant(
            &Rules {
                writable: &self.profile.writable,
                protected: &self.profile.protected,
                write_denied: &self.profile.write_denied,
                write_denied_entries: &self.profile.write_denied_entries,
                home: self.home.as_deref(),
                policy: &self.profile.policy,
            },
            denials,
        )
    }

    #[cfg(unix)]
    fn spawn(&self, mut spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        let capabilities = match spec.grant.take() {
            None => None,
            Some(Grant::Capabilities(capabilities)) => Some(capabilities),
            Some(Grant::Unsandboxed) => {
                let child = self.inner.spawn(spec)?;
                self.grants.fetch_add(1, Ordering::Relaxed);
                return Ok(child);
            }
            // A grant this executor does not know leaves the command confined.
            Some(_) => None,
        };
        // Started before the command, so that none of its refusals are missed.
        self.watcher.start();
        let mut token = None;
        if let Some(broker) = &self.broker {
            let hosts = match capabilities.as_ref().and_then(|c| c.network.as_ref()) {
                Some(NetworkGrant::Hosts(hosts)) => hosts
                    .iter()
                    .filter_map(|host| HostPort::parse(host))
                    .collect(),
                _ => Vec::new(),
            };
            let minted = broker.credential(spec.command_id.as_deref(), hosts)?;
            let address = format!("servo:{minted}@127.0.0.1:{}", broker.port);
            token = Some(minted);
            for name in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ] {
                spec.env.retain(|(key, _)| key != name);
                spec.env
                    .push((name.to_owned(), format!("http://{address}")));
            }
            spec.env
                .retain(|(key, _)| !key.eq_ignore_ascii_case("no_proxy"));
        }
        let socket = spec
            .env
            .iter()
            .find(|(key, _)| key == "SERVO_SOCKET")
            .map(|(_, value)| {
                std::fs::canonicalize(value)
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| value.clone())
            });
        let tag = self.watcher.tag();
        let profile = self
            .profile
            .render(socket.as_deref(), &tag, capabilities.as_ref());
        let mut args = vec!["-p".to_owned(), profile, "--".to_owned(), spec.program];
        args.extend(spec.args);
        spec.program = "/usr/bin/sandbox-exec".to_owned();
        spec.args = args;
        let child = match self.inner.spawn(spec) {
            Ok(child) => child,
            Err(error) => {
                if let Some(broker) = &self.broker
                    && let Some(token) = &token
                {
                    broker.revoke(token);
                }
                return Err(error);
            }
        };
        if capabilities.is_some() {
            self.grants.fetch_add(1, Ordering::Relaxed);
        }
        Ok(Box::new(SandboxedChild {
            inner: child,
            tag,
            watcher: Arc::clone(&self.watcher),
            broker: self.broker.clone(),
            token,
        }))
    }

    #[cfg(unix)]
    fn reap(&self, guard: &Path) -> Result<servo_agent_sdk::Reaped> {
        self.inner.reap(guard)
    }

    #[cfg(not(unix))]
    fn spawn(&self, _spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        Err(Error::Invalid(
            "the macos executor is unavailable: this build has no process executor".to_owned(),
        ))
    }
}

#[derive(Debug)]
struct Profile {
    writable: Vec<PathBuf>,
    scratch: Vec<PathBuf>,
    protected: Vec<PathBuf>,
    read_deny: Vec<PathBuf>,
    own_session: Option<PathBuf>,
    write_denied: Vec<PathBuf>,
    write_denied_entries: Vec<PathBuf>,
    write_denied_patterns: Vec<String>,
    policy: NetworkPolicy,
    broker_port: Option<u16>,
}

/// The launchd services ordinary commands and toolchains look up: logging,
/// notifications, preferences, and user lookup. The pasteboard and keychain
/// services stay out so a command cannot read or change them.
const MACH_SERVICES: &[&str] = &[
    "com.apple.system.logger",
    "com.apple.system.notification_center",
    "com.apple.cfprefsd.agent",
    "com.apple.distributed_notifications@1v3",
    "com.apple.bsd.dirhelper",
    "com.apple.system.opendirectoryd.libinfo",
    "com.apple.system.opendirectoryd.membership",
];

fn quote(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

impl Profile {
    /// The profile of one spawn: every refusal is logged with `tag`, and
    /// `grant` adds to what the policy allows without lifting a protection.
    fn render(&self, socket: Option<&str>, tag: &str, grant: Option<&Capabilities>) -> String {
        let tagged = format!("(with message {})", quote(tag));
        let open = matches!(
            grant.and_then(|grant| grant.network.as_ref()),
            Some(NetworkGrant::Open)
        ) && self.policy.deny.is_empty();
        debug_assert!(
            self.policy.mode != NetworkMode::Open || self.policy.deny.is_empty(),
            "open network mode cannot enforce deny rules"
        );
        let mut out = format!(
            "(version 1)\n\
             (deny default {tagged})\n\
             (allow process*)\n\
             (allow signal (target same-sandbox))\n\
             (allow sysctl-read)\n"
        );
        out.push_str("(allow mach-lookup\n");
        for service in MACH_SERVICES {
            out.push_str(&format!("  (global-name {})\n", quote(service)));
        }
        out.push_str(")\n(allow file-read*)\n");
        for path in &self.writable {
            if let Some(text) = path.to_str() {
                out.push_str(&format!("(allow file-write* (subpath {}))\n", quote(text)));
            }
        }
        // Before the protections, so that the later rule wins over a grant.
        for path in grant.iter().flat_map(|grant| &grant.write) {
            out.push_str(&format!("(allow file-write* (subpath {}))\n", quote(path)));
        }
        out.push_str("(allow file-write* (literal \"/dev/null\"))\n");
        out.push_str("(allow file-read* (literal \"/dev/random\") (literal \"/dev/urandom\"))\n");
        for path in &self.protected {
            if let Some(text) = path.to_str() {
                out.push_str(&format!(
                    "(deny file-read* (subpath {}) {tagged})\n",
                    quote(text)
                ));
                out.push_str(&format!(
                    "(deny file-write* (subpath {}) {tagged})\n",
                    quote(text)
                ));
            }
        }
        // The session's own directory stays readable (its notes and logs are the
        // session's work), though not writable outside its private scratch.
        if let Some(path) = &self.own_session
            && let Some(text) = path.to_str()
        {
            out.push_str(&format!("(allow file-read* (subpath {}))\n", quote(text)));
        }
        for path in &self.write_denied {
            if let Some(text) = path.to_str() {
                out.push_str(&format!(
                    "(deny file-write* (subpath {}) {tagged})\n",
                    quote(text)
                ));
            }
        }
        for path in &self.write_denied_entries {
            if let Some(text) = path.to_str() {
                out.push_str(&format!(
                    "(deny file-write* (literal {}) {tagged})\n",
                    quote(text)
                ));
            }
        }
        // The session's private scratch is carved out of the whole-home and
        // coarse parent protections.
        for path in &self.scratch {
            if let Some(text) = path.to_str() {
                out.push_str(&format!("(allow file-write* (subpath {}))\n", quote(text)));
            }
        }
        for pattern in &self.write_denied_patterns {
            out.push_str(&format!(
                "(deny file-write* (regex {}) {tagged})\n",
                quote(pattern)
            ));
        }
        // Every granted root gets the same git and project-file protections as the
        // workspace: a grant is for ordinary files, never host-run configuration.
        for path in grant.iter().flat_map(|grant| &grant.write) {
            let root = Path::new(path);
            for pattern in git_write_patterns(root)
                .into_iter()
                .chain(project_file_pattern(root))
            {
                out.push_str(&format!(
                    "(deny file-write* (regex {}) {tagged})\n",
                    quote(&pattern)
                ));
            }
        }
        for path in &self.read_deny {
            if let Some(text) = path.to_str() {
                out.push_str(&format!(
                    "(deny file-read* (subpath {}) {tagged})\n",
                    quote(text)
                ));
            }
        }
        if let Some(socket) = socket {
            let path = socket.trim();
            out.push_str(&format!(
                "(deny file-write* (literal {}) {tagged})\n",
                quote(path)
            ));
            if let Some(parent) = Path::new(path).parent()
                && parent != Path::new("/")
                && is_shared_temp(parent)
                && let Some(parent) = parent.to_str()
            {
                out.push_str(&format!(
                    "(deny file-write* (subpath {}) {tagged})\n",
                    quote(parent)
                ));
                out.push_str(&format!(
                    "(deny file-write* (literal {}) {tagged})\n",
                    quote(parent)
                ));
            }
            out.push_str(&format!(
                "(allow network-outbound (remote unix-socket (path {})))\n",
                quote(path)
            ));
        }
        if open || self.policy.mode == NetworkMode::Open {
            out.push_str(&format!(
                "(allow network-outbound (remote ip))\n\
                 (allow network-inbound (local ip))\n\
                 (allow network-outbound (remote unix-socket (path-literal {})))\n",
                quote(DNS_SOCKET)
            ));
        }
        match self.policy.mode {
            NetworkMode::Open | NetworkMode::Off => {}
            NetworkMode::Allowlist => {
                if let Some(port) = self.broker_port {
                    out.push_str(&format!(
                        "(allow network-outbound (remote ip \"localhost:{port}\"))\n"
                    ));
                }
            }
            _ => {}
        }
        out
    }
}

/// What one spawn's proxy credential stands for.
#[derive(Clone, Debug, Default)]
struct Credential {
    command_id: Option<String>,
    /// Hosts granted to this spawn on top of the allowlist.
    extra_allow: Vec<HostPort>,
    /// What the broker refused it, bounded and without repeats.
    refused: Vec<Denial>,
}

/// The refusals kept for one spawn, at most.
const REFUSALS_PER_CREDENTIAL: usize = 32;

type Credentials = Arc<Mutex<HashMap<String, Credential>>>;

/// The `Proxy-Authorization` value a minted token is presented as.
fn proxy_header(token: &str) -> String {
    format!("Basic {}", BASE64.encode(format!("servo:{token}")))
}

/// A loopback HTTP/CONNECT proxy enforcing the allowlist.
struct Broker {
    port: u16,
    shutdown: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    policy: Arc<NetworkPolicy>,
    audit: Audit,
    credentials: Credentials,
    connections: Connections,
    handlers: Handlers,
    resolver: Resolver,
}

impl std::fmt::Debug for Broker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Broker").field("port", &self.port).finish()
    }
}

impl Broker {
    fn start(
        policy: NetworkPolicy,
        audit_path: Option<PathBuf>,
        sink: Option<Arc<dyn AuditSink>>,
        session_id: Option<SessionId>,
        redactor: Option<Arc<dyn TextRedactor>>,
    ) -> Result<Self> {
        Self::start_with(
            policy,
            audit_path,
            sink,
            session_id,
            redactor,
            Resolver::system(),
        )
    }

    fn start_with(
        policy: NetworkPolicy,
        audit_path: Option<PathBuf>,
        sink: Option<Arc<dyn AuditSink>>,
        session_id: Option<SessionId>,
        redactor: Option<Arc<dyn TextRedactor>>,
        resolver: Resolver,
    ) -> Result<Self> {
        validate_policy(&policy)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|error| {
            Error::Process(format!("could not start the egress broker: {error}"))
        })?;
        let port = listener
            .local_addr()
            .map_err(|error| Error::Process(format!("could not read the broker address: {error}")))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|error| Error::Process(format!("could not configure the broker: {error}")))?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let connections = Connections::new(Arc::clone(&shutdown));
        let handlers = Handlers::new();
        let policy = Arc::new(policy);
        let audit = Audit {
            path: audit_path,
            sink,
            session_id,
            redactor,
        };
        let credentials: Credentials = Arc::new(Mutex::new(HashMap::new()));
        let broker = Self {
            port,
            shutdown: Arc::clone(&shutdown),
            thread: Mutex::new(None),
            policy,
            audit,
            credentials,
            connections: connections.clone(),
            handlers: handlers.clone(),
            resolver,
        };
        let stop = broker.shutdown.clone();
        let policy = broker.policy.clone();
        let audit = broker.audit.clone();
        let credentials = broker.credentials.clone();
        let accept_connections = connections;
        let accept_handlers = handlers;
        let accept_resolver = broker.resolver.clone();
        let handle = std::thread::Builder::new()
            .name("servo-egress-broker".to_owned())
            .spawn(move || {
                accept_loop(
                    listener,
                    stop,
                    AcceptState {
                        policy,
                        audit,
                        credentials,
                        connections: accept_connections,
                        handlers: accept_handlers,
                        resolver: accept_resolver,
                    },
                );
            })
            .map_err(|error| {
                Error::Process(format!("could not start the broker thread: {error}"))
            })?;
        *broker
            .thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(handle);
        Ok(broker)
    }

    /// Mint a proxy credential for one spawned command and remember the command
    /// it names, so a denial can be attributed without ever logging the secret.
    fn credential(&self, command_id: Option<&str>, extra_allow: Vec<HostPort>) -> Result<String> {
        let mut bytes = [0_u8; 24];
        getrandom::fill(&mut bytes).map_err(|error| {
            Error::Process(format!("could not create broker credentials: {error}"))
        })?;
        let token = URL64.encode(bytes);
        self.credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                proxy_header(&token),
                Credential {
                    command_id: command_id.map(str::to_owned),
                    extra_allow,
                    refused: Vec::new(),
                },
            );
        Ok(token)
    }

    /// What the holder of `token` was refused since it was last asked.
    fn refusals(&self, token: &str) -> Vec<Denial> {
        self.credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_mut(&proxy_header(token))
            .map(|credential| std::mem::take(&mut credential.refused))
            .unwrap_or_default()
    }

    fn revoke(&self, token: &str) {
        self.credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&proxy_header(token));
    }

    fn stop(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self
            .thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = handle.join();
        }
        self.connections.shutdown_all();
        self.handlers.wait_idle(Duration::from_secs(2));
        self.connections.shutdown_all();
        self.connections.clear();
        self.credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

#[derive(Clone)]
struct Connections {
    inner: Arc<ConnectionsInner>,
}

struct ConnectionsInner {
    streams: Mutex<HashMap<u64, TcpStream>>,
    next_id: AtomicU64,
    stopping: Arc<AtomicBool>,
}

impl Connections {
    fn new(stopping: Arc<AtomicBool>) -> Self {
        Self {
            inner: Arc::new(ConnectionsInner {
                streams: Mutex::new(HashMap::new()),
                next_id: AtomicU64::new(0),
                stopping,
            }),
        }
    }

    fn register(&self, stream: &TcpStream) -> Option<u64> {
        let clone = stream.try_clone().ok()?;
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let mut streams = self
            .inner
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.inner.stopping.load(Ordering::SeqCst) {
            drop(streams);
            let _ = clone.shutdown(Shutdown::Both);
            return None;
        }
        streams.insert(id, clone);
        Some(id)
    }

    fn remove(&self, id: u64) {
        self.inner
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&id);
    }

    fn shutdown_all(&self) {
        let streams = self
            .inner
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for stream in streams.values() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn clear(&self) {
        self.inner
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    fn is_stopping(&self) -> bool {
        self.inner.stopping.load(Ordering::SeqCst)
    }
}

const DIAL_DEADLINE: Duration = Duration::from_secs(30);
const DIAL_SLICE: Duration = Duration::from_millis(100);
const TUNNEL_LIFETIME: Duration = Duration::from_secs(30 * 60);
const TUNNEL_TICK: Duration = Duration::from_millis(250);

/// Canonical IP used for comparing resolved addresses with allow rules.
fn canonical_ip(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(address) => address
            .to_ipv4_mapped()
            .map_or(IpAddr::V6(address), IpAddr::V4),
        IpAddr::V4(address) => IpAddr::V4(address),
    }
}

/// Loopback, link-local, private, shared, unspecified, multicast, and
/// broadcast destinations are local unless a rule names them outright.
fn reserved_address(address: IpAddr) -> bool {
    match canonical_ip(address) {
        IpAddr::V4(address) => reserved_ipv4(address),
        IpAddr::V6(address) => reserved_ipv6(address),
    }
}

fn reserved_ipv4(address: Ipv4Addr) -> bool {
    let octets = address.octets();
    address.is_loopback()
        || address.is_link_local()
        || address.is_private()
        || address.is_unspecified()
        || address.is_broadcast()
        || address.is_multicast()
        || (octets[0] == 100 && (64..128).contains(&octets[1]))
}

fn reserved_ipv6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    address.is_loopback()
        || address.is_unspecified()
        || address.is_multicast()
        || (segments[0] & 0xffc0) == 0xfc00
        || (segments[0] & 0xffc0) == 0xfe80
}

fn explicit_resolved_allow<T>(rules: T, host: &str, port: u16, address: IpAddr) -> bool
where
    T: IntoIterator<Item = HostPort>,
{
    let address = canonical_ip(address);
    rules.into_iter().any(|rule| {
        if !rule.matches(host, port) {
            return false;
        }
        rule.ip_literal()
            .is_some_and(|literal| canonical_ip(literal) == address)
            || (address.is_loopback() && rule.host == "localhost")
    })
}

fn resolved_denial_reason(
    policy: &NetworkPolicy,
    extra_allow: &[HostPort],
    host: &str,
    port: u16,
    address: IpAddr,
) -> Option<&'static str> {
    if let Some(reason) = policy.ip_denial_reason(address, port) {
        return Some(reason);
    }
    if !reserved_address(address) {
        return None;
    }
    let allowed = explicit_resolved_allow(policy.allow.iter().cloned(), host, port, address)
        || explicit_resolved_allow(extra_allow.iter().cloned(), host, port, address);
    (!allowed).then_some("local or private address")
}

fn copy_tunnel(
    reader: &mut TcpStream,
    writer: &mut TcpStream,
    deadline: Instant,
) -> std::io::Result<()> {
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        if Instant::now() >= deadline {
            return Ok(());
        }
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => {
                let mut offset = 0;
                while offset < read {
                    if Instant::now() >= deadline {
                        return Ok(());
                    }
                    match writer.write(&buffer[offset..read]) {
                        Ok(0) => {
                            return Err(std::io::ErrorKind::WriteZero.into());
                        }
                        Ok(written) => offset += written,
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::WouldBlock
                                    | std::io::ErrorKind::TimedOut
                                    | std::io::ErrorKind::Interrupted
                            ) => {}
                        Err(error) => return Err(error),
                    }
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
}

fn relay_tunnel(client: TcpStream, upstream: TcpStream, deadline: Instant) -> std::io::Result<()> {
    client.set_read_timeout(Some(TUNNEL_TICK))?;
    client.set_write_timeout(Some(TUNNEL_TICK))?;
    upstream.set_read_timeout(Some(TUNNEL_TICK))?;
    upstream.set_write_timeout(Some(TUNNEL_TICK))?;
    let mut client_reader = client.try_clone()?;
    let mut client_writer = client.try_clone()?;
    let mut upstream_reader = upstream.try_clone()?;
    let mut upstream_writer = upstream;
    let reader = std::thread::spawn(move || {
        let _ = copy_tunnel(&mut client_reader, &mut upstream_writer, deadline);
        let _ = upstream_writer.shutdown(Shutdown::Write);
    });
    let _ = copy_tunnel(&mut upstream_reader, &mut client_writer, deadline);
    let _ = client.shutdown(Shutdown::Both);
    let _ = reader.join();
    let _ = upstream_reader.shutdown(Shutdown::Both);
    Ok(())
}

fn connect_upstream(candidates: &[SocketAddr], connections: &Connections) -> Option<TcpStream> {
    dial_candidates(
        candidates,
        connections,
        Instant::now() + DIAL_DEADLINE,
        DIAL_SLICE,
        TcpStream::connect_timeout,
    )
}

fn dial_candidates<F>(
    candidates: &[SocketAddr],
    connections: &Connections,
    deadline: Instant,
    slice_limit: Duration,
    mut dial: F,
) -> Option<TcpStream>
where
    F: FnMut(&SocketAddr, Duration) -> std::io::Result<TcpStream>,
{
    for address in candidates {
        loop {
            if connections.is_stopping() {
                return None;
            }
            let remaining = deadline.checked_duration_since(Instant::now())?;
            let slice = remaining.min(slice_limit);
            match dial(address, slice) {
                Ok(stream) => return Some(stream),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                    ) =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }
    }
    None
}

struct Tracker<'a> {
    connections: &'a Connections,
    ids: Vec<u64>,
}

impl<'a> Tracker<'a> {
    fn new(connections: &'a Connections) -> Self {
        Self {
            connections,
            ids: Vec::new(),
        }
    }

    fn track(&mut self, stream: &TcpStream) {
        if let Some(id) = self.connections.register(stream) {
            self.ids.push(id);
        }
    }
}

impl Drop for Tracker<'_> {
    fn drop(&mut self) {
        for id in self.ids.drain(..) {
            self.connections.remove(id);
        }
    }
}

#[derive(Clone)]
struct Handlers {
    inner: Arc<HandlersInner>,
}

struct HandlersInner {
    active: Mutex<usize>,
    idle: Condvar,
}

const MAX_ACTIVE_HANDLERS: usize = 128;

impl Handlers {
    fn new() -> Self {
        Self {
            inner: Arc::new(HandlersInner {
                active: Mutex::new(0),
                idle: Condvar::new(),
            }),
        }
    }

    fn try_enter(&self) -> bool {
        let mut active = self
            .inner
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *active >= MAX_ACTIVE_HANDLERS {
            return false;
        }
        *active += 1;
        true
    }

    fn leave(&self) {
        let mut active = self
            .inner
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *active = active.saturating_sub(1);
        if *active == 0 {
            self.inner.idle.notify_all();
        }
    }

    fn wait_idle(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut active = self
            .inner
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *active > 0 {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            if remaining.is_zero() {
                break;
            }
            let (guard, _) = self
                .inner
                .idle
                .wait_timeout(active, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            active = guard;
        }
    }
}

struct HandlerGuard {
    handlers: Handlers,
}

impl Drop for HandlerGuard {
    fn drop(&mut self) {
        self.handlers.leave();
    }
}

struct AcceptState {
    policy: Arc<NetworkPolicy>,
    audit: Audit,
    credentials: Credentials,
    connections: Connections,
    handlers: Handlers,
    resolver: Resolver,
}

fn accept_loop(listener: TcpListener, shutdown: Arc<AtomicBool>, state: AcceptState) {
    accept_loop_with(|| listener.accept(), shutdown, state);
}

fn accept_loop_with<F>(mut accept: F, shutdown: Arc<AtomicBool>, state: AcceptState)
where
    F: FnMut() -> std::io::Result<(TcpStream, SocketAddr)>,
{
    let AcceptState {
        policy,
        audit,
        credentials,
        connections,
        handlers,
        resolver,
    } = state;
    let mut backoff = Duration::from_millis(20);
    while !shutdown.load(Ordering::SeqCst) {
        match accept() {
            Ok((mut stream, _)) => {
                backoff = Duration::from_millis(20);
                if !handlers.try_enter() {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
                    let _ = reject(&mut stream, 503, "Service Unavailable");
                    continue;
                }
                let policy = Arc::clone(&policy);
                let audit = audit.clone();
                let credentials = Arc::clone(&credentials);
                let connections = connections.clone();
                let guard_handlers = handlers.clone();
                let resolver = resolver.clone();
                let spawned = std::thread::Builder::new()
                    .name("servo-egress-connection".to_owned())
                    .spawn(move || {
                        let _guard = HandlerGuard {
                            handlers: guard_handlers,
                        };
                        let _ = handle_connection(
                            stream,
                            &policy,
                            &audit,
                            &credentials,
                            &connections,
                            &resolver,
                        );
                    });
                if spawned.is_err() {
                    handlers.leave();
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => {
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_millis(500));
            }
        }
    }
}

#[derive(Clone)]
struct Audit {
    path: Option<PathBuf>,
    sink: Option<Arc<dyn AuditSink>>,
    session_id: Option<SessionId>,
    redactor: Option<Arc<dyn TextRedactor>>,
}

impl Audit {
    fn record(&self, host: &str, port: u16, reason: &str, command_id: Option<&str>) {
        let redact = |value: &str| match &self.redactor {
            Some(redactor) => redactor.redact(value),
            None => value.to_owned(),
        };
        let redacted_host = redact(host);
        let redacted_reason = redact(reason);
        let redacted_command = command_id.map(redact);
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or_default();
        let mut line = format!("{{\"event\":\"sandbox.network.denied\",\"ts_ms\":{millis}");
        if let Some(session_id) = &self.session_id {
            line.push_str(&format!(
                ",\"session_id\":{}",
                json_string(&session_id.to_string())
            ));
        }
        if let Some(command_id) = &redacted_command {
            line.push_str(&format!(",\"command_id\":{}", json_string(command_id)));
        }
        line.push_str(&format!(
            ",\"host\":{},\"port\":{port},\"reason\":{}}}\n",
            json_string(&redacted_host),
            json_string(&redacted_reason)
        ));
        if let Some(path) = &self.path
            && let Err(error) = append_audit_line(path, line.as_bytes())
        {
            let message = redact(&format!("could not write sandbox network audit: {error}"));
            if let Some(sink) = &self.sink {
                sink.warning(&message);
            } else {
                eprintln!("{message}");
            }
        }
        if let Some(sink) = &self.sink {
            sink.record(&NetworkDenial {
                session_id: self.session_id.clone(),
                command_id: redacted_command,
                host: redacted_host,
                port,
                reason: redacted_reason,
                timestamp_ms: u64::try_from(millis).unwrap_or(u64::MAX),
            });
        }
    }
}

fn append_audit_line(path: &Path, line: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
            let metadata = std::fs::symlink_metadata(parent)?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "audit log parent must be a real directory",
                ));
            }
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .custom_flags(O_NOFOLLOW)
            .mode(0o600)
            .open(path)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(line)
    }
    #[cfg(not(unix))]
    {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        file.write_all(line)
    }
}

fn json_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' => out.push(' '),
            ch if ch.is_control() => out.push(' '),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

enum FramingError {
    BadRequest,
    Unsupported,
}

enum Framing {
    Empty,
    ContentLength(u64),
    Chunked,
}

fn request_framing(headers: &[&str]) -> std::result::Result<Framing, FramingError> {
    let mut content_length = None;
    let mut transfer_encoding = Vec::new();
    for line in headers {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(FramingError::BadRequest);
        };
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(FramingError::BadRequest);
            }
            let Ok(length) = value.parse::<u64>() else {
                return Err(FramingError::BadRequest);
            };
            if content_length.is_some_and(|previous| previous != length) {
                return Err(FramingError::BadRequest);
            }
            content_length = Some(length);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            transfer_encoding.push(value);
        }
    }
    if !transfer_encoding.is_empty() {
        if content_length.is_some() {
            return Err(FramingError::BadRequest);
        }
        return match transfer_encoding.as_slice() {
            [value] if value.eq_ignore_ascii_case("chunked") => Ok(Framing::Chunked),
            _ => Err(FramingError::Unsupported),
        };
    }
    Ok(match content_length {
        Some(length) => Framing::ContentLength(length),
        None => Framing::Empty,
    })
}

struct BodyReader<'a> {
    stream: &'a mut TcpStream,
    pending: Vec<u8>,
    offset: usize,
}

impl<'a> BodyReader<'a> {
    fn new(stream: &'a mut TcpStream, pending: Vec<u8>) -> Self {
        Self {
            stream,
            pending,
            offset: 0,
        }
    }

    fn fill(&mut self) -> std::io::Result<bool> {
        if self.offset < self.pending.len() {
            return Ok(true);
        }
        self.pending.clear();
        self.offset = 0;
        let mut buffer = [0_u8; 4096];
        let read = self.stream.read(&mut buffer)?;
        if read == 0 {
            return Ok(false);
        }
        self.pending.extend_from_slice(&buffer[..read]);
        Ok(true)
    }

    fn copy_exact<W: Write>(&mut self, mut remaining: u64, out: &mut W) -> std::io::Result<()> {
        while remaining > 0 {
            if !self.fill()? {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "truncated request body",
                ));
            }
            let available = (self.pending.len() - self.offset) as u64;
            let take = available.min(remaining) as usize;
            let start = self.offset;
            out.write_all(&self.pending[start..start + take])?;
            self.offset += take;
            remaining -= take as u64;
        }
        Ok(())
    }

    fn read_line(&mut self) -> std::io::Result<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            if !self.fill()? {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "truncated chunked request body",
                ));
            }
            let byte = self.pending[self.offset];
            self.offset += 1;
            line.push(byte);
            if line.len() > 8192 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "chunked framing line too long",
                ));
            }
            if byte == b'\n' {
                if line.len() < 2 || line[line.len() - 2] != b'\r' {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "chunked framing line must end in CRLF",
                    ));
                }
                line.truncate(line.len() - 2);
                return Ok(line);
            }
        }
    }
}

fn copy_chunked<W: Write>(reader: &mut BodyReader<'_>, out: &mut W) -> std::io::Result<()> {
    let invalid =
        |message: &'static str| std::io::Error::new(std::io::ErrorKind::InvalidData, message);
    loop {
        let line = reader.read_line()?;
        let size_token = line.split(|byte| *byte == b';').next().unwrap_or_default();
        let size_text =
            std::str::from_utf8(size_token).map_err(|_| invalid("invalid chunk size"))?;
        let size_text = size_text.trim();
        if size_text.is_empty() || !size_text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(invalid("invalid chunk size"));
        }
        let size = u64::from_str_radix(size_text, 16).map_err(|_| invalid("invalid chunk size"))?;
        out.write_all(&line)?;
        out.write_all(b"\r\n")?;
        if size == 0 {
            loop {
                let trailer = reader.read_line()?;
                out.write_all(&trailer)?;
                out.write_all(b"\r\n")?;
                if trailer.is_empty() {
                    return Ok(());
                }
            }
        }
        reader.copy_exact(size, out)?;
        if !reader.read_line()?.is_empty() {
            return Err(invalid("chunk data must end in CRLF"));
        }
        out.write_all(b"\r\n")?;
    }
}

fn hop_header(name: &str, connection_tokens: &[String]) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower == "host"
        || lower == "proxy-authorization"
        || lower == "proxy-connection"
        || lower == "connection"
        || lower == "keep-alive"
        || lower == "te"
        || lower == "trailer"
        || lower == "transfer-encoding"
        || lower == "upgrade"
        || lower == "content-length"
        || lower == "expect"
        || lower.starts_with("proxy-")
        || connection_tokens.iter().any(|token| token == &lower)
}

type Lookup = dyn Fn(&str, u16) -> std::io::Result<Vec<SocketAddr>> + Send + Sync;

/// Resolves destination names for the broker, injectable so tests can count
/// lookups and prove refused names are never resolved.
#[derive(Clone)]
struct Resolver(Arc<Lookup>);

impl Resolver {
    fn system() -> Self {
        Self(Arc::new(|host, port| {
            (host, port).to_socket_addrs().map(Iterator::collect)
        }))
    }

    fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        (self.0)(host, port)
    }
}

fn handle_connection(
    mut client: TcpStream,
    policy: &NetworkPolicy,
    audit: &Audit,
    credentials: &Credentials,
    connections: &Connections,
    resolver: &Resolver,
) -> std::io::Result<()> {
    let mut tracked = Tracker::new(connections);
    tracked.track(&client);
    // A socket accepted from the nonblocking listener inherits that flag on
    // macOS, and the blocking reads and copies below need it cleared.
    client.set_nonblocking(false)?;
    client.set_read_timeout(Some(Duration::from_secs(30)))?;
    client.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut head = Vec::new();
    let mut buffer = [0_u8; 2048];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        if head.len() > 32 * 1024 {
            return reject(&mut client, 431, "Request Header Fields Too Large");
        }
        let read = client.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        head.extend_from_slice(&buffer[..read]);
    }
    let split = head
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
        .unwrap_or(head.len());
    let Ok(head_text) = std::str::from_utf8(&head[..split.saturating_sub(4)]) else {
        return reject(&mut client, 400, "Bad Request");
    };
    let mut lines = head_text.split("\r\n");
    let Some(request_line) = lines.next() else {
        return reject(&mut client, 400, "Bad Request");
    };
    if request_line.contains(['\r', '\n', '\0']) {
        return reject(&mut client, 400, "Bad Request");
    }
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return reject(&mut client, 400, "Bad Request");
    };
    if parts.next().is_some() {
        return reject(&mut client, 400, "Bad Request");
    }
    let headers: Vec<&str> = lines.collect();
    if headers.iter().any(|line| !valid_header_line(line)) {
        return reject(&mut client, 400, "Bad Request");
    }
    let proxy_auth = header_value(&headers, "proxy-authorization").map(str::to_owned);
    // Only what a request needs is copied out: the refusals kept beside it grow
    // with every rejection and are never part of authenticating one.
    let authenticated = {
        let guard = credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        proxy_auth.as_deref().and_then(|value| {
            guard
                .get(value)
                .map(|found| (found.command_id.clone(), found.extra_allow.clone()))
        })
    };
    let Some((command_id, extra_allow)) = authenticated else {
        return reject_unauthorized(&mut client);
    };
    let remember = |host: &str, port: u16, operation: &str| {
        let target = HostPort {
            host: host.to_owned(),
            port: Some(port),
        };
        if let Some(value) = proxy_auth.as_deref()
            && let Some(credential) = credentials
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get_mut(value)
        {
            let denial = Denial::new(operation, target.to_string());
            if credential.refused.contains(&denial) {
                return;
            }
            // Past the bound the spawn's list is no longer the whole of it,
            // which a grant must not be chosen from.
            let overflow = Denial::new(REFUSALS_DROPPED, "");
            if credential.refused.len() < REFUSALS_PER_CREDENTIAL {
                credential.refused.push(denial);
            } else if !credential.refused.contains(&overflow) {
                credential.refused.push(overflow);
            }
        }
    };

    let is_connect = method.eq_ignore_ascii_case("CONNECT");
    let (host, port, forward_target, forwarded_host) = if is_connect {
        match HostPort::parse(target) {
            Some(rule) => (rule.host, rule.port.unwrap_or(443), String::new(), None),
            None => return reject(&mut client, 400, "Bad Request"),
        }
    } else {
        let (authority, forward_target) = if let Some(rest) = strip_http_scheme(target) {
            let end = rest.find(['/', '?']).unwrap_or(rest.len());
            let authority = rest[..end].to_owned();
            let path = if end == rest.len() {
                "/".to_owned()
            } else if rest[end..].starts_with('/') {
                rest[end..].to_owned()
            } else {
                format!("/{}", &rest[end..])
            };
            (authority, path)
        } else if target == "*" || target.starts_with('/') {
            let Some(host_header) = header_value(&headers, "host") else {
                return reject(&mut client, 400, "Bad Request");
            };
            if host_header.is_empty() {
                return reject(&mut client, 400, "Bad Request");
            }
            (host_header.to_owned(), target.to_owned())
        } else {
            return reject(&mut client, 400, "Bad Request");
        };
        let Some(rule) = HostPort::parse(&authority) else {
            return reject(&mut client, 400, "Bad Request");
        };
        let port = rule.port.unwrap_or(80);
        let host_header = format_host_header(&rule.host, port, 80);
        (rule.host, port, forward_target, Some(host_header))
    };

    let granted = extra_allow.iter().any(|rule| rule.matches(&host, port));
    if let Some(reason) = policy
        .denial_reason(&host, port)
        .filter(|reason| *reason == "deny rule" || !granted)
    {
        // A name refused before the connection path is never resolved: an IP
        // deny rule is applied only to candidates of an allowed destination.
        remember(
            &host,
            port,
            if reason == "deny rule" {
                PROXY_DENIED
            } else {
                PROXY_REFUSAL
            },
        );
        audit.record(&host, port, reason, command_id.as_deref());
        return reject(&mut client, 403, "Forbidden");
    }
    if is_connect
        && !policy
            .allow
            .iter()
            .chain(extra_allow.iter())
            .any(|rule| rule.port.is_some() && rule.matches(&host, port))
    {
        remember(&host, port, PROXY_REFUSAL);
        audit.record(
            &host,
            port,
            "CONNECT requires an allow rule with an explicit port",
            command_id.as_deref(),
        );
        return reject(&mut client, 403, "Forbidden");
    }
    if is_connect && policy.has_hostname_deny() {
        remember(&host, port, PROXY_DENIED);
        audit.record(
            &host,
            port,
            "CONNECT cannot enforce hostname deny rules",
            command_id.as_deref(),
        );
        return reject(&mut client, 403, "Forbidden");
    }
    let framing = if is_connect {
        Framing::Empty
    } else {
        match request_framing(&headers) {
            Ok(framing) => framing,
            Err(FramingError::BadRequest) => return reject(&mut client, 400, "Bad Request"),
            Err(FramingError::Unsupported) => {
                return reject(&mut client, 501, "Not Implemented");
            }
        }
    };
    let mut expect_continue = false;
    if !is_connect {
        for line in &headers {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            if name.trim().eq_ignore_ascii_case("expect") {
                if !value.trim().eq_ignore_ascii_case("100-continue") {
                    return reject(&mut client, 417, "Expectation Failed");
                }
                expect_continue = true;
            }
        }
    }

    let candidates: Vec<SocketAddr> = resolver.resolve(&host, port).unwrap_or_default();
    if candidates.is_empty() {
        return reject(&mut client, 502, "Bad Gateway");
    }
    for address in &candidates {
        if let Some(reason) =
            resolved_denial_reason(policy, &extra_allow, &host, port, address.ip())
        {
            remember(&host, port, PROXY_DENIED);
            audit.record(&host, port, reason, command_id.as_deref());
            return reject(&mut client, 403, "Forbidden");
        }
    }
    let Some(mut upstream) = connect_upstream(&candidates, connections) else {
        if connections.is_stopping() {
            return Ok(());
        }
        return reject(&mut client, 502, "Bad Gateway");
    };
    tracked.track(&upstream);

    if is_connect {
        client.set_read_timeout(None)?;
        client.set_write_timeout(None)?;
        upstream.set_read_timeout(None)?;
        upstream.set_write_timeout(None)?;
        client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
        let deadline = Instant::now() + TUNNEL_LIFETIME;
        let _ = relay_tunnel(client, upstream, deadline);
        return Ok(());
    }

    let mut connection_tokens = Vec::new();
    for line in &headers {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("connection")
        {
            connection_tokens.extend(
                value
                    .split(',')
                    .map(|token| token.trim().to_ascii_lowercase())
                    .filter(|token| !token.is_empty()),
            );
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(format!("{method} {forward_target} {version}\r\n").as_bytes());
    if let Some(host_header) = forwarded_host {
        out.extend_from_slice(format!("Host: {host_header}\r\n").as_bytes());
    }
    for line in &headers {
        if line.is_empty() {
            continue;
        }
        let Some((name, _)) = line.split_once(':') else {
            continue;
        };
        if hop_header(name, &connection_tokens) {
            continue;
        }
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    match framing {
        Framing::Empty | Framing::Chunked => {}
        Framing::ContentLength(length) => {
            out.extend_from_slice(format!("Content-Length: {length}\r\n").as_bytes());
        }
    }
    if matches!(framing, Framing::Chunked) {
        out.extend_from_slice(b"Transfer-Encoding: chunked\r\n");
    }
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    upstream.write_all(&out)?;
    if expect_continue {
        client.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    let mut reader = BodyReader::new(&mut client, head[split..].to_vec());
    match framing {
        Framing::Empty => {}
        Framing::ContentLength(length) => reader.copy_exact(length, &mut upstream)?,
        Framing::Chunked => copy_chunked(&mut reader, &mut upstream)?,
    }
    drop(reader);
    let _ = upstream.shutdown(Shutdown::Write);
    client.set_read_timeout(None)?;
    client.set_write_timeout(None)?;
    let _ = std::io::copy(&mut upstream, &mut client);
    let _ = client.shutdown(Shutdown::Both);
    Ok(())
}

fn valid_header_line(line: &str) -> bool {
    if line.is_empty() || line.contains(['\r', '\n', '\0']) {
        return false;
    }
    let Some((name, value)) = line.split_once(':') else {
        return false;
    };
    let valid_name = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte > b' ' && byte < 0x7f && byte != b':');
    let valid_value = !value
        .bytes()
        .any(|byte| (byte < 0x20 && byte != b'\t') || byte == 0x7f);
    valid_name && valid_value
}

fn header_value<'a>(headers: &[&'a str], name: &str) -> Option<&'a str> {
    headers.iter().find_map(|line| {
        let line = *line;
        let (header_name, value) = line.split_once(':')?;
        header_name.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn strip_http_scheme(target: &str) -> Option<&str> {
    let prefix = "http://";
    let head = target.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &target[prefix.len()..])
}

fn format_host_header(host: &str, port: u16, default_port: u16) -> String {
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    if port == default_port {
        host
    } else {
        format!("{host}:{port}")
    }
}

fn reject_unauthorized(client: &mut TcpStream) -> std::io::Result<()> {
    client.write_all(
        b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"servo\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    )
}

fn reject(client: &mut TcpStream, code: u16, reason: &str) -> std::io::Result<()> {
    let response =
        format!("HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    client.write_all(response.as_bytes())
}

#[cfg(test)]
mod tests;
