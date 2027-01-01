//! One proxied connection: authenticate, check the destination, and forward.

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::{Denial, HostPort, NetworkPolicy};

use super::framing::{BodyReader, Framing, FramingError, request_framing, valid_header_line};
use super::server::{Connections, Tracker};
use super::upstream::{
    Resolver, TUNNEL_LIFETIME, connect_upstream, relay_tunnel, resolved_denial_reason,
};
use super::{Credentials, REFUSALS_PER_CREDENTIAL};
use crate::audit::Audit;
use crate::denials::REFUSALS_DROPPED;
use crate::grant::{PROXY_DENIED, PROXY_REFUSAL};

/// A request line and its headers, read but not yet authenticated.
pub(crate) struct RequestHead<'a> {
    pub(crate) method: &'a str,
    target: &'a str,
    pub(crate) version: &'a str,
    pub(crate) headers: Vec<&'a str>,
}

impl<'a> RequestHead<'a> {
    /// Parse the request line and headers, without the closing blank line.
    /// `None` is a request the broker answers with 400.
    pub(crate) fn parse(head: &'a [u8]) -> Option<Self> {
        let mut lines = std::str::from_utf8(head).ok()?.split("\r\n");
        let request_line = lines.next()?;
        if request_line.contains(['\r', '\n', '\0']) {
            return None;
        }
        let mut parts = request_line.split_whitespace();
        let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        let headers: Vec<&str> = lines.collect();
        headers
            .iter()
            .all(|line| valid_header_line(line))
            .then_some(Self {
                method,
                target,
                version,
                headers,
            })
    }

    pub(crate) fn is_connect(&self) -> bool {
        self.method.eq_ignore_ascii_case("CONNECT")
    }

    /// Where the request is going. `None` is a request the broker answers with
    /// 400.
    pub(crate) fn destination(&self) -> Option<Destination> {
        let target = self.target;
        if self.is_connect() {
            let rule = HostPort::parse(target)?;
            return Some(Destination {
                host: rule.host,
                port: rule.port.unwrap_or(443),
                forward_target: String::new(),
                forwarded_host: None,
            });
        }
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
            let host_header = header_value(&self.headers, "host")?;
            if host_header.is_empty() {
                return None;
            }
            (host_header.to_owned(), target.to_owned())
        } else {
            return None;
        };
        let rule = HostPort::parse(&authority)?;
        let port = rule.port.unwrap_or(80);
        let host_header = format_host_header(&rule.host, port, 80);
        Some(Destination {
            host: rule.host,
            port,
            forward_target,
            forwarded_host: Some(host_header),
        })
    }
}

/// The destination a request names, and what of it is sent on.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Destination {
    pub(crate) host: String,
    pub(crate) port: u16,
    /// The origin-form target to send on; empty for `CONNECT`.
    pub(crate) forward_target: String,
    /// The `Host` header to send on; none for `CONNECT`.
    pub(crate) forwarded_host: Option<String>,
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

pub(crate) fn handle_connection(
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
    let Some(request) = RequestHead::parse(&head[..split.saturating_sub(4)]) else {
        return reject(&mut client, 400, "Bad Request");
    };
    let headers = &request.headers;
    let proxy_auth = header_value(headers, "proxy-authorization").map(str::to_owned);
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
    // Whoever revokes the credential ends what is noted here. What was noted too late for that
    // finds the credential gone.
    let is_revoked = || {
        let known = credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        proxy_auth
            .as_deref()
            .is_none_or(|value| !known.contains_key(value))
    };
    tracked.held_by(proxy_auth.as_deref().unwrap_or_default());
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

    let is_connect = request.is_connect();
    let Some(Destination {
        host,
        port,
        forward_target,
        forwarded_host,
    }) = request.destination()
    else {
        return reject(&mut client, 400, "Bad Request");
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
        && !policy.connect_allows(&host, port)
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
    if is_connect && policy.has_hostname_deny() && !policy.connect_allows(&host, port) {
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
        match request_framing(headers) {
            Ok(framing) => framing,
            Err(FramingError::BadRequest) => return reject(&mut client, 400, "Bad Request"),
            Err(FramingError::Unsupported) => {
                return reject(&mut client, 501, "Not Implemented");
            }
        }
    };
    let mut expect_continue = false;
    if !is_connect {
        for line in headers {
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
    if is_revoked() {
        return reject_unauthorized(&mut client);
    }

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
    for line in headers {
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
    let (method, version) = (request.method, request.version);
    out.extend_from_slice(format!("{method} {forward_target} {version}\r\n").as_bytes());
    if let Some(host_header) = forwarded_host {
        out.extend_from_slice(format!("Host: {host_header}\r\n").as_bytes());
    }
    for line in headers {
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
    framing.copy_body(&mut reader, &mut upstream)?;
    drop(reader);
    let _ = upstream.shutdown(Shutdown::Write);
    client.set_read_timeout(None)?;
    client.set_write_timeout(None)?;
    let _ = std::io::copy(&mut upstream, &mut client);
    let _ = client.shutdown(Shutdown::Both);
    Ok(())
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

pub(crate) fn format_host_header(host: &str, port: u16, default_port: u16) -> String {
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

pub(crate) fn reject(client: &mut TcpStream, code: u16, reason: &str) -> std::io::Result<()> {
    let response =
        format!("HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    client.write_all(response.as_bytes())
}

#[cfg(test)]
mod tests;
