//! Sandbox policy and posture: what a selected executor enforces, and what the
//! surfaces show a person about it.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{Executor, SessionId};

/// How much network a command may use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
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

fn canonical_ip(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(address) => address
            .to_ipv4_mapped()
            .map_or(IpAddr::V6(address), IpAddr::V4),
        IpAddr::V4(address) => IpAddr::V4(address),
    }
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

/// The network policy a session runs under.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
}

impl NetworkPolicy {
    /// Whether a destination is reachable. Deny always beats allow.
    #[must_use]
    pub fn allows(&self, host: &str, port: u16) -> bool {
        if self.deny.iter().any(|rule| rule.matches(host, port)) {
            return false;
        }
        match self.mode {
            NetworkMode::Off => false,
            NetworkMode::Open => true,
            NetworkMode::Allowlist => self.allow.iter().any(|rule| rule.matches(host, port)),
        }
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
                NetworkMode::Allowlist => "not on allowlist",
                NetworkMode::Open => "denied",
            })
        }
    }
}

/// What one executor enforces, for status, the prompt, and diagnostics.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
}

impl SandboxPosture {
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
        }
    }
}

/// One denied outbound connection, as an executor reports it.
///
/// The record carries only metadata about the destination and the denial: never
/// a request line, path, header, TLS payload, or credential the command used.
#[derive(Clone, Debug, PartialEq, Eq)]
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

/// Per-session context an executor factory builds an executor for.
#[derive(Clone)]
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
    /// The effective network policy.
    pub policy: NetworkPolicy,
    /// Where denied connections are recorded, when auditing is wired.
    pub audit_path: Option<PathBuf>,
    /// Where denied connections are reported as session events, when wired.
    pub audit: Option<Arc<dyn AuditSink>>,
    /// The host's redaction boundary for audit records and events, when one is
    /// installed.
    pub redactor: Option<Arc<dyn TextRedactor>>,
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
            .field("policy", &self.policy)
            .field("audit_path", &self.audit_path)
            .field("audit", &self.audit.as_ref().map(|_| "<sink>"))
            .field("redactor", &self.redactor.as_ref().map(|_| "<redactor>"))
            .finish()
    }
}

impl ExecutorContext {
    /// A context rooted at `workspace` with no session and the default policy.
    #[must_use]
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let servo_home = std::env::var_os("SERVO_HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|home| home.join(".servo")));
        let user_config = std::env::var_os("SERVO_CONFIG")
            .filter(|config| !config.is_empty())
            .map(PathBuf::from)
            .or_else(|| servo_home.as_ref().map(|home| home.join("config.json")));
        let read_deny =
            crate::paths::resolve_read_deny(home.as_deref(), &crate::paths::default_read_deny());
        Self {
            workspace: workspace.into(),
            session_dir: None,
            session_id: None,
            home,
            servo_home,
            user_config,
            temp_dir: std::env::temp_dir(),
            read_deny,
            policy: NetworkPolicy::default(),
            audit_path: None,
            audit: None,
            redactor: None,
        }
    }
}

/// A plugin that supplies one selectable sandbox executor.
///
/// The factory is registered at startup; a session asks it for an executor once
/// the workspace, session path, and network policy are known.
pub trait ExecutorFactory: Send + Sync {
    /// The `sandbox.mode` value this factory implements.
    fn id(&self) -> &str;

    /// Whether the executor can run on this machine, and why not when it cannot.
    fn availability(&self) -> std::result::Result<(), String>;

    /// Build the executor for one session.
    fn create(&self, context: &ExecutorContext) -> crate::Result<std::sync::Arc<dyn Executor>>;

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
mod tests {
    use super::*;

    fn rule(value: &str) -> HostPort {
        HostPort::parse(value).expect("a valid rule")
    }

    #[test]
    fn host_port_parses_and_normalizes_rules() {
        assert_eq!(
            rule("Example.COM:443"),
            HostPort {
                host: "example.com".to_owned(),
                port: Some(443)
            }
        );
        assert_eq!(rule("example.com.").host, "example.com");
        assert_eq!(rule("example.com").port, None);
        assert_eq!(rule("*.Trusted.Test:8443").host, "*.trusted.test");
        assert_eq!(rule("[2001:DB8::1]:443").host, "2001:db8::1");
        assert_eq!(rule("2001:db8::1").port, None);
        assert_eq!(
            rule("::1:443"),
            HostPort {
                host: "::1:443".to_owned(),
                port: None
            },
            "an unbracketed IPv6 literal is a host, never a host and port"
        );
        assert_eq!(rule("[::1]:443").port, Some(443));
        assert_eq!(rule("127.0.0.1:80").port, Some(80));
        assert_eq!(rule("localhost").host, "localhost");
    }

