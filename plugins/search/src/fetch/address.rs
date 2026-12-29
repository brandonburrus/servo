//! The address of a page: how it is read, compared, and refused.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use reqwest::Url;

/// The longest address that is asked for, in characters.
pub(crate) const LONGEST: usize = 2_000;
/// Names that mean something only on this computer or its network.
const LOCAL_SUFFIXES: &[&str] = &["localhost", "local", "internal", "lan", "home.arpa"];

/// The address of a public page, always with `https` and without a fragment.
///
/// Two addresses that are equal ask for the same page.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Address(Url);

/// Why text is no address that can be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// It cannot be read as one.
    Unreadable,
    TooLong,
    /// It is for something else than the web, such as `file`.
    Scheme(String),
    /// It has a user name or a password in it.
    SignIn,
    /// It is this computer or something on its own network.
    Local(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable => {
                f.write_str("that is not a web address. Give one such as https://example.com/page.")
            }
            Self::TooLong => write!(f, "the address is longer than {LONGEST} characters."),
            Self::Scheme(scheme) => {
                write!(f, "fetch opens web pages only, not `{scheme}` addresses.")
            }
            Self::SignIn => f.write_str(
                "the address has a user name or a password in it, and fetch never signs in. \
                 Leave that part out.",
            ),
            Self::Local(host) => write!(
                f,
                "{host} is on this computer or its own network, and fetch opens public pages \
                 only. Use curl for it."
            ),
        }
    }
}

impl Address {
    /// Read what the model or the owner wrote. One without a scheme is taken as `https`.
    pub(crate) fn read(text: &str) -> Result<Self, Refused> {
        let text = text.trim();
        if text.chars().count() > LONGEST {
            return Err(Refused::TooLong);
        }
        if text.is_empty() || text.contains(char::is_whitespace) {
            return Err(Refused::Unreadable);
        }
        let url = match scheme_of(text) {
            Some(scheme) if ["http", "https"].contains(&scheme.as_str()) => Url::parse(text),
            Some(scheme) => return Err(Refused::Scheme(scheme)),
            None => Url::parse(&format!("https://{text}")),
        };
        Self::of(url.map_err(|_| Refused::Unreadable)?)
    }

    /// The address that `url` stands for.
    pub(crate) fn of(mut url: Url) -> Result<Self, Refused> {
        match url.scheme() {
            "https" => {}
            "http" => {
                url.set_scheme("https").map_err(|()| Refused::Unreadable)?;
                // The port of plain `http` answers nothing else.
                if url.port() == Some(80) {
                    let _ = url.set_port(None);
                }
            }
            other => return Err(Refused::Scheme(other.to_owned())),
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Refused::SignIn);
        }
        let host = url.host_str().unwrap_or_default();
        if host.is_empty() {
            return Err(Refused::Unreadable);
        }
        if is_local_name(host) {
            return Err(Refused::Local(host.to_owned()));
        }
        url.set_fragment(None);
        if url.as_str().chars().count() > LONGEST {
            return Err(Refused::TooLong);
        }
        Ok(Self(url))
    }

    /// `url` as it is, which only a test may ask for.
    pub(super) fn unchecked(url: Url) -> Self {
        Self(url)
    }

    pub(crate) fn url(&self) -> &Url {
        &self.0
    }

    pub(crate) fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// The name of the site, without brackets around an IP address.
    pub(crate) fn host(&self) -> &str {
        let host = self.0.host_str().unwrap_or_default();
        host.strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host)
    }

    /// It as a site that chose it may have it said: without the characters that a shell acts
    /// on inside double quotes.
    pub(crate) fn quotable(&self) -> String {
        let mut out = String::with_capacity(self.as_str().len());
        for c in self.as_str().chars() {
            match c {
                '$' | '`' | '\\' | '"' | '\'' | '!' => {
                    out.push_str(&format!("%{:02X}", u32::from(c)));
                }
                c => out.push(c),
            }
        }
        out
    }

    pub(crate) fn port(&self) -> u16 {
        self.0.port_or_known_default().unwrap_or(443)
    }

    /// Whether `other` is on the same site, where a leading `www.` makes no difference.
    pub(crate) fn same_site(&self, other: &Self) -> bool {
        bare(self.host()) == bare(other.host()) && self.port() == other.port()
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A host without its leading `www.`.
pub(crate) fn bare(host: &str) -> &str {
    host.strip_prefix("www.").unwrap_or(host)
}

/// The scheme `text` starts with. `example.com:8443/x` has none, and `mailto:me` has.
fn scheme_of(text: &str) -> Option<String> {
    let (scheme, rest) = text.split_once(':')?;
    let is_name = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    let is_port = rest.starts_with(|c: char| c.is_ascii_digit())
        && rest
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|port| port.chars().all(|c| c.is_ascii_digit()));
    (is_name && !is_port).then(|| scheme.to_ascii_lowercase())
}

/// Whether `host` says by itself that it is not public.
fn is_local_name(host: &str) -> bool {
    let literal = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(address) = literal.parse::<IpAddr>() {
        return is_local(address);
    }
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    // No public site is a single word.
    !host.contains('.')
        || LOCAL_SUFFIXES.iter().any(|suffix| {
            host.strip_suffix(suffix)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        })
}

/// Whether `address` is anything but a public address: this computer, its own network, or a
/// range that is set aside for something else.
pub(crate) fn is_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_local_v4(address),
        IpAddr::V6(address) => is_local_v6(address),
    }
}

fn is_local_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_multicast()
        || address.is_documentation()
        || a == 0
        || a >= 240
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && (18..20).contains(&b))
}

/// The IPv4 address that an IPv6 one leads to, for the ways to write one in it.
pub(crate) fn inner_v4(address: IpAddr) -> Option<Ipv4Addr> {
    let IpAddr::V6(address) = address else {
        return None;
    };
    let segments = address.segments();
    let of = |high: u16, low: u16| Ipv4Addr::from((u32::from(high) << 16) | u32::from(low));
    if segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return Some(of(segments[6], segments[7]));
    }
    if segments[0] == 0x2002 {
        return Some(of(segments[1], segments[2]));
    }
    address.to_ipv4_mapped()
}

fn is_local_v6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    if let Some(inner) = inner_v4(IpAddr::V6(address)) {
        return is_local_v4(inner);
    }
    // Only 2000::/3 is given out to anybody.
    (segments[0] & 0xe000) != 0x2000
        // Teredo, tests, and names that are no places, and the addresses of documents.
        || (segments[0] == 0x2001 && (segments[1] < 0x200 || segments[1] == 0xdb8))
        || (segments[0] == 0x3fff && segments[1] < 0x1000)
}

#[cfg(test)]
mod tests;
