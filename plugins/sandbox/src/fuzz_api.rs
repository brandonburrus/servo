//! Parser entry points for the out-of-workspace fuzz crate.
//!
//! Compiled only with the default-off `fuzz` feature. Each function calls the
//! parser the egress broker runs on untrusted request bytes.

use crate::broker::framing::{BodyReader, request_framing, valid_header_line};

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