    #[test]
    fn ip_literals_are_canonicalized_and_match_across_spellings() {
        let loopback = rule("[0:0:0:0:0:0:0:1]:443");
        assert_eq!(loopback.host, "::1");
        assert_eq!(loopback.to_string(), "[::1]:443");
        assert!(loopback.matches("::1", 443));
        assert!(loopback.matches("0:0:0:0:0:0:0:1", 443));
        assert!(loopback.matches("[0:0:0:0:0:0:0:1]", 443));
        assert!(!loopback.matches("::1", 80));

        let long = rule("[2001:0DB8:0000:0000:0000:0000:0000:0001]");
        assert_eq!(long.host, "2001:db8::1");
        assert_eq!(long.to_string(), "2001:db8::1");
        assert!(long.matches("2001:0db8:0:0:0:0:0:1", 8443));
        assert!(long.matches("2001:DB8::1", 80));

        let unbracketed = rule("2001:0DB8:0:0:0:0:0:1");
        assert_eq!(unbracketed.host, "2001:db8::1");

        let ipv4 = rule("[127.0.0.1]:80");
        assert_eq!(ipv4.host, "127.0.0.1");
        assert!(ipv4.matches("127.0.0.1", 80));

        let mapped = rule("[::ffff:127.0.0.1]:8080");
        assert_eq!(mapped.host, "127.0.0.1");
        assert_eq!(mapped.to_string(), "127.0.0.1:8080");
        assert_eq!(
            mapped.ip_literal(),
            Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
        );
        assert!(mapped.matches("127.0.0.1", 8080));
        assert!(rule("127.0.0.1:8080").matches("::ffff:127.0.0.1", 8080));
        assert_eq!(rule("[::ffff:7f00:1]").host, "127.0.0.1");

        let mapped_policy = NetworkPolicy {
            mode: NetworkMode::Allowlist,
            allow: vec![rule("[::ffff:127.0.0.1]:8080")],
            deny: vec![rule("127.0.0.1:8080")],
        };
        assert!(!mapped_policy.allows("[::ffff:127.0.0.1]", 8080));
        assert_eq!(
            mapped_policy.ip_denial_reason(
                std::net::IpAddr::V6("::ffff:127.0.0.1".parse().expect("mapped")),
                8080
            ),
            Some("deny rule")
        );

        let policy = NetworkPolicy {
            mode: NetworkMode::Allowlist,
            allow: vec![rule("[2001:0DB8::1]:443")],
            deny: vec![rule("[0:0:0:0:0:0:0:1]:443")],
        };
        assert!(policy.allows("2001:db8:0:0:0:0:0:1", 443));
        assert_eq!(
            policy.denial_reason("0:0:0:0:0:0:0:1", 443),
            Some("deny rule")
        );
    }

    #[test]
    fn ip_literal_rules_are_distinguished_from_hostnames() {
        assert_eq!(
            rule("127.0.0.1:80").ip_literal(),
            Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
        );
        assert_eq!(
            rule("[2001:0DB8::1]:443").ip_literal(),
            Some(std::net::IpAddr::V6("2001:0db8::1".parse().expect("addr")))
        );
        assert_eq!(rule("localhost:80").ip_literal(), None);
        assert_eq!(rule("*.example.com:80").ip_literal(), None);
        let policy = NetworkPolicy {
            mode: NetworkMode::Allowlist,
            allow: vec![rule("localhost:80"), rule("127.0.0.1:80")],
            deny: vec![rule("blocked.test:80")],
        };
        assert!(policy.has_hostname_deny());
        assert_eq!(
            policy.ip_denial_reason(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 80),
            None
        );
        let policy = NetworkPolicy {
            mode: NetworkMode::Allowlist,
            allow: vec![rule("localhost:80")],
            deny: vec![rule("127.0.0.1:80")],
        };
        assert!(!policy.has_hostname_deny());
        assert_eq!(
            policy.ip_denial_reason(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 80),
            Some("deny rule")
        );
        assert_eq!(
            policy.ip_denial_reason(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 81),
            None
        );
        assert_eq!(
            policy.ip_denial_reason(std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), 80),
            None
        );
    }

