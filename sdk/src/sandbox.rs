//! Sandbox policy and posture: what a selected executor enforces, and what the
//! surfaces show a person about it.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::protocol::{DEFAULT_WEB_PORT, NetworkPolicy};
use crate::{Executor, SessionId, WEB_DIR, WEB_PORTS_FILE};

/// The type of the record of a connection that was refused.
pub const NETWORK_DENIED: &str = "network.denied";

/// The most ports one job may name to listen on.
pub const MAX_LISTEN_PORTS: usize = 4;
/// The lowest port a job may listen on.
pub const MIN_UNPRIVILEGED_PORT: u16 = 1024;
/// The ports that belong to the web interface, whether it runs or not: its own, and those the
/// owner chose for it before. A browser trusts whoever answers there, so no command in the
/// sandbox may listen on one or connect to it.
#[must_use]
pub fn web_ports(servo_home: Option<&Path>) -> Vec<u16> {
    let file = servo_home.map(|home| home.join(WEB_DIR).join(WEB_PORTS_FILE));
    let kept = file.and_then(|file| std::fs::read(file).ok());
    let mut ports: Vec<u16> = kept
        .and_then(|kept| serde_json::from_slice(&kept).ok())
        .unwrap_or_default();
    ports.push(DEFAULT_WEB_PORT);
    ports.sort_unstable();
    ports.dedup();
    ports
}

/// Refuse a list of ports that no job could be allowed to listen on. `web` is the web
/// interface's ports, from [`web_ports`].
pub fn check_listen(ports: &[u16], web: &[u16]) -> crate::Result<()> {
    let refuse = |message: String| Err(crate::Error::Invalid(message));
    for (at, port) in ports.iter().enumerate() {
        if ports[..at].contains(port) {
            return refuse(format!("port {port} was named twice"));
        }
        if *port == 0 {
            return refuse("a job may not listen on port 0".to_owned());
        }
        if *port < MIN_UNPRIVILEGED_PORT {
            return refuse(format!(
                "port {port} is below {MIN_UNPRIVILEGED_PORT}, which a job may not listen on"
            ));
        }
        if web.contains(port) {
            return refuse(format!(
                "port {port} is Servo's own, which a job may not listen on"
            ));
        }
    }
    if ports.len() > MAX_LISTEN_PORTS {
        return refuse(format!(
            "a job may listen on at most {MAX_LISTEN_PORTS} ports"
        ));
    }
    Ok(())
}

/// What one executor enforces, for status, the prompt, and diagnostics.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SandboxPosture {
    /// The selected executor id.
    pub executor: String,
    /// Whether the executor can start commands on this machine.
    pub available: bool,
    /// Whether commands are confined at all.
    pub sandboxed: bool,
    /// One line describing the confinement.
    pub summary: String,
    /// The workspace root, when a session context is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// Writable directories, as shown to a person.
    #[serde(default)]
    pub writable_paths: Vec<PathBuf>,
    /// Read-denied paths, as shown to a person.
    #[serde(default)]
    pub protected_paths: Vec<PathBuf>,
    /// The effective network policy.
    pub network: NetworkPolicy,
    /// The loopback egress broker's address, when allowlist mode is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_broker: Option<String>,
    /// Hosted plugin commands run outside this executor's containment.
    #[serde(default)]
    pub hosted_boundary_outside_containment: bool,
    /// Always zero.
    #[serde(default)]
    pub escalation_grants: u32,
    /// Whether it can keep a session, or an agent, from writing to the project.
    #[serde(default)]
    pub keeps_read_only: bool,
}

impl SandboxPosture {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        executor: String,
        available: bool,
        sandboxed: bool,
        summary: String,
        workspace: Option<PathBuf>,
        writable_paths: Vec<PathBuf>,
        protected_paths: Vec<PathBuf>,
        network: NetworkPolicy,
        egress_broker: Option<String>,
        hosted_boundary_outside_containment: bool,
        escalation_grants: u32,
    ) -> Self {
        Self {
            executor,
            available,
            sandboxed,
            summary,
            workspace,
            writable_paths,
            protected_paths,
            network,
            egress_broker,
            hosted_boundary_outside_containment,
            escalation_grants,
            keeps_read_only: false,
        }
    }

    #[must_use]
    pub fn with_keeps_read_only(mut self, keeps_read_only: bool) -> Self {
        self.keeps_read_only = keeps_read_only;
        self
    }

    /// A posture derived from an executor's own description and policy.
    #[must_use]
    pub fn from_executor(executor: &dyn Executor, available: bool) -> Self {
        let info = executor.info();
        let posture = executor.posture();
        Self {
            executor: executor.id().to_owned(),
            available,
            sandboxed: info.sandboxed,
            summary: info.summary,
            workspace: posture.workspace,
            writable_paths: posture.writable_paths,
            protected_paths: posture.protected_paths,
            network: posture.network,
            egress_broker: posture.egress_broker,
            hosted_boundary_outside_containment: posture.hosted_boundary_outside_containment,
            escalation_grants: posture.escalation_grants,
            keeps_read_only: posture.keeps_read_only,
        }
    }
}

