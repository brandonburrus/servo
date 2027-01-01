//! Sandbox policy and posture: what a selected executor enforces, and what the
//! surfaces show a person about it.

use std::ffi::OsStr;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{Executor, SessionId, WEB_DIR, WEB_PORTS_FILE};

/// Why a host that an allowlist does not name is refused.
pub const NOT_ON_ALLOWLIST: &str = "not on allowlist";
/// The type of the record of a connection that was refused.
pub const NETWORK_DENIED: &str = "network.denied";

/// How much network a command may use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum NetworkMode {
    /// No outbound network at all.
    #[default]
    Off,
    /// Only hosts named by the allowlist, reached through the session's loopback
    /// egress broker. Direct egress is denied.
    Allowlist,
    /// Outbound network with no host filter. User-level configuration only.
    Open,
}

impl NetworkMode {
    /// Parse the config spelling. `deny` is the documented alias for `off`.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "off" | "deny" => Some(Self::Off),
            "allowlist" => Some(Self::Allowlist),
            "open" => Some(Self::Open),
            _ => None,
        }
    }

    /// The spelling the configuration and status output use.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Allowlist => "allowlist",
            Self::Open => "open",
        }
    }
}

impl fmt::Display for NetworkMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One host and port a network allow or deny rule names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HostPort {
    /// Lower-case hostname or IP literal. A leading `*.` matches subdomains.
    pub host: String,
    /// Destination port; absent means every port.
    pub port: Option<u16>,
}

impl HostPort {
    /// Parse `host`, `host:port`, or `[ipv6]:port`.
    ///
    /// A leading `*.` names strict subdomains; the bare suffix needs its own
    /// rule. Hostnames are lower-cased and stripped of a trailing dot.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        let (host, port) = if let Some(rest) = value.strip_prefix('[') {
            let (host, tail) = rest.split_once(']')?;
            let port = match tail.strip_prefix(':') {
                Some(port) => Some(port.parse::<u16>().ok()?),
                None if tail.is_empty() => None,
                None => return None,
            };
            (host, port)
        } else {
            match value.rsplit_once(':') {
                Some((host, port)) if !host.contains(':') && !port.is_empty() => {
                    (host, Some(port.parse::<u16>().ok()?))
                }
                Some(_) if value.matches(':').count() == 1 => return None,
                _ => (value, None),
            }
        };
        if port == Some(0) {
            return None;
        }
        let host = normalize_host(host);
        if !valid_host(&host) {
            return None;
        }
        Some(Self { host, port })
    }

    /// The parsed IP address when this rule names an IP literal.
    #[must_use]
    pub fn ip_literal(&self) -> Option<IpAddr> {
        self.host
            .parse::<Ipv4Addr>()
            .map(IpAddr::V4)
            .or_else(|_| {
                self.host
                    .parse::<Ipv6Addr>()
                    .map(|address| canonical_ip(IpAddr::V6(address)))
            })
            .ok()
    }

    /// Whether this names the site at `host` and `port`. Without a port it is the one that a
    /// browser goes to for the name alone.
    #[must_use]
    pub fn is_site(&self, host: &str, port: u16) -> bool {
        self.matches(host, port) && (self.port.is_some() || matches!(port, 80 | 443))
    }

    /// Whether this rule matches a destination.
    #[must_use]
    pub fn matches(&self, host: &str, port: u16) -> bool {
        if let Some(rule_port) = self.port
            && rule_port != port
        {
            return false;
        }
        let host = normalize_host(host);
        let rule_host = normalize_host(&self.host);
        if let Some(suffix) = rule_host.strip_prefix("*.") {
            host.ends_with(&format!(".{suffix}"))
        } else {
            host == rule_host
        }
    }
}

/// Lower-case a host, strip one trailing dot and brackets, and canonicalize IP
/// literals so equivalent spellings compare equal.
fn normalize_host(host: &str) -> String {
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    if let Ok(address) = host.parse::<Ipv4Addr>() {
        return address.to_string();
    }
    if let Ok(address) = host.parse::<Ipv6Addr>() {
        return canonical_ip(IpAddr::V6(address)).to_string();
    }
    host
}

/// The one form of `address` that rules and checks compare: an IPv4 address that is written as
/// an IPv6 one, `::ffff:a.b.c.d` or the `64:ff9b::a.b.c.d` of a network without IPv4, is that
/// IPv4 address.
#[must_use]
pub fn canonical_ip(address: IpAddr) -> IpAddr {
    let IpAddr::V6(v6) = address else {
        return address;
    };
    let translated = || {
        let [.., a, b, c, d] = v6.octets();
        let is = v6.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0];
        is.then(|| Ipv4Addr::new(a, b, c, d))
    };
    let v4 = v6.to_ipv4_mapped().or_else(translated);
    v4.map_or(address, IpAddr::V4)
}

fn local_host(host: &str) -> bool {
    let host = normalize_host(host);
    host == "localhost"
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| canonical_ip(address).is_loopback())
}

fn valid_host(host: &str) -> bool {
    if let Some(suffix) = host.strip_prefix("*.") {
        return valid_labels(suffix);
    }
    if host.parse::<Ipv4Addr>().is_ok() || host.parse::<Ipv6Addr>().is_ok() {
        return true;
    }
    valid_labels(host)
}

fn valid_labels(host: &str) -> bool {
    !host.is_empty()
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

impl fmt::Display for HostPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.port {
            Some(port) if self.host.contains(':') => write!(f, "[{}]:{port}", self.host),
            Some(port) => write!(f, "{}:{port}", self.host),
            None => f.write_str(&self.host),
        }
    }
}

