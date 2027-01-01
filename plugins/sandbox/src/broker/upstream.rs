//! Resolving, checking, and reaching the destination of a request.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::{HostPort, NetworkPolicy, canonical_ip};

use super::server::Connections;

const DIAL_DEADLINE: Duration = Duration::from_secs(30);
const DIAL_SLICE: Duration = Duration::from_millis(100);
pub(crate) const TUNNEL_LIFETIME: Duration = Duration::from_secs(30 * 60);
const TUNNEL_TICK: Duration = Duration::from_millis(250);

/// Loopback, link-local, private, shared, unspecified, multicast, and
/// broadcast destinations are local unless a rule names them outright.
#[must_use]
pub fn reserved_address(address: IpAddr) -> bool {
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
        || (segments[0] & 0xfe00) == 0xfc00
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

pub(crate) fn resolved_denial_reason(
    policy: &NetworkPolicy,
    extra_allow: &[HostPort],
    host: &str,
    port: u16,
    address: IpAddr,
) -> Option<&'static str> {
    if let Some(reason) = policy.ip_denial_reason(address, port) {
        return Some(reason);
    }
    if policy.connect_allows(host, port) && address.is_loopback() {
        return None;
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

pub(crate) fn relay_tunnel(
    client: TcpStream,
    upstream: TcpStream,
    deadline: Instant,
) -> std::io::Result<()> {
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

pub(crate) fn connect_upstream(
    candidates: &[SocketAddr],
    connections: &Connections,
) -> Option<TcpStream> {
    dial_candidates(
        candidates,
        connections,
        Instant::now() + DIAL_DEADLINE,
        DIAL_SLICE,
        TcpStream::connect_timeout,
    )
}

pub(crate) fn dial_candidates<F>(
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

type Lookup = dyn Fn(&str, u16) -> std::io::Result<Vec<SocketAddr>> + Send + Sync;

/// Resolves destination names for the broker, injectable so tests can count
/// lookups and prove refused names are never resolved.
#[derive(Clone)]
pub(crate) struct Resolver(pub(crate) Arc<Lookup>);

impl Resolver {
    pub(crate) fn system() -> Self {
        Self(Arc::new(|host, port| {
            (host, port).to_socket_addrs().map(Iterator::collect)
        }))
    }

    /// One that finds nobody at the ports of the web interface on this computer. They are read
    /// for each request, since the owner can choose another at any time.
    pub(crate) fn without_web(servo_home: Option<PathBuf>) -> Self {
        let system = Self::system();
        Self(Arc::new(move |host, port| {
            let mut found = system.resolve(host, port)?;
            if servo_agent_plugin_sdk::web_ports(servo_home.as_deref()).contains(&port) {
                found.retain(|at| {
                    let ip = canonical_ip(at.ip());
                    !ip.is_loopback() && !ip.is_unspecified()
                });
            }
            Ok(found)
        }))
    }

    pub(crate) fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        (self.0)(host, port)
    }
}

#[cfg(test)]
mod tests {
    use servo_agent_plugin_sdk::NetworkMode;

    use super::*;

    #[test]
    fn a_rule_for_an_ipv4_address_holds_for_its_nat64_form() {
        let rules = |written: &str| vec![HostPort::parse(written).expect("rule")];
        let policy = NetworkPolicy::default()
            .with_mode(NetworkMode::Open)
            .with_deny(rules("203.0.113.7"));
        let written: IpAddr = "64:ff9b::cb00:7107".parse().expect("address");
        let reason = |policy: &NetworkPolicy, address| {
            resolved_denial_reason(policy, &[], "site.test", 443, address)
        };
        assert_eq!(reason(&policy, written), Some("deny rule"));
        let denied = policy.denial_reason("[64:ff9b::cb00:7107]", 443);
        assert_eq!(denied, Some("deny rule"));

        // A private address stays one in this form, until a rule names it.
        let private: IpAddr = "64:ff9b::a00:1".parse().expect("address");
        assert_eq!(reason(&policy, private), Some("local or private address"));
        let allowing = NetworkPolicy::default().with_allow(rules("10.0.0.1"));
        let allowed = resolved_denial_reason(&allowing, &[], "10.0.0.1", 443, private);
        assert_eq!(allowed, None);
    }
}