/// One denied outbound connection, as an executor reports it.
///
/// The record carries only metadata about the destination and the denial: never
/// a request line, path, header, TLS payload, or credential the command used.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NetworkDenial {
    /// The session the command belongs to, when one is open.
    pub session_id: Option<SessionId>,
    /// The `bash` call whose process attempted the connection, when known.
    pub command_id: Option<String>,
    /// Normalized destination host.
    pub host: String,
    /// Destination port.
    pub port: u16,
    /// Why the policy refused it, in the executor's own words.
    pub reason: String,
    /// Milliseconds since the Unix epoch.
    pub timestamp_ms: u64,
}

impl NetworkDenial {
    /// A refusal attributed to no session or command yet.
    #[must_use]
    pub fn new(
        host: impl Into<String>,
        port: u16,
        reason: impl Into<String>,
        timestamp_ms: u64,
    ) -> Self {
        Self {
            session_id: None,
            command_id: None,
            host: host.into(),
            port,
            reason: reason.into(),
            timestamp_ms,
        }
    }

    with_fields!(
        with_session_id => session_id: Option<SessionId>,
        with_command_id => command_id: Option<String>,
    );
}

/// Where an executor sends denials so the harness can record them as events.
///
/// An executor stays independent of the session's event log: a host wires a
/// sink for the session it builds the executor for, and a status-only executor
/// has none.
pub trait AuditSink: Send + Sync {
    /// Record one denial. Called from an executor's own thread and must not
    /// block or panic; a sink that cannot record drops the record.
    fn record(&self, denial: &NetworkDenial);

    /// Report a problem persisting or delivering an audit record.
    fn warning(&self, _message: &str) {}
}

/// Redacts text the host is about to persist or display.
///
/// An executor has no session redactor of its own; the host passes one in
/// [`ExecutorContext`] so audit records and session events are redacted before
/// either is written.
pub trait TextRedactor: Send + Sync {
    /// Return `text` with host-known secrets removed.
    fn redact(&self, text: &str) -> String;
}

/// Environment variables a sandboxed command may inherit by default.
///
/// Values are exact names, except a trailing `*` matches a prefix (for example
/// `LC_*`). The shell adds its own trusted session, dispatcher, and pager
/// variables after this allowlist, so nothing here can remove them.
pub const DEFAULT_ENV_ALLOW: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_*",
    "TERM",
    "COLORTERM",
    "TZ",
    "TMPDIR",
    "TEMP",
    "TMP",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "CI",
    "NO_COLOR",
    "FORCE_COLOR",
    "CLICOLOR",
    "CLICOLOR_FORCE",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "GOPATH",
    "GOROOT",
    "GOMODCACHE",
    "GOCACHE",
    "GOTOOLCHAIN",
    "NVM_DIR",
    "NODE_PATH",
    "PNPM_HOME",
    "NPM_CONFIG_PREFIX",
    "YARN_CACHE_FOLDER",
    "VIRTUAL_ENV",
    "PYENV_ROOT",
    "CONDA_PREFIX",
    "CONDA_DEFAULT_ENV",
    "JAVA_HOME",
    "GRADLE_USER_HOME",
    "MAVEN_HOME",
    "CC",
    "CXX",
    "AR",
    "CFLAGS",
    "CXXFLAGS",
    "LDFLAGS",
    "PKG_CONFIG_PATH",
    "SDKROOT",
    "MACOSX_DEPLOYMENT_TARGET",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];

/// The default `sandbox.env_allow` list, as configuration strings.
#[must_use]
pub fn default_env_allow() -> Vec<String> {
    DEFAULT_ENV_ALLOW
        .iter()
        .map(|name| (*name).to_owned())
        .collect()
}