/// The most ports one job may name to listen on.
pub const MAX_LISTEN_PORTS: usize = 4;
/// The lowest port a job may listen on.
pub const MIN_UNPRIVILEGED_PORT: u16 = 1024;
/// Servo's own port until the web interface's `web.port` setting exists.
pub const DEFAULT_WEB_PORT: u16 = 5470;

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

/// The network policy a session runs under.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct NetworkPolicy {
    /// The chosen mode.
    #[serde(default)]
    pub mode: NetworkMode,
    /// Hosts allowed in [`NetworkMode::Allowlist`].
    #[serde(default)]
    pub allow: Vec<HostPort>,
    /// Hosts denied before the allowlist is consulted.
    #[serde(default)]
    pub deny: Vec<HostPort>,
    /// Ports on this computer that jobs may listen on without asking. User
    /// configuration only.
    #[serde(default)]
    pub listen: Vec<u16>,
    /// Ports on this computer that commands may connect to. User configuration
    /// only.
    #[serde(default)]
    pub connect: Vec<u16>,
}

impl NetworkPolicy {
    /// Whether a destination is reachable. Deny always beats allow.
    #[must_use]
    pub fn allows(&self, host: &str, port: u16) -> bool {
        if self.deny.iter().any(|rule| rule.matches(host, port)) {
            return false;
        }
        if port == DEFAULT_WEB_PORT && local_host(host) {
            return false;
        }
        if self.connect_allows(host, port) {
            return true;
        }
        match self.mode {
            NetworkMode::Off => false,
            NetworkMode::Open => true,
            NetworkMode::Allowlist => self.allow.iter().any(|rule| rule.matches(host, port)),
        }
    }

    /// Whether a connection to this computer's `port` at `host` is allowed by
    /// `sandbox.network.connect`.
    ///
    /// Only `localhost` and loopback IP literals count, and a deny rule always
    /// wins. Servo's own port is refused even when it is listed.
    #[must_use]
    pub fn connect_allows(&self, host: &str, port: u16) -> bool {
        if !self.connect.contains(&port) || port == DEFAULT_WEB_PORT {
            return false;
        }
        local_host(host) && !self.local_denied(port)
    }

    /// Whether a deny rule covers a connection to this computer's `port`.
    #[must_use]
    pub fn local_denied(&self, port: u16) -> bool {
        ["localhost", "127.0.0.1", "::1", "::ffff:127.0.0.1"]
            .iter()
            .any(|host| self.deny.iter().any(|rule| rule.matches(host, port)))
    }

    /// The connect-listed ports that are not refused by a deny rule or Servo's
    /// own port, for the sandbox profile and the broker.
    #[must_use]
    pub fn connect_ports(&self) -> Vec<u16> {
        self.connect
            .iter()
            .copied()
            .filter(|port| *port != DEFAULT_WEB_PORT && !self.local_denied(*port))
            .collect()
    }

    /// Whether any deny rule names a hostname this broker cannot inspect after
    /// a CONNECT tunnel is established.
    #[must_use]
    pub fn has_hostname_deny(&self) -> bool {
        self.deny.iter().any(|rule| rule.ip_literal().is_none())
    }

    /// Why an IP address resolved for a destination was denied by an IP-literal
    /// deny rule, or `None` when no such rule matches.
    #[must_use]
    pub fn ip_denial_reason(&self, address: IpAddr, port: u16) -> Option<&'static str> {
        let host = canonical_ip(address).to_string();
        self.deny
            .iter()
            .any(|rule| rule.ip_literal().is_some() && rule.matches(&host, port))
            .then_some("deny rule")
    }

    /// The allow rules that no deny rule wholly covers.
    ///
    /// Rules are patterns, so a deny rule that only narrows a wildcard allow rule
    /// leaves the rule here; the broker still applies deny precedence to each
    /// concrete destination.
    #[must_use]
    pub fn effective_allow(&self) -> Vec<HostPort> {
        self.allow
            .iter()
            .filter(|allow| !self.deny.iter().any(|deny| covers(deny, allow)))
            .cloned()
            .collect()
    }

    /// Why a destination was denied, or `None` when it is allowed.
    #[must_use]
    pub fn denial_reason(&self, host: &str, port: u16) -> Option<&'static str> {
        if self.deny.iter().any(|rule| rule.matches(host, port)) {
            return Some("deny rule");
        }
        if self.allows(host, port) {
            None
        } else {
            Some(match self.mode {
                NetworkMode::Off => "network off",
                NetworkMode::Allowlist => NOT_ON_ALLOWLIST,
                NetworkMode::Open => "denied",
            })
        }
    }

    with_fields!(
        with_mode => mode: NetworkMode,
        with_allow => allow: Vec<HostPort>,
        with_deny => deny: Vec<HostPort>,
        with_listen => listen: Vec<u16>,
        with_connect => connect: Vec<u16>,
    );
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

fn covers(deny: &HostPort, allow: &HostPort) -> bool {
    let port = match (deny.port, allow.port) {
        (None, _) => true,
        (Some(deny), Some(allow)) => deny == allow,
        (Some(_), None) => false,
    };
    if !port {
        return false;
    }
    let deny_host = normalize_host(&deny.host);
    let allow_host = normalize_host(&allow.host);
    if let Some(suffix) = deny_host.strip_prefix("*.") {
        if let Some(allow_suffix) = allow_host.strip_prefix("*.") {
            allow_suffix == suffix || allow_suffix.ends_with(&format!(".{suffix}"))
        } else {
            allow_host.ends_with(&format!(".{suffix}"))
        }
    } else {
        allow_host == deny_host
    }
}

#[cfg(test)]
mod tests;