    #[test]
    fn posture_from_executor_preserves_the_executors_own_report() {
        use crate::executor::{Executor, ExecutorInfo, SpawnSpec};
        struct Fake;
        impl Executor for Fake {
            fn id(&self) -> &str {
                "fake"
            }
            fn info(&self) -> ExecutorInfo {
                ExecutorInfo::new(true, "fake summary")
            }
            fn spawn(&self, _: SpawnSpec) -> crate::Result<Box<dyn crate::executor::ExecChild>> {
                Err(crate::Error::Process("unused".to_owned()))
            }
            fn posture(&self) -> SandboxPosture {
                SandboxPosture {
                    executor: String::new(),
                    available: false,
                    sandboxed: false,
                    summary: String::new(),
                    workspace: Some(PathBuf::from("/work")),
                    writable_paths: vec![PathBuf::from("/work/tmp")],
                    protected_paths: vec![PathBuf::from("/home/me/.ssh")],
                    network: NetworkPolicy {
                        mode: NetworkMode::Off,
                        allow: Vec::new(),
                        deny: Vec::new(),
                    },
                    egress_broker: None,
                    hosted_boundary_outside_containment: false,
                    escalation_grants: 0,
                }
            }
        }
        let posture = SandboxPosture::from_executor(&Fake, true);
        assert_eq!(posture.executor, "fake");
        assert!(posture.available);
        assert!(posture.sandboxed);
        assert_eq!(posture.summary, "fake summary");
        assert_eq!(posture.workspace, Some(PathBuf::from("/work")));
        assert_eq!(posture.writable_paths, vec![PathBuf::from("/work/tmp")]);
        assert_eq!(
            posture.protected_paths,
            vec![PathBuf::from("/home/me/.ssh")]
        );
        assert_eq!(posture.network.mode, NetworkMode::Off);
        assert!(posture.egress_broker.is_none());
        assert!(!posture.hosted_boundary_outside_containment);
    }

    #[test]
    fn host_port_rejects_malformed_and_injected_rules() {
        for bad in [
            "",
            ":443",
            "example.com:",
            "example.com:0",
            "example.com:65536",
            "example.com:port",
            "*.",
            "*.example..com",
            "example.com..",
            "http://example.com",
            "example.com/path",
            "bad host",
            "bad\nhost",
            "-bad.example.com",
            "bad-.example.com",
            "[2001:db8::1",
            "[2001:db8::1]:bad",
            "::1:zzzz",
        ] {
            assert!(HostPort::parse(bad).is_none(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn wildcard_matches_strict_subdomains_only() {
        let wildcard = rule("*.example.com");
        assert!(wildcard.matches("api.example.com", 443));
        assert!(wildcard.matches("a.b.example.com.", 443));
        assert!(!wildcard.matches("example.com", 443));
        assert!(!wildcard.matches("evilexample.com", 443));
        let exact = rule("example.com:443");
        assert!(exact.matches("EXAMPLE.com", 443));
        assert!(!exact.matches("example.com", 80));
        let any_port = rule("example.com");
        assert!(any_port.matches("example.com", 80));
        assert!(any_port.matches("example.com", 443));
    }

    #[test]
    fn deny_beats_allow_for_the_same_destination() {
        let policy = NetworkPolicy {
            mode: NetworkMode::Allowlist,
            allow: vec![rule("*.example.com"), rule("blocked.example.com:443")],
            deny: vec![rule("blocked.example.com")],
        };
        assert!(!policy.allows("blocked.example.com", 443));
        assert_eq!(
            policy.denial_reason("blocked.example.com", 443),
            Some("deny rule")
        );
        assert!(policy.allows("api.example.com", 443));
        assert_eq!(policy.denial_reason("api.example.com", 443), None);
        assert_eq!(
            policy.denial_reason("other.test", 443),
            Some("not on allowlist")
        );
    }

    #[test]
    fn off_denies_everything_and_open_allows_unless_denied() {
        let off = NetworkPolicy {
            mode: NetworkMode::Off,
            allow: vec![rule("example.com")],
            deny: Vec::new(),
        };
        assert!(!off.allows("example.com", 443));
        assert_eq!(off.denial_reason("example.com", 443), Some("network off"));
        let open = NetworkPolicy {
            mode: NetworkMode::Open,
            allow: Vec::new(),
            deny: vec![rule("blocked.test")],
        };
        assert!(open.allows("example.com", 443));
        assert_eq!(open.denial_reason("blocked.test", 80), Some("deny rule"));
    }

    #[test]
    fn effective_allow_drops_rules_wholly_shadowed_by_a_deny() {
        let policy = NetworkPolicy {
            mode: NetworkMode::Allowlist,
            allow: vec![
                rule("example.com:443"),
                rule("*.trusted.test"),
                rule("*.blocked.test"),
                rule("api.example.com"),
            ],
            deny: vec![
                rule("example.com"),
                rule("*.blocked.test"),
                rule("api.example.com:443"),
            ],
        };
        assert_eq!(
            policy.effective_allow(),
            vec![rule("*.trusted.test"), rule("api.example.com")],
            "a port-specific deny leaves the wildcard allow rule in place"
        );
    }

    #[test]
    fn network_mode_parses_aliases_and_rejects_unknown() {
        assert_eq!(NetworkMode::parse("deny"), Some(NetworkMode::Off));
        assert_eq!(NetworkMode::parse("OFF"), Some(NetworkMode::Off));
        assert_eq!(
            NetworkMode::parse("Allowlist"),
            Some(NetworkMode::Allowlist)
        );
        assert_eq!(NetworkMode::parse("open"), Some(NetworkMode::Open));
        assert_eq!(NetworkMode::parse("sometimes"), None);
        assert_eq!(NetworkMode::default(), NetworkMode::Off);
    }
}