/// Whether `name` is covered by the allowlist `patterns`.
#[must_use]
pub fn env_allowed(name: &str, patterns: &[String]) -> bool {
    patterns
        .iter()
        .any(|pattern| match pattern.strip_suffix('*') {
            Some(prefix) => name.starts_with(prefix),
            None => name == pattern,
        })
}

/// What in a git directory decides which programs git runs. No sandboxed command writes
/// these.
pub const GIT_STEERS: [&str; 4] = ["config.worktree", "config", "hooks", "commondir"];

/// Whether `path`, relative to the workspace, is one of [`GIT_STEERS`] or below one, and so
/// kept from every sandboxed command. An executor closes at least these.
///
/// They count right in a folder whose name ends in `.git`, anywhere under its `modules`, and
/// in the entry of a linked worktree under its `worktrees`.
#[must_use]
pub fn steers_git(path: &Path) -> bool {
    let names: Vec<_> = path.iter().map(OsStr::to_string_lossy).collect();
    let names: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    let steers = |below: &[&str]| below.first().is_some_and(|name| GIT_STEERS.contains(name));
    (0..names.len()).any(|at| {
        let below = &names[at + 1..];
        names[at].ends_with(".git")
            && (steers(below)
                || match below.split_first() {
                    Some((&"modules", rest)) => (0..rest.len()).any(|at| steers(&rest[at..])),
                    Some((&"worktrees", [_, rest @ ..])) => steers(rest),
                    _ => false,
                })
    })
}

/// Per-session context an executor factory builds an executor for.
#[derive(Clone)]
#[non_exhaustive]
pub struct ExecutorContext {
    /// The workspace commands run in.
    pub workspace: PathBuf,
    /// The persisted session directory, when there is one.
    pub session_dir: Option<PathBuf>,
    /// The session that owns this executor, when one is open.
    pub session_id: Option<SessionId>,
    /// The user's home directory, when it can be resolved.
    pub home: Option<PathBuf>,
    /// The servo state and configuration home, when it exists.
    pub servo_home: Option<PathBuf>,
    /// The user config file in effect, which may live outside `servo_home`.
    pub user_config: Option<PathBuf>,
    /// The temporary directory commands may write to.
    pub temp_dir: PathBuf,
    /// Paths refused to sandboxed reads, in addition to core protections.
    pub read_deny: Vec<PathBuf>,
    /// Files the owner's entries guard, each with the verdict `ask` or `deny`.
    /// A spawn's [`FileAccess`](crate::FileAccess) says which `ask` rules it is
    /// let past. They add to every other protection and lift none.
    pub file_rules: Vec<crate::FileRule>,
    /// The effective network policy.
    pub policy: NetworkPolicy,
    /// Where denied connections are recorded, when auditing is wired.
    pub audit_path: Option<PathBuf>,
    /// Where denied connections are reported as session events, when wired.
    pub audit: Option<Arc<dyn AuditSink>>,
    /// The host's redaction boundary for audit records and events, when one is
    /// installed.
    pub redactor: Option<Arc<dyn TextRedactor>>,
    /// Whether commands get no write access to the workspace, or to the repository
    /// history a linked worktree can otherwise write. Only an executor whose factory
    /// [`enforces_read_only`](ExecutorFactory::enforces_read_only) holds to it.
    pub read_only: bool,
    /// The folders of the workspace that `read_only` leaves open, for a session that only
    /// waits to be let at its project. It also keeps the caches of package managers, which an
    /// ordinary read-only session cannot write. An executor leaves out each folder that a
    /// command could otherwise not write either.
    pub read_only_except: Option<Vec<PathBuf>>,
    /// Whether anything asks what commands were refused, which is so by default. When
    /// nothing does, an executor can leave out what it needs to know that. It refuses
    /// the same things either way.
    pub reads_denials: bool,
    /// What commands can read. Only an executor whose factory
    /// [`enforces_read_scope`](ExecutorFactory::enforces_read_scope) holds to it.
    pub reads: ReadScope,
}

/// What an executor lets commands read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReadScope {
    /// Everything but what is protected or denied.
    #[default]
    Open,
    /// These files and folders, the session's own directory, and the few files of the system
    /// that no program starts without. What is protected or denied stays closed also when it
    /// is below one of them. Commands write to their temporary folder and nowhere else, and
    /// nothing can be granted to one of them.
    Only(Vec<PathBuf>),
    /// The workspace, which commands also write unless the context is
    /// [read-only](ExecutorContext::read_only), and these files and folders as with
    /// [`Only`](Self::Only). Of the session they see what its commands put out and the
    /// programs it brings, and nothing else in the servo home.
    Workspace(Vec<PathBuf>),
}

