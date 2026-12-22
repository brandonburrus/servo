//! Parser entry points for the out-of-workspace fuzz crate.
//!
//! Compiled only with the default-off `fuzz` feature. Each function calls a
//! parser the plugin runs on untrusted input: the egress broker's on request
//! bytes, and the denial log's on the messages a sandboxed process can shape.

use crate::broker::framing::{BodyReader, request_framing, valid_header_line};
use crate::broker::request::RequestHead;

/// What the broker takes from a request head it accepts.
#[derive(Debug)]
pub struct ProxiedRequest {
    pub method: String,
    pub version: String,
    pub connect: bool,
    pub host: String,
    pub port: u16,
    pub forward_target: String,
    pub forwarded_host: Option<String>,
}

/// Parse a proxied request line and headers, without the closing blank line,
/// and the destination they name, as the broker does.
///
/// Returns `None` where the broker answers 400.
#[must_use]
pub fn parse_request(head: &[u8]) -> Option<ProxiedRequest> {
    let request = RequestHead::parse(head)?;
    let destination = request.destination()?;
    Some(ProxiedRequest {
        method: request.method.to_owned(),
        version: request.version.to_owned(),
        connect: request.is_connect(),
        host: destination.host,
        port: destination.port,
        forward_target: destination.forward_target,
        forwarded_host: destination.forwarded_host,
    })
}

/// Read one sandbox log message, as the denial watcher does: the spawn's tag,
/// the refused operation, and its target.
#[must_use]
pub fn parse_denial(message: &str) -> Option<(String, String, String)> {
    crate::denials::parse_message(message)
        .map(|(tag, denial)| (tag, denial.operation, denial.target))
}

/// Frame one proxied request and copy its body, as the broker does.
///
/// `head` is the request line and headers, without the closing blank line, and
/// `body` is what follows them. The first `buffered` bytes of `body` arrived
/// with the head; the rest are still to be read.
///
/// Returns `None` where the broker refuses the headers. Otherwise returns the
/// body bytes it would forward, and whether the whole body was there.
#[must_use]
pub fn frame_request(head: &str, body: &[u8], buffered: usize) -> Option<(Vec<u8>, bool)> {
    let headers: Vec<&str> = head.split("\r\n").skip(1).collect();
    if !headers.iter().all(|line| valid_header_line(line)) {
        return None;
    }
    let framing = request_framing(&headers).ok()?;
    let (pending, mut unread) = body.split_at(buffered.min(body.len()));
    let mut reader = BodyReader::new(&mut unread, pending.to_vec());
    let mut forwarded = Vec::new();
    let complete = framing.copy_body(&mut reader, &mut forwarded).is_ok();
    Some((forwarded, complete))
}
