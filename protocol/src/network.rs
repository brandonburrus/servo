//! What of the network the commands of a session reach.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::{Deserialize, Serialize};

/// Why a host that an allowlist does not name is refused.
pub const NOT_ON_ALLOWLIST: &str = "not on allowlist";
/// Servo's own port until the web interface's `web.port` setting exists.
pub const DEFAULT_WEB_PORT: u16 = 5470;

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
    /// A policy that refuses nothing.
    #[must_use]
    pub fn open() -> Self {
        Self {
            mode: NetworkMode::Open,
            ..Self::default()
        }
    }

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