impl fmt::Debug for ExecutorContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExecutorContext")
            .field("workspace", &self.workspace)
            .field("session_dir", &self.session_dir)
            .field("session_id", &self.session_id)
            .field("home", &self.home)
            .field("servo_home", &self.servo_home)
            .field("user_config", &self.user_config)
            .field("temp_dir", &self.temp_dir)
            .field("read_deny", &self.read_deny)
            .field("file_rules", &self.file_rules)
            .field("policy", &self.policy)
            .field("audit_path", &self.audit_path)
            .field("audit", &self.audit.as_ref().map(|_| "<sink>"))
            .field("redactor", &self.redactor.as_ref().map(|_| "<redactor>"))
            .field("read_only", &self.read_only)
            .field("read_only_except", &self.read_only_except)
            .field("reads_denials", &self.reads_denials)
            .field("reads", &self.reads)
            .finish()
    }
}

impl ExecutorContext {
    /// A context rooted at `workspace` with no session and the default policy.
    ///
    /// Every host path is supplied by the caller: the SDK never reads the
    /// process environment, so a plugin cannot observe a different session's
    /// home or configuration.
    #[must_use]
    pub fn new(
        workspace: impl Into<PathBuf>,
        home: Option<PathBuf>,
        servo_home: Option<PathBuf>,
        user_config: Option<PathBuf>,
        temp_dir: impl Into<PathBuf>,
    ) -> Self {
        let read_deny =
            crate::paths::resolve_read_deny(home.as_deref(), &crate::paths::default_read_deny());
        Self {
            workspace: workspace.into(),
            session_dir: None,
            session_id: None,
            home,
            servo_home,
            user_config,
            temp_dir: temp_dir.into(),
            read_deny,
            file_rules: Vec::new(),
            policy: NetworkPolicy::default(),
            audit_path: None,
            audit: None,
            redactor: None,
            read_only: false,
            read_only_except: None,
            reads_denials: true,
            reads: ReadScope::Open,
        }
    }

    with_fields!(
        with_session_dir => session_dir: Option<PathBuf>,
        with_session_id => session_id: Option<SessionId>,
        with_read_deny => read_deny: Vec<PathBuf>,
        with_file_rules => file_rules: Vec<crate::FileRule>,
        with_policy => policy: NetworkPolicy,
        with_audit_path => audit_path: Option<PathBuf>,
        with_audit => audit: Option<Arc<dyn AuditSink>>,
        with_redactor => redactor: Option<Arc<dyn TextRedactor>>,
        with_read_only => read_only: bool,
        with_read_only_except => read_only_except: Option<Vec<PathBuf>>,
        with_reads_denials => reads_denials: bool,
        with_reads => reads: ReadScope,
    );
}

/// A plugin that supplies one selectable sandbox executor.
///
/// The factory is registered at startup; a session asks it for an executor once
/// the workspace, session path, and network policy are known.
pub trait ExecutorFactory: Send + Sync {
    /// The `sandbox.mode` value this factory implements.
    fn id(&self) -> &str;

    /// Whether the executor can run on this machine, and why not when it cannot.
    fn availability(&self) -> crate::Result<()>;

    /// Build the executor for one session.
    fn create(&self, context: &ExecutorContext) -> crate::Result<std::sync::Arc<dyn Executor>>;

    /// Whether an executor built with [`ExecutorContext::read_only`] refuses every
    /// write to the project.
    fn enforces_read_only(&self) -> bool {
        false
    }

    /// Whether an executor built with a [`ReadScope`] other than [`ReadScope::Open`] holds to it.
    fn enforces_read_scope(&self) -> bool {
        false
    }

    /// The posture this factory would report for `context`.
    ///
    /// Status surfaces call this instead of [`ExecutorFactory::create`] when they
    /// only need the report. Factories that own resources such as a broker should
    /// override it to answer without starting them.
    fn posture(&self, context: &ExecutorContext) -> crate::Result<SandboxPosture> {
        self.create(context).map(|executor| executor.posture())
    }
}

#[cfg(test)]
mod tests;
