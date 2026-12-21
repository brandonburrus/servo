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

    fn availability(&self) -> std::result::Result<(), String> {
        if !cfg!(target_os = "macos") {
            return Err("the macos executor runs only on macOS".to_owned());
        }
        if !Path::new("/usr/bin/sandbox-exec").exists() {
            return Err("`/usr/bin/sandbox-exec` is not installed".to_owned());
        }
        Ok(())
    }

    fn create(&self, context: &ExecutorContext) -> Result<Arc<dyn Executor>> {
        validate_policy(&context.policy)?;
        self.availability().map_err(|reason| {
            Error::Invalid(format!("the macos executor is unavailable: {reason}"))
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
                    resolved_servo_home(context).map(|home| home.join("logs/network-denials.jsonl"))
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
            Error::Invalid(format!("the macos executor is unavailable: {reason}"))
        })?;
        let layout = Layout::from_context(context);
        Ok(SandboxPosture {
            executor: EXECUTOR_ID.to_owned(),
            available: true,
            sandboxed: true,
            summary: SUMMARY.to_owned(),
            workspace: None,
            writable_paths: layout.writable,
            protected_paths: layout.protected,
            network: context.policy.clone(),
            egress_broker: (context.policy.mode == NetworkMode::Allowlist)
                .then(|| "per-session loopback".to_owned()),
            hosted_boundary_outside_containment: true,
            escalation_grants: 0,
        })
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
    let path = format!("/private/tmp/{tag}");
    let profile = format!(
        "(version 1)(allow default)(deny file-write* (with message {}))",
        quote(tag)
    );
    // A failure shows up as the canary never arriving, which is reported.
    let _ = std::process::Command::new("/usr/bin/sandbox-exec")
        .args(["-p", &profile, "/usr/bin/touch", &path])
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
        SandboxPosture {
            executor: EXECUTOR_ID.to_owned(),
            available: true,
            sandboxed: true,
            summary: SUMMARY.to_owned(),
            workspace: None,
            writable_paths: self.profile.writable.clone(),
            protected_paths: self.profile.protected.clone(),
            network: self.profile.policy.clone(),
            egress_broker: self
                .broker
                .as_ref()
                .map(|broker| format!("127.0.0.1:{}", broker.port)),
            hosted_boundary_outside_containment: true,
            escalation_grants: self.grants.load(Ordering::Relaxed),
        }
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
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    use servo_agent_sdk::{HostPort, NetworkMode, NetworkPolicy};

    use super::*;

    fn policy(mode: NetworkMode, allow: &[&str], deny: &[&str]) -> NetworkPolicy {
        NetworkPolicy {
            mode,
            allow: allow
                .iter()
                .map(|rule| HostPort::parse(rule).expect("test rule"))
                .collect(),
            deny: deny
                .iter()
                .map(|rule| HostPort::parse(rule).expect("test rule"))
                .collect(),
        }
    }

    fn profile(policy: NetworkPolicy, broker_port: Option<u16>) -> String {
        Profile {
            writable: vec![PathBuf::from("/work")],
            protected: vec![PathBuf::from("/home/me/.ssh")],
            read_deny: Vec::new(),
            own_session: None,
            scratch: Vec::new(),
            write_denied: Vec::new(),
            write_denied_entries: Vec::new(),
            write_denied_patterns: Vec::new(),
            policy,
            broker_port,
        }
        .render(Some("/home/me/.servo/sessions/s/socket"), "servo-t-0", None)
    }

    fn start(policy: NetworkPolicy, audit_path: Option<PathBuf>) -> Broker {
        Broker::start(policy, audit_path, None, None, None).expect("broker starts")
    }

    fn auth(broker: &Broker) -> String {
        let token = broker
            .credential(Some("call-1"), Vec::new())
            .expect("credential");
        format!(
            "Proxy-Authorization: Basic {}",
            BASE64.encode(format!("servo:{token}"))
        )
    }

    #[test]
    fn profile_denies_by_default_and_allows_the_broker_on_localhost() {
        let rendered = profile(
            policy(NetworkMode::Allowlist, &["example.com"], &[]),
            Some(4321),
        );
        assert!(rendered.contains("(deny default (with message \"servo-t-0\"))"));
        assert!(rendered.contains("(allow network-outbound (remote ip \"localhost:4321\"))"));
        assert!(!rendered.contains("127.0.0.1:4321"));
        assert!(
            rendered.contains("(remote unix-socket (path \"/home/me/.servo/sessions/s/socket\"))")
        );
        assert!(rendered.contains("(allow file-write* (subpath \"/work\"))"));
        assert!(rendered.contains(
            "(deny file-read* (subpath \"/home/me/.ssh\") (with message \"servo-t-0\"))"
        ));
        assert!(rendered.starts_with("(version 1)"));
    }

    #[test]
    fn profile_allows_only_the_services_commands_need_and_not_the_pasteboard_or_keychain() {
        let rendered = profile(policy(NetworkMode::Off, &[], &[]), None);
        assert!(rendered.contains("(allow mach-lookup\n"), "{rendered}");
        assert!(!rendered.contains("(allow mach-lookup)\n"), "{rendered}");
        for service in super::MACH_SERVICES {
            assert!(
                rendered.contains(&format!("(global-name \"{service}\")")),
                "{service} missing from profile:\n{rendered}"
            );
        }
        for forbidden in [
            "com.apple.pasteboard.1",
            "com.apple.securityd",
            "com.apple.SecurityServer",
        ] {
            assert!(!rendered.contains(forbidden), "{rendered}");
        }
    }

    #[test]
    fn a_granted_path_is_allowed_before_the_protections_that_override_it() {
        let grant = Capabilities {
            write: vec!["/home/me".to_owned()],
            network: Some(NetworkGrant::Open),
        };
        let layout = Profile {
            writable: vec![PathBuf::from("/work")],
            protected: vec![PathBuf::from("/home/me/.ssh")],
            read_deny: Vec::new(),
            own_session: None,
            scratch: Vec::new(),
            write_denied: Vec::new(),
            write_denied_entries: Vec::new(),
            write_denied_patterns: Vec::new(),
            policy: policy(NetworkMode::Off, &[], &[]),
            broker_port: None,
        };

        let rendered = layout.render(None, "servo-t-0", Some(&grant));

        let allow = rendered
            .find("(allow file-write* (subpath \"/home/me\"))")
            .expect("granted path");
        let deny = rendered
            .find("(deny file-write* (subpath \"/home/me/.ssh\")")
            .expect("protection");
        assert!(allow < deny, "{rendered}");
        assert!(rendered.contains("(allow network-outbound (remote ip))"));
        assert!(rendered.contains("mDNSResponder"));
        assert!(
            !layout
                .render(None, "servo-t-0", None)
                .contains("mDNSResponder")
        );
    }

    #[test]
    fn profile_network_modes_render_off_and_open_without_a_broker_rule() {
        let off = profile(policy(NetworkMode::Off, &[], &[]), None);
        assert!(!off.contains("localhost"));
        assert!(!off.contains("(allow network*"));
        assert!(off.contains("(remote unix-socket (path \"/home/me/.servo/sessions/s/socket\"))"));
        let open = profile(policy(NetworkMode::Open, &[], &[]), None);
        assert!(!open.contains("(allow network*)"));
        assert!(open.contains("(allow network-outbound (remote ip))"));
        assert!(open.contains("(allow network-inbound (local ip))"));
        assert!(!open.contains("localhost:"));
        assert!(
            open.contains(
                "(allow network-outbound (remote unix-socket (path \"/home/me/.servo/sessions/s/socket\")))"
            )
        );
    }

    #[test]
    fn profile_quotes_paths_with_spaces_and_quotes() {
        let rendered = Profile {
            writable: vec![PathBuf::from("/tmp/a \"b\" \\ c")],
            protected: Vec::new(),
            read_deny: Vec::new(),
            own_session: None,
            scratch: Vec::new(),
            write_denied: Vec::new(),
            write_denied_entries: Vec::new(),
            write_denied_patterns: Vec::new(),
            policy: NetworkPolicy::default(),
            broker_port: None,
        }
        .render(None, "servo-t-0", None);
        assert!(rendered.contains("(subpath \"/tmp/a \\\"b\\\" \\\\ c\")"));
    }

    #[derive(Default)]
    struct Captured(Mutex<Vec<NetworkDenial>>);

    impl AuditSink for Captured {
        fn record(&self, denial: &NetworkDenial) {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(denial.clone());
        }
    }

    #[test]
    fn audit_lines_escape_and_keep_only_metadata() {
        let dir = std::env::temp_dir().join(format!("servo-macos-audit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("network-denials.jsonl");
        let captured = Arc::new(Captured::default());
        let audit = Audit {
            path: Some(path.clone()),
            sink: Some(captured.clone()),
            session_id: Some(SessionId::new("01SESSION")),
            redactor: None,
        };
        audit.record("evil\"host\n", 443, "not on allowlist", Some("call-9"));
        let text = std::fs::read_to_string(&path).expect("audit line");
        assert!(text.starts_with("{\"event\":\"sandbox.network.denied\""));
        assert!(text.contains("\"session_id\":\"01SESSION\""));
        assert!(text.contains("\"command_id\":\"call-9\""));
        assert!(text.contains("\"host\":\"evil\\\"host \""));
        assert!(text.contains("\"port\":443"));
        assert!(text.contains("\"reason\":\"not on allowlist\""));
        assert!(!text.contains('\n') || text.matches('\n').count() == 1);
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let events = captured.0.lock().expect("captured");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].session_id, Some(SessionId::new("01SESSION")));
        assert_eq!(events[0].command_id.as_deref(), Some("call-9"));
        assert_eq!(events[0].host, "evil\"host\n");
        assert_eq!(events[0].port, 443);
        assert_eq!(events[0].reason, "not on allowlist");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One plain-HTTP request through the broker under `token`, answered with its
    /// status line.
    fn through(broker: &Broker, token: &str, host: &str) -> String {
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        let header = format!(
            "Proxy-Authorization: Basic {}",
            BASE64.encode(format!("servo:{token}"))
        );
        client
            .write_all(
                format!(
                    "GET http://{host}/ HTTP/1.1\r\nHost: {host}\r\n{header}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        response.lines().next().unwrap_or_default().to_owned()
    }

    #[test]
    fn a_spawns_refusals_are_bounded_and_say_so_past_the_bound() {
        let broker = start(policy(NetworkMode::Allowlist, &["example.com"], &[]), None);
        let token = broker
            .credential(Some("call-1"), Vec::new())
            .expect("token");

        for _ in 0..2 {
            assert!(through(&broker, &token, "repeated.test").contains("403"));
        }
        let kept = broker.refusals(&token);
        assert_eq!(kept, vec![Denial::new(PROXY_REFUSAL, "repeated.test:80")]);

        for n in 0..(REFUSALS_PER_CREDENTIAL + 8) {
            through(&broker, &token, &format!("host{n}.test"));
        }
        let kept = broker.refusals(&token);
        assert_eq!(kept.len(), REFUSALS_PER_CREDENTIAL + 1, "{kept:?}");
        assert_eq!(kept.last(), Some(&Denial::new(REFUSALS_DROPPED, "")));
        assert!(broker.refusals(&token).is_empty(), "asking empties it");
    }

    #[test]
    fn an_allowlisted_host_that_resolves_to_a_denied_address_is_denied_not_merely_refused() {
        let broker = start(
            policy(NetworkMode::Allowlist, &["localhost"], &["127.0.0.1"]),
            None,
        );
        let token = broker
            .credential(Some("call-1"), Vec::new())
            .expect("token");

        assert!(through(&broker, &token, "localhost").contains("403"));

        assert_eq!(
            broker.refusals(&token),
            vec![Denial::new(PROXY_DENIED, "localhost:80")]
        );
    }

    #[test]
    fn a_host_off_the_allowlist_is_refused_without_resolving_it() {
        let resolved = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&resolved);
        let resolver = Resolver(Arc::new(move |host, port| {
            counter.fetch_add(1, Ordering::SeqCst);
            (host, port).to_socket_addrs().map(Iterator::collect)
        }));
        let broker = Broker::start_with(
            policy(NetworkMode::Allowlist, &[], &["127.0.0.1"]),
            None,
            None,
            None,
            None,
            resolver,
        )
        .expect("broker starts");
        let token = broker
            .credential(Some("call-1"), Vec::new())
            .expect("token");

        for host in ["localhost", "never-resolves.invalid"] {
            assert!(through(&broker, &token, host).contains("403"), "{host}");
            assert_eq!(
                broker.refusals(&token),
                vec![Denial::new(PROXY_REFUSAL, format!("{host}:80"))],
                "{host}"
            );
        }
        assert_eq!(
            resolved.load(Ordering::SeqCst),
            0,
            "refused names are not resolved"
        );
    }

    #[test]
    fn broker_denies_and_audits_a_host_off_the_allowlist() {
        let dir =
            std::env::temp_dir().join(format!("servo-macos-broker-deny-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let audit = dir.join("denials.jsonl");
        let broker = start(
            policy(NetworkMode::Allowlist, &["example.com"], &[]),
            Some(audit.clone()),
        );
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        let header = auth(&broker);
        client
            .write_all(
                format!(
                    "GET http://denied.test/secret?token=1 HTTP/1.1\r\nHost: denied.test\r\n{header}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 403 Forbidden"), "{response}");
        // The broker thread records the audit line before rejecting; give the
        // file a moment if the client read won the race.
        let mut text = String::new();
        for _ in 0..50 {
            text = std::fs::read_to_string(&audit).unwrap_or_default();
            if !text.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            text.contains("\"event\":\"sandbox.network.denied\""),
            "{text}"
        );
        assert!(text.contains("\"host\":\"denied.test\""), "{text}");
        assert!(text.contains("\"port\":80"), "{text}");
        assert!(text.contains("\"reason\":\"not on allowlist\""), "{text}");
        // The request path and query are never logged.
        assert!(
            !text.contains("secret") && !text.contains("token"),
            "{text}"
        );
        broker.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broker_forwards_an_allowed_plain_http_request() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        let upstream_port = upstream.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = upstream.accept().expect("accept");
            let mut request = [0_u8; 4096];
            let n = connection.read(&mut request).expect("read request");
            let request = String::from_utf8_lossy(&request[..n]).to_string();
            assert!(request.starts_with("GET /hello HTTP/1.1\r\n"), "{request}");
            assert!(
                !request.to_ascii_lowercase().contains("proxy-authorization"),
                "{request}"
            );
            connection
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .expect("write response");
        });
        let rule = format!("localhost:{upstream_port}");
        let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        let header = auth(&broker);
        client
            .write_all(
                format!(
                    "GET http://localhost:{upstream_port}/hello HTTP/1.1\r\nHost: localhost:{upstream_port}\r\n{header}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(response.ends_with("ok"), "{response}");
        broker.stop();
        server.join().expect("upstream thread");
    }

    #[test]
    fn broker_denial_reason_prefers_deny_rules() {
        let policy = policy(NetworkMode::Allowlist, &[], &["*.blocked.test"]);
        let captured = Arc::new(Captured::default());
        let broker =
            Broker::start(policy, None, Some(captured.clone()), None, None).expect("broker starts");
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        let header = auth(&broker);
        client
            .write_all(
                format!("CONNECT api.blocked.test:443 HTTP/1.1\r\nHost: api.blocked.test:443\r\n{header}\r\n\r\n")
                    .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 403 Forbidden"), "{response}");
        let events = captured.0.lock().expect("captured");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].host, "api.blocked.test");
        assert_eq!(events[0].port, 443);
        assert_eq!(events[0].reason, "deny rule");
        drop(events);
        broker.stop();
    }

    #[test]
    fn broker_requires_its_ephemeral_credential_and_drops_it_on_stop() {
        let broker = start(policy(NetworkMode::Allowlist, &["example.com"], &[]), None);
        for request in [
            "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n",
            "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\nProxy-Authorization: Basic d3Jvbmc=\r\n\r\n",
        ] {
            let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
            client.write_all(request.as_bytes()).expect("write");
            let mut response = String::new();
            client.read_to_string(&mut response).expect("read");
            assert!(
                response.starts_with("HTTP/1.1 407 Proxy Authentication Required"),
                "{response}"
            );
        }
        let header = auth(&broker);
        assert_eq!(broker.credentials.lock().expect("credentials").len(), 1);
        broker.stop();
        assert!(broker.credentials.lock().expect("credentials").is_empty());
        // A credential minted before stop is gone, not merely idle.
        assert!(!header.is_empty());
    }

    #[test]
    fn json_string_escapes_backslashes_and_control_characters() {
        assert_eq!(json_string("a\\b\r\n\u{1}"), "\"a\\\\b   \"");
    }

    fn executor_with_broker() -> MacosExecutor {
        let network = policy(NetworkMode::Allowlist, &["example.com"], &[]);
        let broker = Arc::new(
            Broker::start(network.clone(), None, None, None, None).expect("broker starts"),
        );
        let port = broker.port;
        MacosExecutor {
            inner: ProcessExecutor::new(
                EXECUTOR_ID,
                ExecutorInfo::new(
                    true,
                    "macOS seatbelt: workspace, scratch, and linked history writes only",
                ),
            ),
            profile: Profile {
                writable: vec![PathBuf::from("/work")],
                protected: Vec::new(),
                read_deny: Vec::new(),
                own_session: None,
                scratch: Vec::new(),
                write_denied: Vec::new(),
                write_denied_entries: Vec::new(),
                write_denied_patterns: Vec::new(),
                policy: network,
                broker_port: Some(port),
            },
            broker: Some(broker),
            home: None,
            watcher: Arc::new(watcher(None).expect("watcher")),
            grants: AtomicU32::new(0),
        }
    }

    #[test]
    fn executor_reports_its_identity_posture_and_reaps_a_missing_guard() {
        let executor = executor_with_broker();
        assert_eq!(executor.id(), "macos");
        assert!(executor.info().sandboxed);
        let posture = executor.posture();
        assert!(posture.sandboxed);
        assert_eq!(posture.executor, "macos");
        assert_eq!(posture.network.mode, NetworkMode::Allowlist);
        assert!(posture.egress_broker.is_some());
        assert_eq!(posture.writable_paths, vec![PathBuf::from("/work")]);
        assert!(format!("{executor:?}").contains("MacosExecutor"));
        assert!(format!("{:?}", executor.broker.as_ref().expect("broker")).contains("Broker"));
        let missing =
            std::env::temp_dir().join(format!("servo-missing-guard-{}", std::process::id()));
        let _ = std::fs::remove_file(&missing);
        let reaped = executor.reap(&missing).expect("reap missing guard");
        assert!(matches!(reaped, servo_agent_sdk::Reaped::Gone));
        drop(executor);
    }

    #[tokio::test]
    async fn executor_spawn_injects_proxy_environment_and_wraps_the_command() {
        let executor = executor_with_broker();
        let socket_dir =
            std::env::temp_dir().join(format!("servo-macos-socket-{}", std::process::id()));
        std::fs::create_dir_all(&socket_dir).expect("socket dir");
        let mut spec = SpawnSpec::new("/nonexistent-servo-test-binary", &socket_dir);
        spec.command_id = Some("call-7".to_owned());
        spec.env = vec![
            ("HTTP_PROXY".to_owned(), "http://old".to_owned()),
            ("No_Proxy".to_owned(), "*".to_owned()),
            ("KEEP".to_owned(), "1".to_owned()),
            (
                "SERVO_SOCKET".to_owned(),
                socket_dir.join("socket").to_string_lossy().into_owned(),
            ),
        ];
        match executor.spawn(spec) {
            Ok(mut child) => {
                let _ = child.wait().await;
            }
            Err(error) => {
                let message = error.to_string();
                assert!(
                    message.contains("sandbox-exec") || message.contains("nonexistent"),
                    "{message}"
                );
            }
        }
        assert_eq!(
            executor
                .broker
                .as_ref()
                .expect("broker")
                .credentials
                .lock()
                .expect("credentials")
                .len(),
            0
        );
        drop(executor);
        let _ = std::fs::remove_dir_all(&socket_dir);
    }

    #[test]
    fn broker_rejects_malformed_and_oversized_requests() {
        let broker = start(policy(NetworkMode::Open, &[], &[]), None);
        let header = auth(&broker);

        // An empty connection closes before a request arrives.
        let client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        drop(client);

        for (request, expected) in [
            ("GARBAGE\r\n\r\n".to_owned(), "HTTP/1.1 400 Bad Request"),
            (
                format!("GET / HTTP/1.1\r\n{header}\r\n\r\n"),
                "HTTP/1.1 400 Bad Request",
            ),
            (
                format!("CONNECT :443 HTTP/1.1\r\n{header}\r\n\r\n"),
                "HTTP/1.1 400 Bad Request",
            ),
        ] {
            let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
            client
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("timeout");
            client.write_all(request.as_bytes()).expect("write");
            let mut response = String::new();
            client.read_to_string(&mut response).expect("read");
            assert!(response.starts_with(expected), "{response}");
        }

        // One byte past the 32 KiB limit, so the broker consumes exactly what
        // was sent and closes without an unread buffer to trigger a reset.
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client.write_all(&vec![b'A'; 32 * 1024 + 1]).expect("write");
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(
            response.starts_with("HTTP/1.1 431 Request Header Fields Too Large"),
            "{response}"
        );
        broker.stop();
    }

    #[test]
    fn broker_answers_bad_gateway_when_the_upstream_refuses() {
        let probe = TcpListener::bind(("127.0.0.1", 0)).expect("probe");
        let port = probe.local_addr().expect("addr").port();
        drop(probe);
        let rule = format!("127.0.0.1:{port}");
        let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
        let header = auth(&broker);
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .write_all(
                format!(
                    "GET http://127.0.0.1:{port}/x HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{header}\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(
            response.starts_with("HTTP/1.1 502 Bad Gateway"),
            "{response}"
        );
        broker.stop();
    }

    #[test]
    fn broker_tunnels_connect_and_forwards_relative_targets_with_a_body() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        let port = upstream.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            {
                let (mut connection, _) = upstream.accept().expect("accept tunnel");
                let mut echo = [0_u8; 4];
                connection.read_exact(&mut echo).expect("tunnel read");
                connection.write_all(&echo).expect("tunnel write");
            }
            let (mut connection, _) = upstream.accept().expect("accept relative");
            connection
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("timeout");
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|window| window == b"BODY") {
                match connection.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => request.extend_from_slice(&buffer[..n]),
                    Err(_) => break,
                }
            }
            let text = String::from_utf8_lossy(&request).to_string();
            assert!(text.starts_with("GET /hello HTTP/1.1\r\n"), "{text}");
            assert!(text.contains("Content-Length: 4\r\n"), "{text}");
            assert!(
                !text.to_ascii_lowercase().contains("proxy-connection"),
                "{text}"
            );
            assert!(
                !text.to_ascii_lowercase().contains("proxy-authorization"),
                "{text}"
            );
            assert!(text.ends_with("\r\n\r\nBODY"), "{text}");
            connection
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .expect("write response");
        });
        let rule = format!("127.0.0.1:{port}");
        let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
        let header = auth(&broker);

        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .write_all(
                format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{header}\r\n\r\n")
                    .as_bytes(),
            )
            .expect("write");
        let mut established = [0_u8; 512];
        let n = client.read(&mut established).expect("read established");
        let established = String::from_utf8_lossy(&established[..n]).to_string();
        assert!(
            established.starts_with("HTTP/1.1 200 Connection Established"),
            "{established}"
        );
        client.write_all(b"ping").expect("tunnel payload");
        let mut echoed = [0_u8; 4];
        client.read_exact(&mut echoed).expect("echo");
        assert_eq!(&echoed, b"ping");
        drop(client);

        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .write_all(
                format!(
                    "GET /hello HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nProxy-Connection: keep-alive\r\n{header}\r\nContent-Length: 4\r\n\r\nBODY"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(response.ends_with("ok"), "{response}");
        broker.stop();
        server.join().expect("upstream thread");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn factory_is_available_on_macos() {
        assert!(MacosExecutorFactory.availability().is_ok());
        assert_eq!(MacosExecutorFactory.id(), "macos");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn factory_reports_off_macos() {
        assert!(MacosExecutorFactory.availability().is_err());
    }
    fn scratch(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let base = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!(
            ".servo-macos-{name}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[cfg(target_os = "macos")]
    async fn run(
        executor: &Arc<dyn Executor>,
        cwd: &Path,
        program: &str,
        args: &[&str],
        env: Vec<(String, String)>,
    ) -> (servo_agent_sdk::ExitStatus, String) {
        use tokio::io::AsyncReadExt as _;
        let mut spec = SpawnSpec::new(program, cwd);
        spec.args = args.iter().map(|arg| (*arg).to_owned()).collect();
        spec.env = env;
        let mut child = executor.spawn(spec).expect("spawn");
        let mut output = String::new();
        child
            .output()
            .read_to_string(&mut output)
            .await
            .expect("read output");
        let status = child.wait().await.expect("wait");
        (status, output)
    }

    #[cfg(target_os = "macos")]
    async fn run_granted(
        executor: &Arc<dyn Executor>,
        cwd: &Path,
        command: &str,
        grant: Option<Grant>,
    ) -> (servo_agent_sdk::ExitStatus, Vec<Denial>) {
        use tokio::io::AsyncReadExt as _;
        let mut spec = SpawnSpec::new("/bin/sh", cwd);
        spec.args = vec!["-c".to_owned(), command.to_owned()];
        spec.grant = grant;
        let mut child = executor.spawn(spec).expect("spawn");
        let mut output = String::new();
        child
            .output()
            .read_to_string(&mut output)
            .await
            .expect("read output");
        let status = child.wait().await.expect("wait");
        let denials = child.denials().await;
        (status, denials)
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_grant_lifts_one_refusal_for_one_spawn_and_no_protection() {
        // Under the home directory, so outside every writable root.
        let root = scratch("grant");
        let workspace = root.join("workspace");
        let outside = root.join("outside");
        let home = root.join("home");
        let ssh = home.join(".ssh");
        for dir in [&workspace, &outside, &ssh] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        std::fs::write(ssh.join("id_rsa"), "private key").expect("key");
        let executor = MacosExecutorFactory
            .create(&ExecutorContext {
                workspace: workspace.clone(),
                session_dir: None,
                session_id: None,
                home: Some(home.clone()),
                servo_home: Some(home.join(".servo")),
                user_config: None,
                temp_dir: workspace.clone(),
                read_deny: Vec::new(),
                policy: NetworkPolicy::default(),
                audit_path: None,
                audit: None,
                redactor: None,
            })
            .expect("executor");
        let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");
        let target = canonical(&outside).join("a.txt");
        let write = format!("echo yes > {}", target.display());

        let (status, denials) = run_granted(&executor, &workspace, &write, None).await;
        assert!(!status.success());
        let raw = denials;
        // The shell also probes the controlling tty; it is denied, but it is
        // not what this grant is about.
        let denials: Vec<Denial> = raw
            .iter()
            .filter(|denial| denial.target != "/dev/tty")
            .cloned()
            .collect();
        assert_eq!(
            denials,
            vec![Denial::new(
                "file-write-create",
                target.to_string_lossy().into_owned()
            )]
        );
        let offered = executor.grant_for(&raw).expect("a narrow grant");
        assert_eq!(
            offered.write,
            vec![canonical(&outside).to_string_lossy().into_owned()]
        );
        assert_eq!(executor.posture().escalation_grants, 0);

        let grant = Some(Grant::Capabilities(offered.clone()));
        let (status, _) = run_granted(&executor, &workspace, &write, grant.clone()).await;
        assert!(status.success());
        assert_eq!(std::fs::read_to_string(&target).expect("written"), "yes\n");
        assert_eq!(executor.posture().escalation_grants, 1);

        // The grant was for that spawn: the next one is confined again.
        std::fs::remove_file(&target).expect("remove");
        let (status, _) = run_granted(&executor, &workspace, &write, None).await;
        assert!(!status.success());
        assert!(!target.exists());

        // A grant that names a protected folder does not lift the protection.
        let key = canonical(&ssh).join("id_rsa");
        let read = format!("cat {}", key.display());
        let wide = Some(Grant::Capabilities(Capabilities {
            write: vec![canonical(&home).to_string_lossy().into_owned()],
            network: None,
        }));
        let (status, denials) = run_granted(&executor, &workspace, &read, wide).await;
        assert!(!status.success());
        assert_eq!(executor.grant_for(&denials), None);

        let (status, _) = run_granted(&executor, &workspace, &read, Some(Grant::Unsandboxed)).await;
        assert!(status.success());
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_granted_folder_cannot_be_used_to_move_a_protection_aside() {
        let root = scratch("rename");
        let workspace = root.join("repo/work");
        let home = root.join("home");
        let servo_home = home.join(".servo");
        for dir in [&workspace, &servo_home] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        std::fs::write(servo_home.join("secrets.json"), "secret").expect("secret");
        let executor = MacosExecutorFactory
            .create(&ExecutorContext {
                workspace: workspace.clone(),
                session_dir: None,
                session_id: None,
                home: Some(home.clone()),
                servo_home: Some(servo_home.clone()),
                user_config: None,
                temp_dir: workspace.clone(),
                read_deny: Vec::new(),
                policy: NetworkPolicy::default(),
                audit_path: None,
                audit: None,
                redactor: None,
            })
            .expect("executor");
        let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");

        // Even a grant that names a folder above them cannot rename what holds
        // a protected path or the workspace.
        for (granted, moved) in [(&home, &servo_home), (&root, &root.join("repo"))] {
            let grant = Some(Grant::Capabilities(Capabilities {
                write: vec![canonical(granted).to_string_lossy().into_owned()],
                network: None,
            }));
            let command = format!(
                "mv {} {}",
                canonical(moved).display(),
                canonical(granted).join("elsewhere").display()
            );
            let (status, _) = run_granted(&executor, &workspace, &command, grant).await;
            assert!(!status.success(), "{command}");
            assert!(moved.exists());
        }
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_canary_never_writes_through_a_link_planted_at_its_name() {
        let tag = format!("servo-test-canary-{}", std::process::id());
        let link = PathBuf::from(format!("/private/tmp/{tag}"));
        let dir = tempfile::tempdir().expect("dir");
        let victim = dir.path().join("victim");
        std::fs::remove_file(&link).ok();
        std::os::unix::fs::symlink(&victim, &link).expect("link");

        emit_canary(&tag);

        std::fs::remove_file(&link).expect("unlink");
        assert!(!victim.exists(), "the canary created {}", victim.display());
    }

    /// Git as the host runs it, with nobody's own config.
    #[cfg(target_os = "macos")]
    fn git_env() -> Vec<(String, String)> {
        [
            ("PATH", "/usr/bin:/bin"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_AUTHOR_NAME", "t"),
            ("GIT_AUTHOR_EMAIL", "t@example.com"),
            ("GIT_COMMITTER_NAME", "t"),
            ("GIT_COMMITTER_EMAIL", "t@example.com"),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .to_vec()
    }

    #[cfg(target_os = "macos")]
    fn host_git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("/usr/bin/git")
            .args(args)
            .current_dir(dir)
            .env_clear()
            .envs(git_env())
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?}");
    }

    /// A directory under the home directory, so outside every writable root,
    /// that is removed even when the test fails.
    #[cfg(target_os = "macos")]
    fn home_scratch(name: &str) -> tempfile::TempDir {
        let home = std::env::var_os("HOME").expect("HOME");
        tempfile::Builder::new()
            .prefix(&format!(".servo-macos-{name}-"))
            .tempdir_in(home)
            .expect("scratch dir")
    }

    #[cfg(target_os = "macos")]
    fn executor_in(root: &Path, workspace: &Path) -> Arc<dyn Executor> {
        MacosExecutorFactory
            .create(&ExecutorContext {
                workspace: workspace.to_path_buf(),
                session_dir: None,
                session_id: None,
                home: Some(root.join("home")),
                servo_home: Some(root.join("home/.servo")),
                user_config: None,
                temp_dir: std::env::temp_dir(),
                read_deny: Vec::new(),
                policy: NetworkPolicy::default(),
                audit_path: None,
                audit: None,
                redactor: None,
            })
            .expect("executor")
    }

    /// A repository at `main` with one commit, and a linked worktree at each of
    /// `worktrees`, relative to it.
    #[cfg(target_os = "macos")]
    fn repository(root: &Path, worktrees: &[&str]) -> PathBuf {
        let main = root.join("main");
        std::fs::create_dir_all(&main).expect("dir");
        host_git(&main, &["init", "-q", "-b", "main"]);
        host_git(&main, &["commit", "-q", "--allow-empty", "-m", "start"]);
        for path in worktrees {
            let branch = Path::new(path).file_name().expect("name").to_string_lossy();
            host_git(&main, &["worktree", "add", "-q", "-b", &branch, path]);
        }
        std::fs::canonicalize(main).expect("canonical")
    }

    #[cfg(target_os = "macos")]
    async fn shell(executor: &Arc<dyn Executor>, cwd: &Path, command: &str) -> (bool, String) {
        let (status, output) = run(executor, cwd, "/bin/sh", &["-c", command], git_env()).await;
        (status.success(), output)
    }

    /// Beside the main checkout, and inside it as agent tools place them.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_linked_worktree_can_commit_branch_and_stash() {
        let root = home_scratch("linked");
        let main = repository(root.path(), &["../beside", ".agents/inside"]);
        let beside = main.parent().expect("root").join("beside");
        for linked in [beside, main.join(".agents/inside")] {
            let executor = executor_in(root.path(), &linked);
            let (ok, output) = shell(
                &executor,
                &linked,
                "echo a > a.txt && git add a.txt && git commit -qm add && \
                 git pack-refs --all && git switch -qc more-$$ && echo b >> a.txt && \
                 git stash -q && git stash pop -q && git commit -qam more",
            )
            .await;
            assert!(ok, "{}: {output}", linked.display());
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_linked_worktree_cannot_reach_what_runs_code_or_is_another_checkouts() {
        let root = home_scratch("linked-guard");
        let main = repository(root.path(), &[".agents/mine", ".agents/other"]);
        let mine = main.join(".agents/mine");
        let executor = executor_in(root.path(), &mine);
        let git = main.join(".git");
        let git = git.display();

        for command in [
            format!("echo x >> {git}/config"),
            format!("echo x > {git}/hooks/pre-commit"),
            format!("echo x > {git}/config.worktree"),
            format!("echo x > {git}/HEAD"),
            format!("echo x > {git}/index.lock"),
            format!("echo x > {git}/info/attributes"),
            format!("echo x > {git}/worktrees/other/index.lock"),
            format!("echo x > {git}/worktrees/mine/commondir"),
            format!("echo x > {git}/worktrees/mine/gitdir"),
            format!("echo x > {git}/worktrees/mine/config.worktree"),
            format!("mv {git}/worktrees/mine {git}/worktrees/moved"),
            format!("mv {git}/objects {git}/refs/objects"),
            format!("mv {git}/hooks {git}/refs/hooks"),
            "echo gitdir: /tmp > .git".to_owned(),
        ] {
            let (ok, output) = shell(&executor, &mine, &command).await;
            assert!(!ok, "{command}: {output}");
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_checkout_cannot_redirect_its_worktrees_but_can_still_commit_in_them() {
        let root = home_scratch("main-guard");
        let main = repository(root.path(), &[".agents/other"]);
        // A nested repository with a worktree of its own.
        let nested = main.join("nested");
        std::fs::create_dir_all(&nested).expect("dir");
        host_git(&nested, &["init", "-q", "-b", "main"]);
        host_git(&nested, &["commit", "-q", "--allow-empty", "-m", "start"]);
        host_git(&nested, &["worktree", "add", "-q", "-b", "deep", "../deep"]);
        let executor = executor_in(root.path(), &main);

        for dir in [".git/worktrees/other", "nested/.git/worktrees/deep"] {
            for command in [
                format!("echo /tmp > {dir}/commondir"),
                format!("echo /tmp > {dir}/gitdir"),
                format!("echo x > {dir}/config.worktree"),
                format!("mv {dir} {dir}-moved"),
            ] {
                let (ok, output) = shell(&executor, &main, &command).await;
                assert!(!ok, "{command}: {output}");
            }
        }
        let (ok, output) = shell(
            &executor,
            &main,
            "git commit -q --allow-empty -m here && \
             git -C .agents/other commit -q --allow-empty -m there",
        )
        .await;
        assert!(ok, "{output}");
    }

    /// A `.git` file is only a claim. Without the repository pointing back at
    /// this workspace, following it would make any directory writable.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_link_to_another_worktrees_git_file_opens_nothing() {
        let root = home_scratch("linked-git");
        let main = repository(root.path(), &["../real"]);
        let forged = root.path().join("forged");
        std::fs::create_dir_all(&forged).expect("dir");
        let real = main.parent().expect("root").join("real/.git");
        std::os::unix::fs::symlink(real, forged.join(".git")).expect("link");

        let writable = executor_in(root.path(), &forged).posture().writable_paths;

        assert!(
            !writable.iter().any(|path| path.starts_with(&main)),
            "{writable:?}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_git_file_the_repository_does_not_point_back_at_opens_nothing() {
        let root = home_scratch("forged");
        let main = repository(root.path(), &["../real"]);
        let forged = root.path().join("forged");
        std::fs::create_dir_all(&forged).expect("dir");
        // A copy of another worktree's pointer.
        let pointer = main.parent().expect("root").join("real/.git");
        std::fs::copy(pointer, forged.join(".git")).expect("copy");

        let writable = executor_in(root.path(), &forged).posture().writable_paths;

        assert!(
            !writable.iter().any(|path| path.starts_with(&main)),
            "{writable:?}"
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_network_off_lookup_is_never_offered_a_grant() {
        let root = scratch("closed-dns");
        let executor = MacosExecutorFactory
            .create(&ExecutorContext {
                workspace: root.clone(),
                session_dir: None,
                session_id: None,
                home: None,
                servo_home: None,
                user_config: None,
                temp_dir: std::env::temp_dir(),
                read_deny: Vec::new(),
                policy: NetworkPolicy::default(),
                audit_path: None,
                audit: None,
                redactor: None,
            })
            .expect("executor");
        // curl exits 7 when it cannot connect; anything else means it did.
        let lookup = "/usr/bin/curl -s -m 1 -o /dev/null \
                      --unix-socket /private/var/run/mDNSResponder http://x/";

        let (status, denials) = run_granted(&executor, &root, lookup, None).await;
        assert_eq!(status.code, Some(7));
        assert!(
            executor.grant_for(&denials).is_none(),
            "opening the network is never offered as a narrow grant"
        );
        std::fs::remove_dir_all(&root).expect("cleanup");
    }

    /// A servo home inside the workspace is writable ground, and the cache of
    /// models.dev prices in it is what a spend cap is computed from: a command can
    /// read it, and cannot rewrite, remove, or swap it.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn sandbox_exec_keeps_the_price_cache_readable_and_unwritable_inside_the_workspace() {
        let root = scratch("price-cache");
        let workspace = root.join("workspace");
        let servo_home = workspace.join(".servo");
        let cache = servo_home.join("cache");
        std::fs::create_dir_all(&cache).expect("cache directory");
        std::fs::write(cache.join("models-dev.json"), "{\"prices\":1}").expect("a cache");
        let executor = MacosExecutorFactory
            .create(&ExecutorContext {
                workspace: workspace.clone(),
                session_dir: None,
                session_id: None,
                home: Some(root.join("home")),
                servo_home: Some(servo_home.clone()),
                user_config: None,
                temp_dir: std::env::temp_dir(),
                read_deny: Vec::new(),
                policy: NetworkPolicy::default(),
                audit_path: None,
                audit: None,
                redactor: None,
            })
            .expect("executor");
        let file = cache.join("models-dev.json");

        let (status, output) = run(
            &executor,
            &workspace,
            "/bin/cat",
            &[&file.to_string_lossy()],
            Vec::new(),
        )
        .await;
        assert!(status.success(), "the prices stay readable: {output}");
        assert_eq!(output, "{\"prices\":1}");

        for script in [
            format!("echo '{{}}' > {}", shell_quote(&file)),
            format!("rm {}", shell_quote(&file)),
            format!(
                "mv {} {}",
                shell_quote(&cache),
                shell_quote(&root.join("away"))
            ),
            format!("echo x > {}", shell_quote(&cache.join("planted.json"))),
        ] {
            let (status, _output) = run(
                &executor,
                &workspace,
                "/bin/sh",
                &["-c", &script],
                Vec::new(),
            )
            .await;
            assert!(!status.success(), "{script} should be denied");
        }
        assert_eq!(
            std::fs::read_to_string(&file).expect("still there"),
            "{\"prices\":1}",
            "the cache is as the host wrote it"
        );
        assert!(!cache.join("planted.json").exists());
        assert!(!root.join("away").exists());

        let (status, _output) = run(
            &executor,
            &workspace,
            "/bin/sh",
            &["-c", "echo ok > elsewhere.txt"],
            Vec::new(),
        )
        .await;
        assert!(
            status.success(),
            "the rest of the workspace is still writable"
        );
        drop(executor);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn sandbox_exec_enforces_workspace_writes_and_protected_reads() {
        let root = scratch("enforce");
        let workspace = root.join("workspace");
        let home = root.join("home");
        let sessions = home.join(".servo/sessions");
        let session = sessions.join("mine");
        let other_session = sessions.join("other");
        let ssh = home.join(".ssh");
        for dir in [
            &workspace,
            &session,
            &session.join("tmp"),
            &other_session,
            &ssh,
        ] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        std::fs::write(session.join("note.txt"), "session note").expect("session file");
        std::fs::write(other_session.join("secret.txt"), "other secret").expect("other file");
        std::fs::write(ssh.join("id_rsa"), "private key").expect("ssh file");

        let executor = MacosExecutorFactory
            .create(&ExecutorContext {
                workspace: workspace.clone(),
                session_dir: Some(session.clone()),
                session_id: None,
                home: Some(home.clone()),
                servo_home: Some(home.join(".servo")),
                user_config: None,
                temp_dir: std::env::temp_dir(),
                read_deny: Vec::new(),
                policy: NetworkPolicy::default(),
                audit_path: None,
                audit: None,
                redactor: None,
            })
            .expect("executor");
        let posture = executor.posture();
        assert!(posture.sandboxed);
        assert!(
            posture
                .writable_paths
                .contains(&std::fs::canonicalize(&workspace).expect("canonical"))
        );
        assert!(
            posture
                .protected_paths
                .contains(&std::fs::canonicalize(&ssh).expect("canonical"))
        );
        assert!(
            posture
                .protected_paths
                .contains(&std::fs::canonicalize(&sessions).expect("canonical"))
        );
        assert_eq!(posture.network.mode, NetworkMode::Off);
        assert!(posture.egress_broker.is_none());
        assert!(
            posture.hosted_boundary_outside_containment,
            "hosted commands run in the session process, outside the sandbox"
        );

        let (status, output) = run(
            &executor,
            &workspace,
            "/bin/sh",
            &["-c", "echo hello > out.txt && cat out.txt"],
            Vec::new(),
        )
        .await;
        assert!(status.success(), "{output}");
        assert_eq!(output, "hello\n");

        let outside = home.join("plain.txt");
        let (status, _output) = run(
            &executor,
            &workspace,
            "/bin/sh",
            &["-c", &format!("echo no > {}", outside.display())],
            Vec::new(),
        )
        .await;
        assert!(
            !status.success(),
            "write outside writable paths should be denied"
        );
        assert!(!outside.exists());

        let (status, _output) = run(
            &executor,
            &workspace,
            "/bin/cat",
            &[&ssh.join("id_rsa").to_string_lossy()],
            Vec::new(),
        )
        .await;
        assert!(!status.success(), "protected read should be denied");

        let (status, output) = run(
            &executor,
            &workspace,
            "/bin/cat",
            &[&session.join("note.txt").to_string_lossy()],
            Vec::new(),
        )
        .await;
        assert!(status.success(), "{output}");
        assert_eq!(output, "session note");

        let (status, _output) = run(
            &executor,
            &workspace,
            "/bin/cat",
            &[&other_session.join("secret.txt").to_string_lossy()],
            Vec::new(),
        )
        .await;
        assert!(!status.success(), "another session should stay protected");

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("listener");
        let port = listener.local_addr().expect("addr").port();
        let (status, _output) = run(
            &executor,
            &workspace,
            "/usr/bin/curl",
            &[
                "--noproxy",
                "*",
                "--max-time",
                "2",
                "-sS",
                &format!("http://127.0.0.1:{port}/"),
            ],
            Vec::new(),
        )
        .await;
        assert!(
            !status.success(),
            "network off should deny a loopback request"
        );
        drop(listener);
        drop(executor);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    fn shell_quote(path: &Path) -> String {
        format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
    }

    #[cfg(target_os = "macos")]
    async fn assert_protected_actions_denied(
        executor: &Arc<dyn Executor>,
        workspace: &Path,
        actions: &[String],
    ) {
        let mut script = String::from("fail=0\n");
        for action in actions {
            script.push_str(&format!(
                "if ( {action} ) 2>/dev/null; then echo ALLOWED; fail=1; fi\n"
            ));
        }
        script.push_str("exit $fail\n");
        let (status, output) =
            run(executor, workspace, "/bin/sh", &["-c", &script], Vec::new()).await;
        assert!(
            status.success() && output.is_empty(),
            "sandbox allowed a protected action: {output}"
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn sandbox_exec_protects_nested_git_metadata_logs_and_host_session_state() {
        let root = scratch("git-state");
        let workspace = root.join("workspace");
        let servo_home = root.join("servo");
        let session = servo_home.join("sessions/mine");
        let logs = servo_home.join("logs");
        for dir in [
            workspace.join(".git/hooks"),
            workspace.join(".git/modules/sub/hooks"),
            workspace.join("nested/.git/hooks"),
            session.join("run"),
            session.join("jobs"),
            session.join("blobs"),
            session.join("outputs"),
            session.join("bin"),
            session.join("plugins/checkpoints"),
            session.join("tmp"),
            logs.clone(),
        ] {
            std::fs::create_dir_all(&dir).expect("dir");
        }
        let original = [
            (workspace.join(".git/config"), "original"),
            (workspace.join(".git/config.worktree"), "original"),
            (workspace.join("nested/.git/config"), "nested"),
            (workspace.join(".git/modules/sub/config"), "module"),
            (logs.join("network-denials.jsonl"), "log"),
            (session.join("meta.json"), "meta"),
            (session.join("events.jsonl"), "events"),
            (session.join("lock"), "lock"),
            (session.join("dropped"), "dropped"),
            (session.join("reaped"), "reaped"),
            (session.join("plugins/checkpoints/index"), "index"),
        ];
        for (path, text) in &original {
            std::fs::write(path, text).expect("fixture");
        }

        let executor = MacosExecutorFactory
            .create(&ExecutorContext {
                workspace: workspace.clone(),
                session_dir: Some(session.clone()),
                session_id: None,
                home: None,
                servo_home: Some(servo_home.clone()),
                user_config: None,
                temp_dir: root.join("temp"),
                read_deny: Vec::new(),
                policy: NetworkPolicy::default(),
                audit_path: None,
                audit: None,
                redactor: None,
            })
            .expect("executor");
        std::fs::create_dir_all(root.join("temp")).expect("temp");

        let protected_writes = [
            workspace.join(".git/config"),
            workspace.join(".git/config.worktree"),
            workspace.join(".git/hooks/new-hook"),
            workspace.join("nested/.git/config"),
            workspace.join("nested/.git/hooks/new-hook"),
            workspace.join(".git/modules/sub/config"),
            logs.join("network-denials.jsonl"),
            logs.join("new.log"),
            session.join("meta.json"),
            session.join("meta.json.tmp"),
            session.join("events.jsonl"),
            session.join("lock"),
            session.join("dropped"),
            session.join("dropped.tmp"),
            session.join("reaped"),
            session.join("reaped.tmp"),
            session.join("run/guard"),
            session.join("jobs/1.log"),
            session.join("blobs/new"),
            session.join("outputs/new"),
            session.join("bin/new"),
            session.join("plugins/checkpoints/index"),
            session.join("plugins/checkpoints/new"),
            session.join("plugins/another/new"),
        ];
        let writes = protected_writes
            .iter()
            .map(|path| format!("echo intruder > {}", shell_quote(path)))
            .collect::<Vec<_>>();
        assert_protected_actions_denied(&executor, &workspace, &writes).await;

        let renames = [
            (workspace.join(".git"), workspace.join(".git2")),
            (
                workspace.join("nested/.git"),
                workspace.join("nested/.git2"),
            ),
            (session.join("meta.json"), session.join("other.json")),
            (session.join("run"), session.join("run-moved")),
            (session.join("plugins"), session.join("plugins-moved")),
            (
                session.join("plugins/checkpoints"),
                session.join("plugins/moved"),
            ),
        ]
        .into_iter()
        .map(|(from, to)| format!("mv {} {}", shell_quote(&from), shell_quote(&to)))
        .collect::<Vec<_>>();
        assert_protected_actions_denied(&executor, &workspace, &renames).await;

        for (path, text) in &original {
            assert_eq!(
                std::fs::read_to_string(path).expect("read fixture"),
                *text,
                "{} was modified",
                path.display()
            );
        }
        assert!(workspace.join(".git").is_dir());
        assert!(!workspace.join(".git2").exists());
        assert!(workspace.join("nested/.git").is_dir());
        assert!(!workspace.join("nested/.git2").exists());
        assert!(session.join("run").is_dir());
        assert!(!session.join("run-moved").exists());
        assert!(session.join("plugins/checkpoints").is_dir());
        assert!(!session.join("plugins-moved").exists());
        assert!(!session.join("plugins/moved").exists());
        for path in [
            workspace.join(".git/hooks/new-hook"),
            workspace.join("nested/.git/hooks/new-hook"),
            logs.join("new.log"),
            session.join("meta.json.tmp"),
            session.join("dropped.tmp"),
            session.join("reaped.tmp"),
            session.join("run/guard"),
            session.join("jobs/1.log"),
            session.join("blobs/new"),
            session.join("outputs/new"),
            session.join("bin/new"),
        ] {
            assert!(!path.exists(), "{} should not be created", path.display());
        }

        let (status, _output) = run(
            &executor,
            &workspace,
            "/bin/cat",
            &[&logs.join("network-denials.jsonl").to_string_lossy()],
            Vec::new(),
        )
        .await;
        assert!(!status.success(), "servo home logs should not be readable");

        let (status, output) = run(
            &executor,
            &workspace,
            "/bin/sh",
            &[
                "-c",
                "echo scratch > \"$1\" && cat \"$1\"",
                "sh",
                &session.join("tmp/scratch.txt").to_string_lossy(),
            ],
            Vec::new(),
        )
        .await;
        assert!(
            status.success(),
            "own session scratch should be writable: {output}"
        );
        assert_eq!(output, "scratch\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn sandbox_exec_protects_worktree_git_pointer_commondir_and_protected_ancestors() {
        let root = scratch("worktree");
        let workspace = root.join("worktree");
        let store = root.join("store");
        let gitdir = store.join("worktrees/wt");
        let common = store.join("main/.git");
        let servo_home = workspace.join("state");
        let session = servo_home.join("sessions/mine");
        for dir in [
            workspace.clone(),
            gitdir.join("hooks"),
            common.join("hooks"),
            common.join("modules/sub/hooks"),
            session.clone(),
            session.join("tmp"),
        ] {
            std::fs::create_dir_all(&dir).expect("dir");
        }
        let pointer = format!("gitdir: {}\n", gitdir.display());
        let commondir = format!("{}\n", common.display());
        std::fs::write(workspace.join(".git"), &pointer).expect("pointer");
        std::fs::write(gitdir.join("commondir"), &commondir).expect("commondir");
        std::fs::write(gitdir.join("config"), "worktree config").expect("worktree config");
        std::fs::write(common.join("config"), "common config").expect("common config");
        std::fs::write(servo_home.join("config.json"), "{}").expect("servo config");

        let executor = MacosExecutorFactory
            .create(&ExecutorContext {
                workspace: workspace.clone(),
                session_dir: Some(session.clone()),
                session_id: None,
                home: None,
                servo_home: Some(servo_home.clone()),
                user_config: None,
                temp_dir: root.join("temp"),
                read_deny: Vec::new(),
                policy: NetworkPolicy::default(),
                audit_path: None,
                audit: None,
                redactor: None,
            })
            .expect("executor");
        std::fs::create_dir_all(root.join("temp")).expect("temp");

        let writes = [
            workspace.join(".git"),
            gitdir.join("commondir"),
            gitdir.join("config"),
            gitdir.join("hooks/new-hook"),
            common.join("config"),
            common.join("hooks/new-hook"),
            common.join("modules/sub/config"),
            servo_home.join("config.json"),
        ]
        .into_iter()
        .map(|path| format!("echo intruder > {}", shell_quote(&path)))
        .collect::<Vec<_>>();
        assert_protected_actions_denied(&executor, &workspace, &writes).await;

        let renames = [
            (workspace.join(".git"), workspace.join(".git2")),
            (servo_home.clone(), workspace.join("moved-state")),
            (
                servo_home.join("sessions"),
                workspace.join("moved-sessions"),
            ),
        ]
        .into_iter()
        .map(|(from, to)| format!("mv {} {}", shell_quote(&from), shell_quote(&to)))
        .collect::<Vec<_>>();
        assert_protected_actions_denied(&executor, &workspace, &renames).await;

        assert_eq!(
            std::fs::read_to_string(workspace.join(".git")).expect("pointer"),
            pointer
        );
        assert_eq!(
            std::fs::read_to_string(gitdir.join("commondir")).expect("commondir"),
            commondir
        );
        assert!(servo_home.is_dir());
        assert!(servo_home.join("sessions").is_dir());
        assert!(!workspace.join("moved-state").exists());
        assert!(!workspace.join("moved-sessions").exists());
        assert_eq!(
            std::fs::read_to_string(servo_home.join("config.json")).expect("servo config"),
            "{}"
        );

        let (status, output) = run(
            &executor,
            &workspace,
            "/bin/sh",
            &[
                "-c",
                "echo workspace > out.txt && echo scratch > \"$1\" && cat out.txt",
                "sh",
                &session.join("tmp/scratch.txt").to_string_lossy(),
            ],
            Vec::new(),
        )
        .await;
        assert!(
            status.success(),
            "writable workspace and own session should remain writable: {output}"
        );
        assert_eq!(output, "workspace\n");
        assert!(workspace.join("out.txt").exists());
        assert!(session.join("tmp/scratch.txt").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn sandbox_exec_allows_signals_only_to_same_sandbox_processes() {
        let root = scratch("signal");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace");
        let executor = MacosExecutorFactory
            .create(&ExecutorContext {
                workspace: workspace.clone(),
                session_dir: None,
                session_id: None,
                home: None,
                servo_home: None,
                user_config: None,
                temp_dir: root.clone(),
                read_deny: Vec::new(),
                policy: NetworkPolicy::default(),
                audit_path: None,
                audit: None,
                redactor: None,
            })
            .expect("executor");
        let (status, output) = run(
            &executor,
            &workspace,
            "/bin/sh",
            &[
                "-c",
                "sleep 2 & child=$!; kill \"$child\"; status=$?; kill -9 \"$child\" 2>/dev/null; echo $status",
            ],
            Vec::new(),
        )
        .await;
        assert!(status.success(), "{output}");
        assert_eq!(
            output.trim(),
            "0",
            "signal to same-sandbox child failed: {output}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn sandbox_exec_allows_only_the_dispatcher_unix_socket() {
        use std::os::unix::net::UnixListener;
        let root = scratch("dispatcher");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace");
        let dispatcher = root.join("dispatcher.sock");
        let blocked = root.join("blocked.sock");
        let listener = UnixListener::bind(&dispatcher).expect("dispatcher socket");
        listener.set_nonblocking(true).expect("nonblocking");
        let blocked_listener = UnixListener::bind(&blocked).expect("blocked socket");
        blocked_listener.set_nonblocking(true).expect("nonblocking");
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while std::time::Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut request = [0_u8; 4];
                        stream.read_exact(&mut request).expect("read request");
                        assert_eq!(&request, b"ping");
                        stream.write_all(b"pong").expect("write response");
                        return;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("accept: {error}"),
                }
            }
            panic!("dispatcher socket was never reached");
        });
        let executor = MacosExecutorFactory
            .create(&ExecutorContext {
                workspace: workspace.clone(),
                session_dir: None,
                session_id: None,
                home: None,
                servo_home: None,
                user_config: None,
                temp_dir: root.clone(),
                read_deny: Vec::new(),
                policy: NetworkPolicy::default(),
                audit_path: None,
                audit: None,
                redactor: None,
            })
            .expect("executor");
        let env = vec![(
            "SERVO_SOCKET".to_owned(),
            dispatcher.to_string_lossy().into_owned(),
        )];
        let (status, output) = run(
            &executor,
            &workspace,
            "/bin/sh",
            &["-c", "printf ping | /usr/bin/nc -U \"$SERVO_SOCKET\""],
            env,
        )
        .await;
        assert!(status.success(), "dispatcher socket denied: {output}");
        assert_eq!(output, "pong");
        server.join().expect("server thread");

        let blocked_env = vec![(
            "SERVO_SOCKET".to_owned(),
            dispatcher.to_string_lossy().into_owned(),
        )];
        let (status, output) = run(
            &executor,
            &workspace,
            "/bin/sh",
            &[
                "-c",
                &format!("printf ping | /usr/bin/nc -U {}", blocked.to_string_lossy()),
            ],
            blocked_env,
        )
        .await;
        assert!(
            !status.success(),
            "arbitrary unix socket should be denied: {output}"
        );
        assert!(blocked_listener.accept().is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn sandbox_exec_routes_allowlisted_egress_through_the_broker_and_audits_denials() {
        let root = scratch("broker");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace");
        let audit_path = root.join("network-denials.jsonl");

        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        let upstream_port = upstream.local_addr().expect("addr").port();
        upstream.set_nonblocking(true).expect("nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stop_thread = Arc::clone(&stop);
        let accepted_thread = Arc::clone(&accepted);
        let server = std::thread::spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match upstream.accept() {
                    Ok((mut connection, _)) => {
                        accepted_thread.fetch_add(1, Ordering::SeqCst);
                        connection
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .expect("timeout");
                        let mut request = [0_u8; 4096];
                        let n = connection.read(&mut request).expect("read request");
                        let request = String::from_utf8_lossy(&request[..n]).to_string();
                        assert!(request.starts_with("GET /hello HTTP/1.1\r\n"), "{request}");
                        connection
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                            )
                            .expect("write response");
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("accept: {error}"),
                }
            }
        });

        let allow_rule = format!("127.0.0.1:{upstream_port}");
        let policy = policy(NetworkMode::Allowlist, &[&allow_rule], &[]);
        let executor = MacosExecutorFactory
            .create(&ExecutorContext {
                workspace: workspace.clone(),
                session_dir: None,
                session_id: None,
                home: None,
                servo_home: None,
                user_config: None,
                temp_dir: std::env::temp_dir(),
                read_deny: Vec::new(),
                policy,
                audit_path: Some(audit_path.clone()),
                audit: None,
                redactor: None,
            })
            .expect("executor");
        let posture = executor.posture();
        let broker = posture.egress_broker.expect("broker address");
        assert_eq!(posture.network.mode, NetworkMode::Allowlist);
        assert_eq!(
            posture.network.allow,
            vec![HostPort::parse(&allow_rule).expect("rule")]
        );

        let (status, env_output) =
            run(&executor, &workspace, "/usr/bin/env", &[], Vec::new()).await;
        assert!(status.success(), "{env_output}");
        assert!(
            env_output.contains("HTTP_PROXY=http://servo:"),
            "{env_output}"
        );
        assert!(
            env_output.contains(&format!("@127.0.0.1:{}", broker.split(':').nth(1).unwrap())),
            "{env_output}"
        );
        assert!(
            !env_output.contains(&format!("HTTP_PROXY=http://{broker}\n")),
            "{env_output}"
        );
        assert!(
            !env_output
                .lines()
                .any(|line| line.starts_with("NO_PROXY=") || line.starts_with("no_proxy=")),
            "NO_PROXY must not be injected or inherited: {env_output}"
        );

        let (status, output) = run(
            &executor,
            &workspace,
            "/usr/bin/curl",
            &[
                "--noproxy",
                "",
                "--max-time",
                "3",
                "-sS",
                &format!("http://127.0.0.1:{upstream_port}/hello"),
            ],
            Vec::new(),
        )
        .await;
        assert!(
            status.success(),
            "allowed request through broker failed: {output}"
        );
        assert_eq!(output, "ok");
        assert_eq!(accepted.load(Ordering::SeqCst), 1);

        let (status, _output) = run(
            &executor,
            &workspace,
            "/usr/bin/curl",
            &[
                "--noproxy",
                "*",
                "--max-time",
                "2",
                "-sS",
                &format!("http://127.0.0.1:{upstream_port}/direct"),
            ],
            Vec::new(),
        )
        .await;
        assert!(!status.success(), "direct egress should be denied");
        assert_eq!(
            accepted.load(Ordering::SeqCst),
            1,
            "direct request bypassed the broker"
        );

        let (status, output) = run(
            &executor,
            &workspace,
            "/usr/bin/curl",
            &[
                "--noproxy",
                "",
                "--max-time",
                "3",
                "-sS",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "http://denied.test/secret?token=1",
            ],
            Vec::new(),
        )
        .await;
        assert!(
            status.success(),
            "broker refusal should still answer HTTP: {output}"
        );
        assert_eq!(output, "403");
        let text = std::fs::read_to_string(&audit_path).expect("audit file");
        assert!(text.contains("\"host\":\"denied.test\""), "{text}");
        assert!(text.contains("\"port\":80"), "{text}");
        assert!(
            !text.contains("secret") && !text.contains("token"),
            "{text}"
        );

        stop.store(true, Ordering::SeqCst);
        server.join().expect("upstream thread");
        drop(executor);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn layout_separates_user_home_from_servo_home() {
        let root = scratch("layout");
        let home = root.join("home");
        let servo_home = root.join("state");
        let workspace = root.join("workspace");
        let temp = root.join("temp");
        let session = servo_home.join("sessions/mine");
        for dir in [
            &home,
            &servo_home,
            &workspace,
            &temp,
            &session,
            &session.join("tmp"),
            &home.join(".ssh"),
            &home.join(".gnupg"),
            &home.join("Library/Keychains"),
            &servo_home.join("sessions"),
        ] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        for file in ["config.json", "secrets.json", "credentials.json"] {
            std::fs::write(servo_home.join(file), "{}").expect("file");
        }
        let context = ExecutorContext {
            workspace: workspace.clone(),
            session_dir: Some(session.clone()),
            session_id: None,
            home: Some(home.clone()),
            servo_home: Some(servo_home.clone()),
            user_config: None,
            temp_dir: temp.clone(),
            read_deny: Vec::new(),
            policy: NetworkPolicy::default(),
            audit_path: None,
            audit: None,
            redactor: None,
        };
        let layout = Layout::from_context(&context);
        let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");
        for relative in [".ssh", ".gnupg", "Library/Keychains"] {
            assert!(
                layout.protected.contains(&canonical(&home.join(relative))),
                "missing user-home protection for {relative}: {:?}",
                layout.protected
            );
        }
        for relative in [
            "config.json",
            "secrets.json",
            "credentials.json",
            "sessions",
        ] {
            assert!(
                layout
                    .protected
                    .contains(&canonical(&servo_home.join(relative))),
                "missing servo-home protection for {relative}: {:?}",
                layout.protected
            );
        }
        assert!(!layout.protected.contains(&home.join(".servo/config.json")));
        for path in [&workspace, &temp, &session.join("tmp")] {
            assert!(layout.writable.contains(&canonical(path)));
        }
        assert!(!layout.writable.contains(&canonical(&session)));
        assert!(
            layout.write_denied.contains(&canonical(&servo_home)),
            "the whole servo home is write-denied: {:?}",
            layout.write_denied
        );
        assert!(
            layout
                .protected
                .contains(&canonical(&servo_home).join("logs")),
            "servo-home logs should be protected: {:?}",
            layout.protected
        );
        for name in [
            "blobs",
            "jobs",
            "outputs",
            "run",
            "bin",
            "plugins",
            "meta.json",
            "meta.json.tmp",
            "events.jsonl",
            "lock",
            "dropped",
            "dropped.tmp",
            "reaped",
            "reaped.tmp",
        ] {
            let path = canonical(&session).join(name);
            assert!(
                layout.write_denied.contains(&path),
                "host-owned session state should deny writes: {} in {:?}",
                path.display(),
                layout.write_denied
            );
            assert!(
                layout.write_denied_entries.contains(&path),
                "host-owned session entry should be non-replaceable: {} in {:?}",
                path.display(),
                layout.write_denied_entries
            );
        }
        assert!(layout.write_denied_entries.contains(&canonical(&session)));
        assert!(
            !layout
                .write_denied
                .contains(&canonical(&servo_home).join("logs"))
        );
        let mut patterns = git_write_patterns(&workspace);
        patterns.extend(project_file_pattern(&workspace));
        assert_eq!(layout.write_denied_patterns, patterns);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn layout_never_makes_shared_or_overlapping_paths_a_scratch_root() {
        let root = scratch("layout-temp-guard");
        let home = root.join("home");
        let servo_home = root.join("state");
        let workspace = root.join("workspace");
        let session = servo_home.join("sessions/mine");
        let session_tmp = session.join("tmp");
        for dir in [&home, &servo_home, &workspace, &session, &session_tmp] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        let context = |temp: PathBuf| ExecutorContext {
            workspace: workspace.clone(),
            session_dir: Some(session.clone()),
            session_id: None,
            home: Some(home.clone()),
            servo_home: Some(servo_home.clone()),
            user_config: None,
            temp_dir: temp,
            read_deny: Vec::new(),
            policy: NetworkPolicy::default(),
            audit_path: None,
            audit: None,
            redactor: None,
        };
        let expected_scratch = normalized(&session_tmp);
        for temp in [
            std::env::temp_dir(),
            std::env::temp_dir().join("servo-501"),
            home.clone(),
            servo_home.clone(),
            workspace.clone(),
            root.clone(),
        ] {
            let layout = Layout::from_context(&context(temp.clone()));
            let candidates: Vec<PathBuf> = [temp.clone(), std::env::temp_dir().join("servo-501")]
                .into_iter()
                .map(|path| normalized(&path))
                .collect();
            for candidate in candidates {
                if candidate == expected_scratch {
                    continue;
                }
                assert!(
                    !layout.scratch.contains(&candidate),
                    "{} must not be a scratch root: {:?}",
                    candidate.display(),
                    layout.scratch
                );
            }
        }
        assert_eq!(
            Layout::from_context(&context(root.join("private-temp"))).scratch,
            vec![root.join("private-temp"), session_tmp]
                .into_iter()
                .map(|path| normalized(&path))
                .collect::<Vec<_>>()
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn layout_rejects_a_session_scratch_that_escapes_through_a_symlink() {
        let root = scratch("layout-tmp-symlink");
        let home = root.join("home");
        let servo_home = root.join("state");
        let workspace = root.join("workspace");
        let session = servo_home.join("sessions/mine");
        let target = servo_home.join("logs");
        for dir in [&home, &servo_home, &workspace, &session, &target] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        std::os::unix::fs::symlink(&target, session.join("tmp")).expect("symlink");
        let layout = Layout::from_context(&ExecutorContext {
            workspace: workspace.clone(),
            session_dir: Some(session.clone()),
            session_id: None,
            home: Some(home),
            servo_home: Some(servo_home),
            user_config: None,
            temp_dir: root.join("temp"),
            read_deny: Vec::new(),
            policy: NetworkPolicy::default(),
            audit_path: None,
            audit: None,
            redactor: None,
        });
        assert!(!layout.scratch.is_empty(), "fallback temp is valid");
        assert!(
            !layout.scratch.contains(&normalized(&session.join("tmp"))),
            "symlinked scratch must not be writable: {:?}",
            layout.scratch
        );
        assert!(layout.scratch.contains(&normalized(&root.join("temp"))));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn layout_falls_back_to_servo_state_under_user_home() {
        let root = scratch("layout-fallback");
        let home = root.join("home");
        let workspace = root.join("workspace");
        let temp = root.join("temp");
        let session = home.join(".servo/sessions/mine");
        for dir in [&home.join(".servo/sessions"), &session, &workspace, &temp] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        std::fs::write(home.join(".servo/config.json"), "{}").expect("file");
        let context = ExecutorContext {
            workspace: workspace.clone(),
            session_dir: Some(session.clone()),
            session_id: None,
            home: Some(home.clone()),
            servo_home: None,
            user_config: None,
            temp_dir: temp.clone(),
            read_deny: Vec::new(),
            policy: NetworkPolicy::default(),
            audit_path: None,
            audit: None,
            redactor: None,
        };
        let layout = Layout::from_context(&context);
        let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");
        assert!(
            layout
                .protected
                .contains(&canonical(&home.join(".servo/config.json")))
        );
        assert!(
            layout
                .protected
                .contains(&canonical(&home.join(".servo/sessions")))
        );
        assert!(
            layout
                .protected
                .contains(&canonical(&home.join(".servo")).join("logs"))
        );
        assert!(
            !layout
                .write_denied
                .contains(&canonical(&home.join(".servo")).join("logs"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A command may read the cached prices, as `servo usage` does, but may not
    /// rewrite them or swap the folder for another: with the servo home inside the
    /// workspace, a zeroed price would zero a spend cap.
    #[test]
    fn layout_denies_writes_to_the_price_cache_and_pins_its_entries_but_leaves_it_readable() {
        let root = scratch("layout-cache");
        let servo_home = root.join("state");
        let workspace = root.join("workspace");
        let temp = root.join("temp");
        for dir in [&servo_home, &workspace, &temp] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        let context = |servo_home: Option<PathBuf>| ExecutorContext {
            workspace: workspace.clone(),
            session_dir: None,
            session_id: None,
            home: None,
            servo_home,
            user_config: None,
            temp_dir: temp.clone(),
            read_deny: Vec::new(),
            policy: NetworkPolicy::default(),
            audit_path: None,
            audit: None,
            redactor: None,
        };

        let layout = Layout::from_context(&context(Some(servo_home.clone())));

        let canonical_home = std::fs::canonicalize(&servo_home).expect("canonical home");
        let cache = canonical_home.join("cache");
        assert!(
            layout.write_denied.contains(&canonical_home),
            "the whole servo home is write-denied: {:?}",
            layout.write_denied
        );
        assert!(
            layout.write_denied_entries.contains(&canonical_home),
            "{} must not be renamed or replaced: {:?}",
            canonical_home.display(),
            layout.write_denied_entries
        );
        assert!(
            !layout.protected.contains(&cache),
            "reads stay allowed: {:?}",
            layout.protected
        );

        let none = Layout::from_context(&context(None));
        assert!(
            none.write_denied
                .iter()
                .all(|path| !path.ends_with("cache")),
            "no servo home, no cache to name: {:?}",
            none.write_denied
        );
    }

    #[test]
    fn layout_protects_absent_paths_history_config_and_git_metadata() {
        let root = scratch("layout-protected");
        let home = root.join("home");
        let servo_home = root.join("state");
        let workspace = root.join("workspace");
        let temp = root.join("temp");
        let session = servo_home.join("sessions/mine");
        let custom_config = root.join("custom/config.toml");
        for dir in [&home, &workspace, &temp, &session, &session.join("tmp")] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        std::fs::create_dir_all(workspace.join(".git/hooks")).expect("git dir");
        std::fs::create_dir_all(workspace.join(".git/modules/sub/hooks")).expect("modules dir");
        std::fs::create_dir_all(workspace.join("nested/.git/hooks")).expect("nested git dir");
        std::fs::create_dir_all(root.join("store/worktrees/wt/hooks")).expect("worktree dir");
        std::fs::create_dir_all(root.join("store/main/.git/hooks")).expect("common dir");
        for dir in [
            workspace.join(".git"),
            root.join("store/main/.git"),
            root.join("store/worktrees/wt"),
        ] {
            for name in ["config", "config.worktree"] {
                std::fs::write(dir.join(name), "[core]\n").expect("git config");
            }
        }
        std::fs::write(root.join("store/main/.git/commondir"), "../..\n").expect("commondir");
        std::fs::write(workspace.join(".git/commondir"), "../..\n").expect("workspace commondir");
        let worktree = root.join("worktree");
        std::fs::create_dir_all(&worktree).expect("worktree workspace");
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", root.join("store/worktrees/wt").display()),
        )
        .expect("gitdir file");
        std::fs::write(
            root.join("store/worktrees/wt/commondir"),
            format!("{}\n", root.join("store/main/.git").display()),
        )
        .expect("commondir");
        let context = ExecutorContext {
            workspace: workspace.clone(),
            session_dir: Some(session.clone()),
            session_id: None,
            home: Some(home.clone()),
            servo_home: Some(servo_home.clone()),
            user_config: Some(custom_config.clone()),
            temp_dir: temp.clone(),
            read_deny: Vec::new(),
            policy: NetworkPolicy::default(),
            audit_path: None,
            audit: None,
            redactor: None,
        };
        let layout = Layout::from_context(&context);
        let canonical_root = std::fs::canonicalize(&root).expect("canonical root");
        for path in [
            canonical_root.join("home/.ssh"),
            canonical_root.join("home/.gnupg"),
            canonical_root.join("home/Library/Keychains"),
            canonical_root.join("state/history"),
            canonical_root.join("custom/config.toml"),
        ] {
            assert!(
                layout.protected.contains(&path),
                "absent or configured path should be protected: {} in {:?}",
                path.display(),
                layout.protected
            );
        }
        let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");
        for path in [
            workspace.join(".git/config"),
            workspace.join(".git/config.worktree"),
            workspace.join(".git/hooks"),
            workspace.join(".git/commondir"),
        ] {
            assert!(
                layout.write_denied.contains(&canonical(&path)),
                "git metadata should deny writes: {} in {:?}",
                path.display(),
                layout.write_denied
            );
        }
        for path in [workspace.join(".git"), workspace.clone()] {
            assert!(
                layout.write_denied_entries.contains(&canonical(&path)),
                "git metadata ancestors should be non-replaceable: {} in {:?}",
                path.display(),
                layout.write_denied_entries
            );
        }
        for expected in [
            "(.*/)?[^/]*\\.git$",
            "(.*/)?[^/]*\\.git/(config\\.worktree|config|hooks|commondir)(/.*)?$",
            "(.*/)?[^/]*\\.git/modules/(.*/)?(config\\.worktree|config|hooks|commondir)(/.*)?$",
            "modules/(.*/)?(config\\.worktree|config|hooks|commondir)(/.*)?$",
        ] {
            assert!(
                layout
                    .write_denied_patterns
                    .iter()
                    .any(|pattern| pattern.ends_with(expected)),
                "missing git metadata pattern ending with {expected}: {:?}",
                layout.write_denied_patterns
            );
        }
        let worktree_layout = Layout::from_context(&ExecutorContext {
            workspace: worktree.clone(),
            ..context
        });
        for path in [
            root.join("store/main/.git/config"),
            root.join("store/main/.git/config.worktree"),
            root.join("store/main/.git/hooks"),
            root.join("store/main/.git/commondir"),
            root.join("store/worktrees/wt/config"),
            root.join("store/worktrees/wt/config.worktree"),
            root.join("store/worktrees/wt/hooks"),
            root.join("store/worktrees/wt/commondir"),
        ] {
            assert!(
                worktree_layout.write_denied.contains(&canonical(&path)),
                "worktree git metadata should deny writes: {} in {:?}",
                path.display(),
                worktree_layout.write_denied
            );
        }

        let worktree_context = ExecutorContext {
            workspace: worktree.clone(),
            session_dir: Some(session.clone()),
            session_id: None,
            home: Some(home.clone()),
            servo_home: Some(servo_home.clone()),
            user_config: None,
            temp_dir: temp.clone(),
            read_deny: Vec::new(),
            policy: NetworkPolicy::default(),
            audit_path: None,
            audit: None,
            redactor: None,
        };
        let worktree_layout = Layout::from_context(&worktree_context);
        for path in [
            root.join("store/main/.git/config"),
            root.join("store/main/.git/hooks"),
            root.join("store/worktrees/wt/config"),
            root.join("store/worktrees/wt/config.worktree"),
            root.join("store/worktrees/wt/hooks"),
        ] {
            assert!(
                worktree_layout.write_denied.contains(&canonical(&path)),
                "worktree git metadata should deny writes: {} in {:?}",
                path.display(),
                worktree_layout.write_denied
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn profile_orders_writable_allow_before_protected_denies_and_guard_deny_last() {
        let home = PathBuf::from("/Users/me");
        let own_session = home.join(".servo/sessions/mine");
        let logs = home.join(".servo/logs");
        let events = own_session.join("events.jsonl");
        let pattern = "^/work/(.*/)?[^/]*\\.git$";
        let rendered = Profile {
            writable: vec![home.clone(), PathBuf::from("/work")],
            protected: vec![
                home.join(".ssh"),
                home.join(".servo/sessions"),
                logs.clone(),
            ],
            read_deny: Vec::new(),
            own_session: Some(own_session.clone()),
            scratch: vec![own_session.join("tmp")],
            write_denied: vec![own_session.join("run"), events.clone()],
            write_denied_entries: vec![own_session.clone(), events.clone()],
            write_denied_patterns: vec![pattern.to_owned()],
            policy: policy(NetworkMode::Allowlist, &["example.com"], &[]),
            broker_port: Some(1234),
        }
        .render(None, "servo-t-0", None);
        let lines: Vec<&str> = rendered.lines().collect();
        let index = |line: &str| {
            lines
                .iter()
                .position(|candidate| *candidate == line)
                .unwrap_or_else(|| panic!("missing rule {line}\n{rendered}"))
        };
        let mandatory = |path: &Path, verb: &str| {
            format!(
                "({verb} (subpath {}) (with message \"servo-t-0\"))",
                quote(path.to_str().expect("path"))
            )
        };
        let home_write = index(&format!(
            "(allow file-write* (subpath {}))",
            quote(home.to_str().expect("home"))
        ));
        let ssh_read_deny = index(&mandatory(&home.join(".ssh"), "deny file-read*"));
        let ssh_write_deny = index(&mandatory(&home.join(".ssh"), "deny file-write*"));
        let sessions_read_deny =
            index(&mandatory(&home.join(".servo/sessions"), "deny file-read*"));
        let sessions_write_deny = index(&mandatory(
            &home.join(".servo/sessions"),
            "deny file-write*",
        ));
        let own_read_allow = index(&format!(
            "(allow file-read* (subpath {}))",
            quote(own_session.to_str().expect("session"))
        ));
        let scratch_write = index(&format!(
            "(allow file-write* (subpath {}))",
            quote(own_session.join("tmp").to_str().expect("scratch"))
        ));
        let guard_deny = index(&mandatory(&own_session.join("run"), "deny file-write*"));
        let logs_read_deny = index(&mandatory(&logs, "deny file-read*"));
        let entry_deny = index(&format!(
            "(deny file-write* (literal {}) (with message \"servo-t-0\"))",
            quote(own_session.to_str().expect("session"))
        ));
        let events_deny = index(&format!(
            "(deny file-write* (literal {}) (with message \"servo-t-0\"))",
            quote(events.to_str().expect("events"))
        ));
        let pattern_deny = index(&format!(
            "(deny file-write* (regex {}) (with message \"servo-t-0\"))",
            quote(pattern)
        ));
        assert!(home_write < ssh_read_deny, "{rendered}");
        assert!(home_write < ssh_write_deny, "{rendered}");
        assert!(home_write < sessions_read_deny, "{rendered}");
        assert!(home_write < sessions_write_deny, "{rendered}");
        assert!(home_write < logs_read_deny, "{rendered}");
        assert!(ssh_read_deny < own_read_allow, "{rendered}");
        assert!(sessions_read_deny < own_read_allow, "{rendered}");
        assert!(logs_read_deny < own_read_allow, "{rendered}");
        assert!(ssh_write_deny < scratch_write, "{rendered}");
        assert!(sessions_write_deny < scratch_write, "{rendered}");
        assert!(guard_deny < entry_deny, "{rendered}");
        assert!(entry_deny < events_deny, "{rendered}");
        assert!(events_deny < scratch_write, "{rendered}");
        assert!(scratch_write < pattern_deny, "{rendered}");
        assert_eq!(
            lines
                .iter()
                .filter(|line| {
                    line.starts_with("(allow file-write*")
                        && line.contains(&format!(
                            "(subpath {})",
                            quote(own_session.to_str().expect("session"))
                        ))
                })
                .count(),
            0,
            "the own session itself must not be writable outside its scratch\n{rendered}"
        );
    }

    #[test]
    fn profile_denies_writes_to_the_dispatcher_socket_and_shared_temp_fallback_directory() {
        let rendered = |socket: &str| {
            Profile {
                writable: Vec::new(),
                protected: Vec::new(),
                read_deny: Vec::new(),
                own_session: None,
                scratch: Vec::new(),
                write_denied: Vec::new(),
                write_denied_entries: Vec::new(),
                write_denied_patterns: Vec::new(),
                policy: policy(NetworkMode::Off, &[], &[]),
                broker_port: None,
            }
            .render(Some(socket), "servo-t-0", None)
        };
        let socket = "/private/tmp/servo-501/dispatcher.sock";
        let parent = "/private/tmp/servo-501";
        let text = rendered(socket);
        let literal_socket = format!(
            "(deny file-write* (literal {}) (with message \"servo-t-0\"))",
            quote(socket)
        );
        let subpath_parent = format!(
            "(deny file-write* (subpath {}) (with message \"servo-t-0\"))",
            quote(parent)
        );
        let literal_parent = format!(
            "(deny file-write* (literal {}) (with message \"servo-t-0\"))",
            quote(parent)
        );
        let connect = format!(
            "(allow network-outbound (remote unix-socket (path {})))",
            quote(socket)
        );
        let lines: Vec<&str> = text.lines().collect();
        for rule in [&subpath_parent, &literal_parent, &literal_socket, &connect] {
            assert!(lines.contains(&rule.as_str()), "missing {rule}\n{text}");
        }
        assert!(
            lines.iter().position(|line| *line == subpath_parent)
                < lines.iter().position(|line| *line == connect),
            "{text}"
        );
        let primary = rendered("/Users/me/.servo/run/servo-501/dispatcher.sock");
        assert!(primary.contains(&format!(
            "(deny file-write* (literal {}) (with message \"servo-t-0\"))",
            quote("/Users/me/.servo/run/servo-501/dispatcher.sock")
        )));
        assert!(
            !primary.contains(&format!(
                "(deny file-write* (subpath {}) (with message \"servo-t-0\"))",
                quote("/Users/me/.servo/run/servo-501")
            )),
            "only a shared-temp socket parent is write-denied as a subtree: {primary}"
        );
    }

    #[test]
    fn open_network_mode_with_deny_rules_is_refused_before_starting() {
        let workspace = scratch("open-deny");
        let mut context = ExecutorContext::new(&workspace);
        context.home = None;
        context.servo_home = None;
        context.policy = policy(NetworkMode::Open, &[], &["blocked.test"]);
        let created = match MacosExecutorFactory.create(&context) {
            Err(error) => error,
            Ok(_) => panic!("open mode with deny rules should not create an executor"),
        };
        assert!(
            matches!(
                &created,
                Error::Invalid(message)
                    if message.contains("open") && message.contains("allowlist")
            ),
            "{created:?}"
        );
        let posture = match MacosExecutorFactory.posture(&context) {
            Err(error) => error,
            Ok(_) => panic!("open mode with deny rules should not report a posture"),
        };
        assert!(matches!(posture, Error::Invalid(_)), "{posture:?}");
        let broker = match Broker::start(context.policy.clone(), None, None, None, None) {
            Err(error) => error,
            Ok(_) => panic!("open mode with deny rules should not start a broker"),
        };
        assert!(matches!(broker, Error::Invalid(_)), "{broker:?}");
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn factory_posture_reports_paths_and_network_without_starting_the_broker() {
        let root = scratch("posture");
        let workspace = root.join("workspace");
        let home = root.join("home");
        let servo_home = root.join("state");
        let session = servo_home.join("sessions/mine");
        for dir in [
            &workspace,
            &home.join(".ssh"),
            &servo_home,
            &session,
            &session.join("tmp"),
        ] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        std::fs::write(servo_home.join("config.json"), "{}").expect("file");
        let audit_path = servo_home.join("logs/network-denials.jsonl");
        let mut context = ExecutorContext {
            workspace: workspace.clone(),
            session_dir: Some(session.clone()),
            session_id: None,
            home: Some(home.clone()),
            servo_home: Some(servo_home.clone()),
            user_config: None,
            temp_dir: std::env::temp_dir(),
            read_deny: Vec::new(),
            policy: policy(NetworkMode::Allowlist, &["example.com"], &[]),
            audit_path: Some(audit_path.clone()),
            audit: None,
            redactor: None,
        };
        let posture = MacosExecutorFactory.posture(&context).expect("posture");
        assert_eq!(posture.executor, "macos");
        assert!(posture.available);
        assert!(posture.sandboxed);
        assert_eq!(posture.summary, SUMMARY);
        assert!(posture.workspace.is_none());
        assert_eq!(
            posture.egress_broker.as_deref(),
            Some("per-session loopback")
        );
        assert_eq!(posture.network.mode, NetworkMode::Allowlist);
        assert!(posture.hosted_boundary_outside_containment);
        assert_eq!(posture.escalation_grants, 0);
        let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");
        assert!(posture.writable_paths.contains(&canonical(&workspace)));
        assert!(
            posture
                .writable_paths
                .contains(&canonical(&session.join("tmp")))
        );
        assert!(!posture.writable_paths.contains(&canonical(&session)));
        assert!(
            posture
                .protected_paths
                .contains(&canonical(&home.join(".ssh")))
        );
        assert!(
            posture
                .protected_paths
                .contains(&canonical(&servo_home.join("config.json")))
        );
        assert!(!canonical(&servo_home).join("logs").exists());
        assert!(!audit_path.exists());

        context.policy = policy(NetworkMode::Off, &[], &[]);
        let off = MacosExecutorFactory.posture(&context).expect("off posture");
        assert_eq!(off.network.mode, NetworkMode::Off);
        assert!(off.egress_broker.is_none());

        context.policy = policy(NetworkMode::Open, &[], &[]);
        let open = MacosExecutorFactory
            .posture(&context)
            .expect("open posture");
        assert_eq!(open.network.mode, NetworkMode::Open);
        assert!(open.egress_broker.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn audit_refuses_symlinks_and_uses_private_permissions() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let root = std::env::temp_dir().join(format!("servo-audit-secure-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let logs = root.join("private/logs");
        std::fs::create_dir_all(&logs).expect("logs");
        let victim = root.join("victim.txt");
        std::fs::write(&victim, "original").expect("victim");
        let link = logs.join("network-denials.jsonl");
        symlink(&victim, &link).expect("symlink");
        let audit = Audit {
            path: Some(link.clone()),
            sink: None,
            session_id: None,
            redactor: None,
        };
        audit.record("blocked.test", 443, "not on allowlist", None);
        assert_eq!(
            std::fs::read_to_string(&victim).expect("victim"),
            "original"
        );
        assert!(
            std::fs::symlink_metadata(&link)
                .expect("metadata")
                .file_type()
                .is_symlink()
        );

        let nested = root.join("fresh/logs/network-denials.jsonl");
        let audit = Audit {
            path: Some(nested.clone()),
            sink: None,
            session_id: None,
            redactor: None,
        };
        audit.record("blocked.test", 443, "not on allowlist", Some("call-1"));
        let dir = nested.parent().expect("parent");
        let dir_mode = std::fs::metadata(dir)
            .expect("dir metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "audit directory must be private");
        let file_mode = std::fs::metadata(&nested)
            .expect("file metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(file_mode, 0o600, "audit file must be private");
        let text = std::fs::read_to_string(&nested).expect("audit");
        assert!(text.contains("\"host\":\"blocked.test\""), "{text}");
        assert!(text.contains("\"command_id\":\"call-1\""), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    struct FakeRedactor;

    impl TextRedactor for FakeRedactor {
        fn redact(&self, text: &str) -> String {
            text.replace("secret.test", "redacted.test")
                .replace("secret-token", "redacted-token")
        }
    }

    #[derive(Default)]
    struct CapturedWarnings(Mutex<Vec<String>>);

    impl AuditSink for CapturedWarnings {
        fn record(&self, _denial: &NetworkDenial) {}

        fn warning(&self, message: &str) {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(message.to_owned());
        }
    }

    #[test]
    fn audit_redacts_denied_hosts_in_file_and_sink() {
        let root = std::env::temp_dir().join(format!("servo-audit-redact-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("network-denials.jsonl");
        let captured = Arc::new(Captured::default());
        let audit = Audit {
            path: Some(path.clone()),
            sink: Some(captured.clone()),
            session_id: Some(SessionId::new("01SESSION")),
            redactor: Some(Arc::new(FakeRedactor)),
        };
        audit.record(
            "api.secret.test",
            443,
            "redirect to secret-token",
            Some("call-secret-token"),
        );
        let text = std::fs::read_to_string(&path).expect("audit line");
        assert!(text.contains("\"host\":\"api.redacted.test\""), "{text}");
        assert!(
            text.contains("\"reason\":\"redirect to redacted-token\""),
            "{text}"
        );
        assert!(
            text.contains("\"command_id\":\"call-redacted-token\""),
            "{text}"
        );
        assert!(
            !text.contains("secret.test") && !text.contains("secret-token"),
            "{text}"
        );
        let events = captured.0.lock().expect("captured");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].host, "api.redacted.test");
        assert_eq!(events[0].port, 443);
        assert_eq!(events[0].reason, "redirect to redacted-token");
        assert_eq!(events[0].command_id.as_deref(), Some("call-redacted-token"));
        drop(events);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn audit_reports_a_redacted_warning_when_the_file_cannot_be_appended() {
        let root = std::env::temp_dir().join(format!("servo-audit-warning-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        let captured = Arc::new(Captured::default());
        let warnings = Arc::new(CapturedWarnings::default());
        let audit = Audit {
            path: Some(root.clone()),
            sink: Some(captured.clone()),
            session_id: None,
            redactor: Some(Arc::new(FakeRedactor)),
        };
        audit.record("secret.test", 443, "not on allowlist", Some("call-1"));
        let recorded = captured.0.lock().expect("captured");
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].host, "redacted.test");
        drop(recorded);
        assert!(warnings.0.lock().expect("warnings").is_empty());

        #[derive(Clone)]
        struct Both(Arc<Captured>, Arc<CapturedWarnings>);
        impl AuditSink for Both {
            fn record(&self, denial: &NetworkDenial) {
                self.0.record(denial);
            }
            fn warning(&self, message: &str) {
                self.1.warning(message);
            }
        }
        let audit = Audit {
            path: Some(root.clone()),
            sink: Some(Arc::new(Both(captured.clone(), warnings.clone()))),
            session_id: None,
            redactor: Some(Arc::new(FakeRedactor)),
        };
        audit.record("secret.test", 443, "not on allowlist", Some("call-1"));
        let messages = warnings.0.lock().expect("warnings");
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(
            messages[0].contains("could not write sandbox network audit"),
            "{messages:?}"
        );
        assert!(!messages[0].contains("secret.test"), "{messages:?}");
        drop(messages);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn broker_refuses_connect_when_deny_rules_cannot_be_enforced_on_a_tunnel() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        upstream.set_nonblocking(true).expect("nonblocking");
        let port = upstream.local_addr().expect("addr").port();
        let rule = format!("localhost:{port}");
        let captured = Arc::new(Captured::default());
        let broker = Broker::start(
            policy(NetworkMode::Allowlist, &[&rule], &["blocked.test"]),
            None,
            Some(captured.clone()),
            None,
            None,
        )
        .expect("broker starts");
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        let header = auth(&broker);
        client
            .write_all(
                format!(
                    "CONNECT localhost:{port} HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 403 Forbidden"), "{response}");
        let events = captured.0.lock().expect("captured");
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].host, "localhost");
        assert_eq!(events[0].port, port);
        assert_eq!(
            events[0].reason,
            "CONNECT cannot enforce hostname deny rules"
        );
        drop(events);
        match upstream.accept() {
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Ok(_) => panic!("broker connected upstream despite unenforceable deny rules"),
            Err(error) => panic!("upstream accept: {error}"),
        }
        broker.stop();
    }

    #[test]
    fn broker_rewrites_host_header_and_rejects_denied_origin_form_host() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        let port = upstream.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = upstream.accept().expect("accept");
            connection
                .set_read_timeout(Some(Duration::from_secs(3)))
                .expect("timeout");
            let mut raw = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !raw.windows(4).any(|window| window == b"\r\n\r\n") {
                let n = connection.read(&mut buffer).expect("read request");
                assert!(n > 0);
                raw.extend_from_slice(&buffer[..n]);
            }
            let request = String::from_utf8_lossy(&raw).to_string();
            assert!(
                request.starts_with("GET /hello?x=1 HTTP/1.1\r\n"),
                "{request}"
            );
            assert_eq!(
                request
                    .lines()
                    .filter(|line| line.to_ascii_lowercase().starts_with("host:"))
                    .count(),
                1,
                "{request}"
            );
            assert!(
                request.contains(&format!("Host: localhost:{port}\r\n")),
                "{request}"
            );
            assert!(!request.contains("denied.test"), "{request}");
            assert!(
                !request.to_ascii_lowercase().contains("proxy-authorization"),
                "{request}"
            );
            assert!(
                !request.to_ascii_lowercase().contains("proxy-connection"),
                "{request}"
            );
            assert!(request.contains("X-Keep: yes\r\n"), "{request}");
            connection
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .expect("write response");
        });
        let rule = format!("localhost:{port}");
        let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
        let header = auth(&broker);
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        client
            .write_all(
                format!(
                    "GET http://localhost:{port}/hello?x=1 HTTP/1.1\r\nHost: denied.test\r\n{header}\r\nProxy-Connection: keep-alive\r\nX-Keep: yes\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(response.ends_with("ok"), "{response}");

        let mut denied = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        denied
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        denied
            .write_all(
                format!(
                    "GET /secret HTTP/1.1\r\nHost: denied.test\r\n{header}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut denied_response = String::new();
        denied
            .read_to_string(&mut denied_response)
            .expect("read denied");
        assert!(
            denied_response.starts_with("HTTP/1.1 403 Forbidden"),
            "{denied_response}"
        );

        for request in [
            format!("GET / HTTP/1.1\r\n{header}\r\nConnection: close\r\n\r\n"),
            format!("GET / HTTP/1.1\r\nHost: bad host\r\n{header}\r\nConnection: close\r\n\r\n"),
        ] {
            let mut bad = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
            bad.set_read_timeout(Some(Duration::from_secs(2)))
                .expect("timeout");
            bad.write_all(request.as_bytes()).expect("write");
            let mut bad_response = String::new();
            bad.read_to_string(&mut bad_response).expect("read bad");
            assert!(
                bad_response.starts_with("HTTP/1.1 400 Bad Request"),
                "{bad_response}"
            );
        }
        broker.stop();
        server.join().expect("upstream thread");
    }

    #[test]
    fn broker_forwards_plain_http_body_across_reads_without_extra_delimiters() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        let port = upstream.local_addr().expect("addr").port();
        let body = vec![b'x'; 64 * 1024];
        let expected = body.clone();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = upstream.accept().expect("accept");
            connection
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("timeout");
            let mut raw = Vec::new();
            let mut buffer = [0_u8; 4096];
            let split = loop {
                let n = connection.read(&mut buffer).expect("read request");
                assert!(n > 0);
                raw.extend_from_slice(&buffer[..n]);
                if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                    break position + 4;
                }
            };
            let head = String::from_utf8_lossy(&raw[..split]).to_string();
            assert!(head.starts_with("POST /upload HTTP/1.1\r\n"), "{head}");
            assert_eq!(head.matches("\r\n\r\n").count(), 1, "{head}");
            assert!(!head.contains("\r\n\r\n\r\n"), "{head}");
            assert!(
                head.contains(&format!("Host: localhost:{port}\r\n")),
                "{head}"
            );
            while raw.len() < split + expected.len() {
                let n = connection.read(&mut buffer).expect("read body");
                assert!(n > 0);
                raw.extend_from_slice(&buffer[..n]);
            }
            assert_eq!(&raw[split..split + expected.len()], expected.as_slice());
            assert_eq!(
                raw.len(),
                split + expected.len(),
                "unexpected bytes after request body"
            );
            connection
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .expect("write response");
        });
        let rule = format!("localhost:{port}");
        let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
        let header = auth(&broker);
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        client
            .write_all(
                format!(
                    "POST http://localhost:{port}/upload HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            )
            .expect("write headers");
        client
            .write_all(&body[..body.len() / 2])
            .expect("write body half");
        std::thread::sleep(Duration::from_millis(20));
        client
            .write_all(&body[body.len() / 2..])
            .expect("write body rest");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read response");
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(response.ends_with("ok"), "{response}");
        broker.stop();
        server.join().expect("upstream thread");
    }

    #[test]
    fn broker_stop_closes_an_established_tunnel_promptly() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        let port = upstream.local_addr().expect("addr").port();
        let (accepted_tx, accepted_rx) = std::sync::mpsc::channel();
        let (closed_tx, closed_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = upstream.accept().expect("accept");
            let _ = accepted_tx.send(());
            connection
                .set_read_timeout(Some(Duration::from_secs(3)))
                .expect("timeout");
            let mut buffer = [0_u8; 16];
            loop {
                match connection.read(&mut buffer) {
                    Ok(0) => {
                        let _ = closed_tx.send(());
                        break;
                    }
                    Ok(_) => connection.write_all(b"pong").expect("pong"),
                    Err(_) => {
                        let _ = closed_tx.send(());
                        break;
                    }
                }
            }
        });
        let rule = format!("localhost:{port}");
        let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        let header = auth(&broker);
        client
            .write_all(
                format!(
                    "CONNECT localhost:{port} HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = Vec::new();
        while !response.windows(4).any(|window| window == b"\r\n\r\n") {
            let mut byte = [0_u8; 1];
            let n = client.read(&mut byte).expect("read response");
            assert!(n > 0);
            response.push(byte[0]);
        }
        let response = String::from_utf8(response).expect("response text");
        assert!(
            response.starts_with("HTTP/1.1 200 Connection Established"),
            "{response}"
        );
        accepted_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("tunnel connected");
        client.write_all(b"ping").expect("tunnel write");
        let mut pong = [0_u8; 4];
        client.read_exact(&mut pong).expect("tunnel read");
        assert_eq!(&pong, b"pong");

        let started = Instant::now();
        broker.stop();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "stop took {:?}",
            started.elapsed()
        );
        closed_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("upstream observed close");
        let mut tail = [0_u8; 1];
        match client.read(&mut tail) {
            Ok(0) | Err(_) => {}
            Ok(n) => panic!("tunnel still open: read {n} more bytes"),
        }
        server.join().expect("upstream thread");
    }

    #[test]
    fn broker_forwards_only_one_framed_request_and_strips_hop_headers() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        let port = upstream.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = upstream.accept().expect("accept");
            connection
                .set_read_timeout(Some(Duration::from_secs(3)))
                .expect("timeout");
            let mut raw = Vec::new();
            let mut buffer = [0_u8; 1024];
            let split = loop {
                let n = connection.read(&mut buffer).expect("read request");
                assert!(n > 0);
                raw.extend_from_slice(&buffer[..n]);
                if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                    break position + 4;
                }
            };
            let head = String::from_utf8_lossy(&raw[..split]).to_string();
            assert!(head.starts_with("POST /first HTTP/1.1\r\n"), "{head}");
            assert!(
                !head.to_ascii_lowercase().contains("x-hop:"),
                "hop-by-hop header leaked: {head}"
            );
            assert!(
                !head.to_ascii_lowercase().contains("proxy-connection"),
                "{head}"
            );
            assert!(head.contains("Connection: close\r\n"), "{head}");
            while raw.len() < split + 4 {
                let n = connection.read(&mut buffer).expect("read body");
                assert!(n > 0);
                raw.extend_from_slice(&buffer[..n]);
            }
            assert_eq!(&raw[split..split + 4], b"BODY");
            connection
                .set_read_timeout(Some(Duration::from_millis(100)))
                .expect("timeout");
            let mut extra = Vec::new();
            let _ = connection.read_to_end(&mut extra);
            assert!(
                !String::from_utf8_lossy(&extra).contains("/second"),
                "broker forwarded a pipelined second request: {}",
                String::from_utf8_lossy(&extra)
            );
            connection
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .expect("write response");
        });
        let rule = format!("localhost:{port}");
        let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
        let header = auth(&broker);
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        let second = format!(
            "POST http://localhost:{port}/second HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        client
            .write_all(
                format!(
                    "POST http://localhost:{port}/first HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nConnection: close, X-Hop\r\nX-Hop: drop\r\nProxy-Connection: keep-alive\r\nContent-Length: 4\r\n\r\nBODY{second}"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(response.ends_with("ok"), "{response}");
        assert!(!response.contains("second"), "{response}");
        broker.stop();
        server.join().expect("upstream thread");
    }

    #[test]
    fn broker_forwards_chunked_bodies_and_rejects_ambiguous_framing() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        let port = upstream.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = upstream.accept().expect("accept");
            connection
                .set_read_timeout(Some(Duration::from_secs(3)))
                .expect("timeout");
            let mut raw = Vec::new();
            connection.read_to_end(&mut raw).expect("read request");
            let request = String::from_utf8_lossy(&raw).to_string();
            assert!(
                request.starts_with("POST /chunked HTTP/1.1\r\n"),
                "{request}"
            );
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains("transfer-encoding: chunked\r\n"),
                "{request}"
            );
            assert!(
                !request.to_ascii_lowercase().contains("content-length:"),
                "{request}"
            );
            assert!(
                request.ends_with("\r\n\r\n4\r\nBODY\r\n0\r\n\r\n"),
                "{request:?}"
            );
            connection
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .expect("write response");
        });
        let rule = format!("localhost:{port}");
        let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
        let header = auth(&broker);
        let request = |extra: &str| {
            format!(
                "POST http://localhost:{port}/chunked HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\n{extra}Connection: close\r\n\r\n4\r\nBODY\r\n0\r\n\r\n"
            )
        };
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        client
            .write_all(request("Transfer-Encoding: chunked\r\n").as_bytes())
            .expect("write chunked");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(response.ends_with("ok"), "{response}");
        server.join().expect("upstream thread");

        for (extra, expected) in [
            (
                "Content-Length: 4\r\nTransfer-Encoding: chunked\r\n",
                "400 Bad Request",
            ),
            ("Transfer-Encoding: gzip\r\n", "501 Not Implemented"),
            (
                "Content-Length: 4\r\nContent-Length: 5\r\n",
                "400 Bad Request",
            ),
            ("Content-Length: nope\r\n", "400 Bad Request"),
        ] {
            let mut rejected = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
            rejected
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("timeout");
            rejected
                .write_all(request(extra).as_bytes())
                .expect("write rejected");
            let mut reply = String::new();
            rejected.read_to_string(&mut reply).expect("read rejected");
            assert!(
                reply.starts_with(&format!("HTTP/1.1 {expected}")),
                "{extra:?}: {reply}"
            );
        }
        broker.stop();
    }

    #[test]
    fn broker_checks_ip_deny_rules_against_resolved_addresses() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        upstream.set_nonblocking(true).expect("nonblocking");
        let port = upstream.local_addr().expect("addr").port();
        let allow = format!("localhost:{port}");
        let deny = format!("127.0.0.1:{port}");
        let captured = Arc::new(Captured::default());
        let broker = Broker::start(
            policy(NetworkMode::Allowlist, &[&allow], &[&deny]),
            None,
            Some(captured.clone()),
            None,
            None,
        )
        .expect("broker starts");
        let header = auth(&broker);
        for request in [
            format!(
                "GET http://localhost:{port}/ HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\n\r\n"
            ),
            format!(
                "CONNECT localhost:{port} HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\n\r\n"
            ),
        ] {
            let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("timeout");
            client.write_all(request.as_bytes()).expect("write");
            let mut response = String::new();
            client.read_to_string(&mut response).expect("read");
            assert!(response.starts_with("HTTP/1.1 403 Forbidden"), "{response}");
        }
        let events = captured.0.lock().expect("captured");
        assert_eq!(events.len(), 2, "{events:?}");
        assert_eq!(events[0].host, "localhost");
        assert_eq!(events[0].port, port);
        assert_eq!(events[0].reason, "deny rule");
        drop(events);
        match upstream.accept() {
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Ok(_) => panic!("broker connected to an IP denied by a deny rule"),
            Err(error) => panic!("upstream accept: {error}"),
        }
        broker.stop();
    }

    #[test]
    fn broker_rejects_connections_past_the_active_handler_cap() {
        let broker = start(policy(NetworkMode::Allowlist, &["example.com"], &[]), None);
        let mut idle = Vec::new();
        for _ in 0..MAX_ACTIVE_HANDLERS {
            idle.push(TcpStream::connect(("127.0.0.1", broker.port)).expect("idle connect"));
        }
        std::thread::sleep(Duration::from_millis(500));
        let mut overflow = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        overflow
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        let mut response = String::new();
        overflow.read_to_string(&mut response).expect("read 503");
        assert!(
            response.starts_with("HTTP/1.1 503 Service Unavailable"),
            "{response}"
        );
        drop(overflow);
        drop(idle);
        broker.stop();
    }

    #[test]
    fn broker_rejects_malformed_headers_and_unsupported_targets() {
        let broker = start(policy(NetworkMode::Allowlist, &["example.com"], &[]), None);
        let header = auth(&broker);
        let reject = |request: Vec<u8>| {
            let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("timeout");
            client.write_all(&request).expect("write");
            let mut response = String::new();
            client.read_to_string(&mut response).expect("read");
            assert!(
                response.starts_with("HTTP/1.1 400 Bad Request"),
                "{response}"
            );
        };
        let base = format!("GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\n{header}\r\n");
        for malformed in [
            "Bad Header: value\r\n",
            ": value\r\n",
            "MissingColon\r\n",
            " Space: value\r\n",
            "X-Nul: va\0lue\r\n",
            "X-Cr: va\rrue\r\n",
            "X-Lf: va\nlue\r\n",
            "X-Del: \x7f\r\n",
        ] {
            let mut request = base.as_bytes().to_vec();
            request.extend_from_slice(malformed.as_bytes());
            request.extend_from_slice(b"\r\n");
            reject(request);
        }
        for target in [
            "https://example.com/",
            "ftp://example.com/",
            "example.com:80",
        ] {
            let request = format!("GET {target} HTTP/1.1\r\nHost: example.com\r\n{header}\r\n\r\n");
            reject(request.into_bytes());
        }
        reject(format!("GET / HTTP/1.1\r\n{header}\r\n\r\n").into_bytes());
        reject(format!("OPTIONS * HTTP/1.1\r\n{header}\r\n\r\n").into_bytes());
        broker.stop();
    }

    #[test]
    fn broker_forwards_origin_and_asterisk_targets_with_a_host_header() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        let port = upstream.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            for expected in ["GET /origin HTTP/1.1\r\n", "OPTIONS * HTTP/1.1\r\n"] {
                let (mut connection, _) = upstream.accept().expect("accept");
                connection
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .expect("timeout");
                let mut raw = Vec::new();
                let mut buffer = [0_u8; 1024];
                let split = loop {
                    let n = connection.read(&mut buffer).expect("read request");
                    assert!(n > 0);
                    raw.extend_from_slice(&buffer[..n]);
                    if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n")
                    {
                        break position + 4;
                    }
                };
                let head = String::from_utf8_lossy(&raw[..split]).to_string();
                assert!(head.starts_with(expected), "{head}");
                assert!(
                    head.contains(&format!("Host: localhost:{port}\r\n")),
                    "{head}"
                );
                connection
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .expect("write response");
            }
        });
        let rule = format!("localhost:{port}");
        let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
        let header = auth(&broker);
        for request in [
            format!(
                "GET /origin HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nConnection: close\r\n\r\n"
            ),
            format!(
                "OPTIONS * HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nConnection: close\r\n\r\n"
            ),
        ] {
            let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
            client
                .set_read_timeout(Some(Duration::from_secs(3)))
                .expect("timeout");
            client.write_all(request.as_bytes()).expect("write");
            let mut response = String::new();
            client.read_to_string(&mut response).expect("read");
            assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        }
        broker.stop();
        server.join().expect("upstream thread");
    }

    #[test]
    fn broker_handles_expect_continue_and_rejects_other_expectations() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        let port = upstream.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = upstream.accept().expect("accept");
            connection
                .set_read_timeout(Some(Duration::from_secs(3)))
                .expect("timeout");
            let mut raw = Vec::new();
            let mut buffer = [0_u8; 1024];
            let split = loop {
                let n = connection.read(&mut buffer).expect("read request");
                assert!(n > 0);
                raw.extend_from_slice(&buffer[..n]);
                if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                    break position + 4;
                }
            };
            let head = String::from_utf8_lossy(&raw[..split]).to_string();
            assert!(head.starts_with("POST /expect HTTP/1.1\r\n"), "{head}");
            assert!(
                !head.to_ascii_lowercase().contains("expect:"),
                "Expect should be stripped upstream: {head}"
            );
            while raw.len() < split + 4 {
                let n = connection.read(&mut buffer).expect("read body");
                assert!(n > 0);
                raw.extend_from_slice(&buffer[..n]);
            }
            assert_eq!(&raw[split..split + 4], b"BODY");
            connection
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .expect("write response");
        });
        let rule = format!("localhost:{port}");
        let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
        let header = auth(&broker);
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        client
            .write_all(
                format!(
                    "POST http://localhost:{port}/expect HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nExpect: 100-continue\r\nContent-Length: 4\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write headers");
        let mut interim = Vec::new();
        let mut buffer = [0_u8; 256];
        loop {
            let n = client.read(&mut buffer).expect("read interim");
            assert!(n > 0, "broker closed before 100 Continue");
            interim.extend_from_slice(&buffer[..n]);
            if let Some(position) = interim.windows(4).position(|window| window == b"\r\n\r\n") {
                assert_eq!(&interim[..position + 4], b"HTTP/1.1 100 Continue\r\n\r\n");
                break;
            }
        }
        client.write_all(b"BODY").expect("write body");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read response");
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(response.ends_with("ok"), "{response}");
        server.join().expect("upstream thread");

        let mut rejected = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        rejected
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        rejected
            .write_all(
                format!(
                    "POST http://localhost:{port}/expect HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nExpect: 123-continue\r\nContent-Length: 4\r\n\r\nBODY"
                )
                .as_bytes(),
            )
            .expect("write unexpected expectation");
        let mut id = String::new();
        rejected.read_to_string(&mut id).expect("read 417");
        assert!(id.starts_with("HTTP/1.1 417 Expectation Failed"), "{id}");
        broker.stop();
    }

    #[test]
    fn dial_candidates_respects_deadline_slices_candidates_and_shutdown() {
        let stopping = Arc::new(AtomicBool::new(false));
        let connections = Connections::new(stopping.clone());
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("listener");
        let reachable = listener.local_addr().expect("addr");
        let unreachable = SocketAddr::from(([127, 0, 0, 1], 1));
        let deadline = Instant::now() + Duration::from_secs(5);
        let slice = Duration::from_millis(25);
        let mut seen = Vec::new();
        let stream = dial_candidates(
            &[unreachable, reachable],
            &connections,
            deadline,
            slice,
            |address, timeout| {
                seen.push((*address, timeout));
                if *address == unreachable {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::ConnectionRefused,
                        "refused",
                    ))
                } else if seen.len() == 2 {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::WouldBlock,
                        "try again",
                    ))
                } else {
                    TcpStream::connect_timeout(address, timeout)
                }
            },
        )
        .expect("second candidate connects after a retry");
        assert_eq!(
            seen.iter().map(|(address, _)| *address).collect::<Vec<_>>(),
            vec![unreachable, reachable, reachable]
        );
        assert!(seen.iter().all(|(_, timeout)| *timeout <= slice));
        drop(stream);
        drop(listener);

        let mut dialed = false;
        let expired = dial_candidates(&[reachable], &connections, Instant::now(), slice, |_, _| {
            dialed = true;
            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"))
        });
        assert!(expired.is_none());
        assert!(!dialed, "expired deadline should not start a dial");

        stopping.store(true, Ordering::SeqCst);
        let mut dialed = false;
        let stopped = dial_candidates(
            &[reachable],
            &connections,
            Instant::now() + Duration::from_secs(1),
            slice,
            |_, _| {
                dialed = true;
                Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"))
            },
        );
        assert!(stopped.is_none());
        assert!(!dialed, "stopping broker should not start a dial");

        stopping.store(false, Ordering::SeqCst);
        let mut attempts = 0;
        let start = Instant::now();
        let timed_out = dial_candidates(
            &[reachable],
            &connections,
            start + Duration::from_millis(15),
            Duration::from_millis(2),
            |_, timeout| {
                attempts += 1;
                assert!(timeout <= Duration::from_millis(2));
                Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"))
            },
        );
        assert!(timed_out.is_none());
        assert!(attempts > 1, "timed-out slices should be retried");
        assert!(start.elapsed() >= Duration::from_millis(15));

        let mut calls = 0;
        let cancelled = dial_candidates(
            &[reachable],
            &connections,
            Instant::now() + Duration::from_secs(1),
            slice,
            |_, _| {
                calls += 1;
                stopping.store(true, Ordering::SeqCst);
                Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"))
            },
        );
        assert!(cancelled.is_none());
        assert_eq!(calls, 1, "shutdown should interrupt retrying a slice");
    }

    #[test]
    fn accept_loop_retries_transient_errors_until_shutdown() {
        let shutdown = Arc::new(AtomicBool::new(false));
        let state = AcceptState {
            policy: Arc::new(policy(NetworkMode::Allowlist, &["example.com"], &[])),
            audit: Audit {
                path: None,
                sink: None,
                session_id: None,
                redactor: None,
            },
            credentials: Arc::new(Mutex::new(HashMap::new())),
            connections: Connections::new(shutdown.clone()),
            handlers: Handlers::new(),
            resolver: Resolver::system(),
        };
        let mut calls = 0;
        let start = Instant::now();
        accept_loop_with(
            || -> std::io::Result<(TcpStream, SocketAddr)> {
                calls += 1;
                let kind = match calls {
                    1 => std::io::ErrorKind::Interrupted,
                    2 => std::io::ErrorKind::WouldBlock,
                    _ => std::io::ErrorKind::Other,
                };
                if calls == 4 {
                    shutdown.store(true, Ordering::SeqCst);
                }
                Err(std::io::Error::new(kind, "transient accept failure"))
            },
            shutdown.clone(),
            state,
        );
        assert_eq!(calls, 4);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "accept loop should stop once shutdown is observed"
        );
    }

    #[test]
    fn host_header_formats_default_ports_and_brackets_ipv6() {
        assert_eq!(format_host_header("example.com", 80, 80), "example.com");
        assert_eq!(format_host_header("example.com", 443, 443), "example.com");
        assert_eq!(
            format_host_header("example.com", 8080, 80),
            "example.com:8080"
        );
        assert_eq!(format_host_header("::1", 443, 443), "[::1]");
        assert_eq!(format_host_header("::1", 8443, 80), "[::1]:8443");
    }

    fn layout_for(workspace: &Path) -> Layout {
        Layout::from_context(&ExecutorContext {
            workspace: workspace.to_path_buf(),
            session_dir: None,
            session_id: None,
            home: None,
            servo_home: None,
            user_config: None,
            temp_dir: std::env::temp_dir(),
            read_deny: Vec::new(),
            policy: NetworkPolicy::default(),
            audit_path: None,
            audit: None,
            redactor: None,
        })
    }

    fn rendered(layout: Layout) -> String {
        Profile {
            writable: layout.writable,
            protected: layout.protected,
            read_deny: layout.read_deny,
            own_session: layout.own_session,
            scratch: layout.scratch,
            write_denied: layout.write_denied,
            write_denied_entries: layout.write_denied_entries,
            write_denied_patterns: layout.write_denied_patterns,
            policy: NetworkPolicy::default(),
            broker_port: None,
        }
        .render(None, "servo-t-0", None)
    }

    fn project_file_denies(layout: &Layout) -> Vec<PathBuf> {
        layout
            .write_denied_entries
            .iter()
            .filter(|path| path.file_name().is_some_and(|name| name == ".servo.json"))
            .cloned()
            .collect()
    }

    fn project_file_rule(path: &Path) -> String {
        format!(
            "(deny file-write* (literal {}) (with message \"servo-t-0\"))",
            quote(path.to_str().expect("path"))
        )
    }

    /// A canonical scratch directory, so expected paths match what the layout
    /// resolves.
    fn canonical_scratch() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("scratch dir");
        let path = std::fs::canonicalize(dir.path()).expect("canonical");
        (dir, path)
    }

    #[test]
    fn the_project_file_is_write_denied_where_the_repository_root_is_the_working_directory() {
        let (_dir, workspace) = canonical_scratch();
        std::fs::create_dir(workspace.join(".git")).expect("git dir");

        let layout = layout_for(&workspace);

        // The file does not exist, and the rule is for its name all the same.
        let file = workspace.join(".servo.json");
        assert!(!file.exists());
        assert_eq!(project_file_denies(&layout), vec![file.clone()]);
        assert!(rendered(layout).contains(&project_file_rule(&file)));
    }

    #[test]
    fn the_project_file_is_write_denied_at_every_directory_from_the_root_to_a_nested_working_directory()
     {
        let (_dir, root) = canonical_scratch();
        std::fs::create_dir(root.join(".git")).expect("git dir");
        let workspace = root.join("packages/app");
        std::fs::create_dir_all(&workspace).expect("workspace");
        // Servo reads this one even though the session starts below it.
        std::fs::write(root.join(".servo.json"), "{}").expect("root file");

        let layout = layout_for(&workspace);

        let expected = vec![
            root.join(".servo.json"),
            root.join("packages/.servo.json"),
            root.join("packages/app/.servo.json"),
        ];
        assert_eq!(project_file_denies(&layout), expected);
        let profile = rendered(layout);
        for file in &expected {
            assert!(profile.contains(&project_file_rule(file)), "{profile}");
        }
    }

    #[test]
    fn a_git_file_marks_the_project_root_like_a_git_directory() {
        let (_dir, root) = canonical_scratch();
        // A linked worktree's `.git` is a file.
        std::fs::write(root.join(".git"), "gitdir: /elsewhere\n").expect("git file");
        let workspace = root.join("sub");
        std::fs::create_dir(&workspace).expect("workspace");

        let layout = layout_for(&workspace);

        assert_eq!(
            project_file_denies(&layout),
            vec![root.join(".servo.json"), root.join("sub/.servo.json")]
        );
    }

    #[test]
    fn outside_a_repository_only_the_working_directorys_project_file_is_write_denied() {
        let (_dir, outer) = canonical_scratch();
        let workspace = outer.join("inner");
        std::fs::create_dir(&workspace).expect("workspace");
        assert!(
            workspace.ancestors().all(|dir| !dir.join(".git").exists()),
            "the scratch directory must not sit inside a repository"
        );
        // Servo ignores a project file above the working directory here.
        std::fs::write(outer.join(".servo.json"), "{}").expect("outer file");

        let layout = layout_for(&workspace);

        assert_eq!(
            project_file_denies(&layout),
            vec![workspace.join(".servo.json")]
        );
    }

    #[test]
    fn the_project_file_denies_come_after_the_workspace_allow_and_leave_the_allows_alone() {
        let (_dir, workspace) = canonical_scratch();
        std::fs::create_dir(workspace.join(".git")).expect("git dir");
        let layout = layout_for(&workspace);
        assert_eq!(layout.writable, vec![workspace.clone()]);
        let expected_allows: Vec<String> = layout
            .writable
            .iter()
            .map(|path| {
                format!(
                    "(allow file-write* (subpath {}))",
                    quote(path.to_str().expect("path"))
                )
            })
            .chain(["(allow file-write* (literal \"/dev/null\"))".to_owned()])
            .collect();

        let profile = rendered(layout);

        let lines: Vec<&str> = profile.lines().collect();
        let allows: Vec<&str> = lines
            .iter()
            .copied()
            .filter(|line| line.starts_with("(allow file-write*"))
            .collect();
        assert_eq!(allows, expected_allows);
        let allow = lines
            .iter()
            .position(|line| *line == expected_allows[0])
            .expect("workspace allow");
        let deny = lines
            .iter()
            .position(|line| *line == project_file_rule(&workspace.join(".servo.json")))
            .expect("project file deny");
        assert!(allow < deny, "{profile}");
    }

    #[test]
    fn the_working_directory_and_its_parents_cannot_be_moved_away_from_the_project_file() {
        let (_dir, outer) = canonical_scratch();
        let workspace = outer.join("inner");
        std::fs::create_dir(&workspace).expect("workspace");

        let layout = layout_for(&workspace);

        // A rule names a path, so renaming the directory that holds it would
        // take the file out from under the rule.
        for dir in [&workspace, &outer] {
            assert!(
                layout.write_denied_entries.contains(dir),
                "{} can be moved: {:?}",
                dir.display(),
                layout.write_denied_entries
            );
        }
    }

    /// What a command cannot do to the project file in `cwd`, whether or not it
    /// exists yet, and what it can still do to its neighbors.
    #[cfg(target_os = "macos")]
    async fn assert_project_file_protected(executor: &Arc<dyn Executor>, cwd: &Path) {
        let file = cwd.join(".servo.json");
        std::fs::write(cwd.join("other.json"), "other").expect("neighbor");

        let create = [
            "echo '{}' > .servo.json",
            "ln other.json .servo.json",
            "ln -s other.json .servo.json",
            "mv other.json .servo.json",
            "cp other.json .servo.json",
        ]
        .map(str::to_owned);
        assert_protected_actions_denied(executor, cwd, &create).await;
        assert!(
            std::fs::symlink_metadata(&file).is_err(),
            "the project file was created"
        );

        let (ok, output) = shell(executor, cwd, "echo '{}' > fresh.json && cat fresh.json").await;
        assert!(ok, "a neighbor should be writable: {output}");
        assert_eq!(output, "{}\n");

        std::fs::write(&file, "original").expect("project file");
        let change = [
            "echo '{}' > .servo.json",
            "echo '{}' >> .servo.json",
            ": > .servo.json",
            "rm .servo.json",
            "mv .servo.json moved.json",
            "mv other.json .servo.json",
            "ln -f other.json .servo.json",
        ]
        .map(str::to_owned);
        assert_protected_actions_denied(executor, cwd, &change).await;
        assert_eq!(
            std::fs::read_to_string(&file).expect("project file"),
            "original"
        );
        assert!(!cwd.join("moved.json").exists());
        assert_eq!(
            std::fs::read_to_string(cwd.join("other.json")).expect("neighbor"),
            "other"
        );
    }

    /// Moving the directory away and back would swap the project file under the
    /// rule that names it.
    #[cfg(target_os = "macos")]
    async fn assert_directories_cannot_be_moved(
        executor: &Arc<dyn Executor>,
        cwd: &Path,
        directories: &[&Path],
    ) {
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        let moves: Vec<String> = directories
            .iter()
            .map(|dir| {
                format!(
                    "mv {} {}",
                    shell_quote(dir),
                    shell_quote(&elsewhere.path().join("moved"))
                )
            })
            .collect();
        assert_protected_actions_denied(executor, cwd, &moves).await;
        for dir in directories {
            assert!(dir.is_dir(), "{} was moved", dir.display());
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn sandbox_exec_protects_the_project_file_where_the_repository_root_is_the_working_directory()
     {
        let root = home_scratch("project-root");
        let repo = std::fs::canonicalize(root.path())
            .expect("canonical")
            .join("repo");
        std::fs::create_dir_all(repo.join(".git")).expect("repository");
        let executor = executor_in(root.path(), &repo);

        assert_project_file_protected(&executor, &repo).await;
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn sandbox_exec_protects_the_project_file_in_a_working_directory_below_the_root() {
        let root = home_scratch("project-nested");
        let repo = std::fs::canonicalize(root.path())
            .expect("canonical")
            .join("repo");
        let packages = repo.join("packages");
        let app = packages.join("app");
        std::fs::create_dir_all(repo.join(".git")).expect("repository");
        std::fs::create_dir_all(&app).expect("working directory");
        let executor = executor_in(root.path(), &app);

        assert_project_file_protected(&executor, &app).await;
        assert_directories_cannot_be_moved(&executor, &app, &[&app, &packages, &repo]).await;

        // A grant that opens the directories above makes them writable, but not
        // their project files: those are what Servo reads from the root down.
        let grant = Some(Grant::Capabilities(Capabilities {
            write: vec![repo.to_string_lossy().into_owned()],
            network: None,
        }));
        let neighbor = format!("echo ok > {}", shell_quote(&packages.join("neighbor.json")));
        let (status, _) = run_granted(&executor, &app, &neighbor, grant.clone()).await;
        assert!(
            status.success(),
            "the grant should open {}",
            packages.display()
        );
        for file in [repo.join(".servo.json"), packages.join(".servo.json")] {
            let write = format!("echo '{{}}' > {}", shell_quote(&file));
            let (status, _) = run_granted(&executor, &app, &write, grant.clone()).await;
            assert!(!status.success(), "{} was written", file.display());
            assert!(!file.exists());
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_refused_project_file_write_is_not_offered_a_grant() {
        let root = home_scratch("project-grant");
        let repo = std::fs::canonicalize(root.path())
            .expect("canonical")
            .join("repo");
        let app = repo.join("app");
        std::fs::create_dir_all(repo.join(".git")).expect("repository");
        std::fs::create_dir_all(&app).expect("working directory");
        let executor = executor_in(root.path(), &app);

        // One in the working directory, where it is refused by the rule, and one
        // above it, where it is refused for being outside the workspace.
        for file in [app.join(".servo.json"), repo.join(".servo.json")] {
            let write = format!("echo '{{}}' > {}", shell_quote(&file));
            let (status, denials) = run_granted(&executor, &app, &write, None).await;
            assert!(!status.success(), "{} was written", file.display());
            assert!(
                !denials.is_empty(),
                "no refusal was read for {}",
                file.display()
            );
            assert_eq!(
                executor.grant_for(&denials),
                None,
                "a grant cannot lift the rule on {}",
                file.display()
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn sandbox_exec_protects_a_project_file_anywhere_below_the_working_directory() {
        let root = home_scratch("project-below");
        // Dots and a plus in the name, which the rule must escape to match it.
        let workspace = std::fs::canonicalize(root.path())
            .expect("canonical")
            .join("pkg.v1+x");
        let nested = workspace.join("a/b");
        std::fs::create_dir_all(&nested).expect("nested directory");
        std::fs::write(nested.join("other.json"), "other").expect("neighbor");
        let executor = executor_in(root.path(), &workspace);

        let create = [
            "echo '{}' > a/.servo.json",
            "echo '{}' > a/b/.servo.json",
            "ln a/b/other.json a/b/.servo.json",
            "ln -s other.json a/b/.servo.json",
            "mv a/b/other.json a/b/.servo.json",
            "cp a/b/other.json a/b/.servo.json",
        ]
        .map(str::to_owned);
        assert_protected_actions_denied(&executor, &workspace, &create).await;
        assert!(std::fs::symlink_metadata(nested.join(".servo.json")).is_err());
        assert!(std::fs::symlink_metadata(workspace.join("a/.servo.json")).is_err());

        std::fs::write(nested.join(".servo.json"), "original").expect("project file");
        let change = [
            "echo '{}' > a/b/.servo.json",
            "echo '{}' >> a/b/.servo.json",
            ": > a/b/.servo.json",
            "rm a/b/.servo.json",
            "mv a/b/.servo.json a/b/moved.json",
            "mv a/b/other.json a/b/.servo.json",
            "ln -f a/b/other.json a/b/.servo.json",
        ]
        .map(str::to_owned);
        assert_protected_actions_denied(&executor, &workspace, &change).await;
        assert_eq!(
            std::fs::read_to_string(nested.join(".servo.json")).expect("project file"),
            "original"
        );
        assert!(!nested.join("moved.json").exists());

        // Only that exact name: its neighbors and look-alikes are still writable.
        let script = "echo '{}' > a/b/fresh.json && \
            echo x > a/b/x.servo.json && \
            echo x > a/b/.servo.json.bak && \
            mkdir a/b/.servo.json.d && \
            echo x > a/b/.servo.json.d/inner";
        let (ok, output) = shell(&executor, &workspace, script).await;
        assert!(ok, "look-alikes should be writable: {output}");
        for name in [
            "fresh.json",
            "x.servo.json",
            ".servo.json.bak",
            ".servo.json.d/inner",
        ] {
            assert!(nested.join(name).exists(), "{name} was not written");
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn sandbox_exec_protects_the_project_file_outside_a_repository() {
        let root = home_scratch("project-bare");
        let outer = std::fs::canonicalize(root.path()).expect("canonical");
        let workspace = outer.join("work");
        std::fs::create_dir(&workspace).expect("working directory");
        assert!(
            workspace.ancestors().all(|dir| !dir.join(".git").exists()),
            "the scratch directory must not sit inside a repository"
        );
        let executor = executor_in(root.path(), &workspace);

        assert_project_file_protected(&executor, &workspace).await;
        assert_directories_cannot_be_moved(&executor, &workspace, &[&workspace]).await;
    }

    #[test]
    fn a_project_file_is_write_denied_at_any_depth_below_the_working_directory() {
        let (_dir, workspace) = canonical_scratch();
        std::fs::create_dir(workspace.join(".git")).expect("git dir");

        let layout = layout_for(&workspace);

        // The scratch directory's name starts with a dot, which the pattern escapes.
        let escaped = workspace.to_str().expect("path").replace('.', "\\.");
        let pattern = format!("^{escaped}/(.*/)?\\.servo\\.json$");
        assert!(
            layout.write_denied_patterns.contains(&pattern),
            "missing {pattern} in {:?}",
            layout.write_denied_patterns
        );
        let rule = format!(
            "(deny file-write* (regex {}) (with message \"servo-t-0\"))",
            quote(&pattern)
        );
        assert!(rendered(layout).contains(&rule));
    }

    #[test]
    fn the_project_file_pattern_escapes_regex_metacharacters_in_the_workspace() {
        assert_eq!(
            project_file_pattern(Path::new("/work/pkg.v1+x/")),
            Some("^/work/pkg\\.v1\\+x/(.*/)?\\.servo\\.json$".to_owned())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_workspace_that_is_not_text_gets_no_project_file_pattern() {
        use std::os::unix::ffi::OsStrExt as _;

        let workspace = Path::new(std::ffi::OsStr::from_bytes(b"/work/\xff"));

        assert_eq!(project_file_pattern(workspace), None);
    }

    #[test]
    fn resolved_local_addresses_are_blocked_by_default() {
        let hostname_only = policy(NetworkMode::Allowlist, &["local.test:80"], &[]);
        for address in [
            "127.0.0.1",
            "10.0.0.5",
            "172.16.0.9",
            "192.168.1.20",
            "169.254.1.1",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "::ffff:127.0.0.1",
            "fe80::1",
            "fc00::1",
        ] {
            let address = address.parse().expect("address");
            assert_eq!(
                resolved_denial_reason(&hostname_only, &[], "local.test", 80, address),
                Some("local or private address"),
                "{address}"
            );
        }
        assert_eq!(
            resolved_denial_reason(
                &hostname_only,
                &[],
                "public.test",
                80,
                "93.184.216.34".parse().expect("address")
            ),
            None
        );
        let explicit_ip = policy(NetworkMode::Allowlist, &["10.0.0.5:80"], &[]);
        assert_eq!(
            resolved_denial_reason(
                &explicit_ip,
                &[],
                "10.0.0.5",
                80,
                "10.0.0.5".parse().expect("address")
            ),
            None
        );
        let explicit_localhost = policy(NetworkMode::Allowlist, &["localhost:80"], &[]);
        assert_eq!(
            resolved_denial_reason(
                &explicit_localhost,
                &[],
                "localhost",
                80,
                "127.0.0.1".parse().expect("address")
            ),
            None
        );
        assert_eq!(
            resolved_denial_reason(
                &explicit_localhost,
                &[],
                "localhost",
                80,
                "10.0.0.5".parse().expect("address")
            ),
            Some("local or private address")
        );
    }

    #[test]
    fn broker_denies_a_resolved_private_address_even_when_the_host_is_allowed() {
        let resolver = Resolver(Arc::new(|_, port| {
            Ok(vec![SocketAddr::new(
                "10.1.2.3".parse().expect("address"),
                port,
            )])
        }));
        let broker = Broker::start_with(
            policy(NetworkMode::Allowlist, &["local.test"], &[]),
            None,
            None,
            None,
            None,
            resolver,
        )
        .expect("broker starts");
        let token = broker
            .credential(Some("call-1"), Vec::new())
            .expect("token");
        assert!(through(&broker, &token, "local.test").contains("403"));
        assert_eq!(
            broker.refusals(&token),
            vec![Denial::new(PROXY_DENIED, "local.test:80")]
        );
    }

    #[test]
    fn connect_requires_an_allow_rule_with_an_explicit_port() {
        let broker = start(policy(NetworkMode::Allowlist, &["example.com"], &[]), None);
        let token = broker
            .credential(Some("call-1"), Vec::new())
            .expect("token");
        let header = format!(
            "Proxy-Authorization: Basic {}",
            BASE64.encode(format!("servo:{token}"))
        );
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        client
            .write_all(
                format!(
                    "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n{header}\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 403 Forbidden"), "{response}");
        assert_eq!(
            broker.refusals(&token),
            vec![Denial::new(PROXY_REFUSAL, "example.com:443")]
        );
    }

    #[test]
    fn relay_tunnel_closes_at_its_deadline() {
        let client_listener = TcpListener::bind(("127.0.0.1", 0)).expect("client listener");
        let client = TcpStream::connect(client_listener.local_addr().expect("addr"))
            .expect("client connect");
        let (_client_peer, _) = client_listener.accept().expect("client accept");
        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).expect("upstream listener");
        let upstream = TcpStream::connect(upstream_listener.local_addr().expect("addr"))
            .expect("upstream connect");
        let (_upstream_peer, _) = upstream_listener.accept().expect("upstream accept");
        let started = Instant::now();
        let relay = std::thread::spawn(move || {
            relay_tunnel(
                client,
                upstream,
                Instant::now() + Duration::from_millis(400),
            )
        });
        relay.join().expect("relay thread").expect("relay result");
        assert!(started.elapsed() >= Duration::from_millis(300));
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "tunnel outlived its deadline by {:?}",
            started.elapsed()
        );
    }
}
