//! The lines in front of a body, for a proxy that takes one request for each connection.

use std::io::Result;

use tokio::io::{AsyncBufRead, AsyncBufReadExt as _, AsyncReadExt as _};

/// The most that the lines before a body may take, as in Chromium.
const HEAD_MOST: u64 = 256 * 1024;

/// What is between a proxy and one end, and not meant for the other.
const HOPS: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "upgrade",
];

/// The lines before the body, or nothing when they do not end as they should.
///
/// # Errors
///
/// `from` cannot be read.
pub async fn head(from: &mut (impl AsyncBufRead + Unpin)) -> Result<Option<Vec<Vec<u8>>>> {
    let mut from = from.take(HEAD_MOST);
    let mut lines = Vec::new();
    loop {
        let mut line = Vec::new();
        from.read_until(b'\n', &mut line).await?;
        if line.pop() != Some(b'\n') {
            return Ok(None);
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if line.is_empty() {
            return Ok((!lines.is_empty()).then_some(lines));
        }
        lines.push(line);
    }
}

/// Whether `line` is the header that one of `names` names.
#[must_use]
pub fn is_named(line: &[u8], names: &[&str]) -> bool {
    let name = line.split(|it| *it == b':').next().unwrap_or_default();
    let name = name.trim_ascii();
    names
        .iter()
        .any(|it| name.eq_ignore_ascii_case(it.as_bytes()))
}

/// What the header `name` says, when it is among `headers` and is text.
#[must_use]
pub fn value<'a>(headers: &'a [Vec<u8>], name: &str) -> Option<&'a str> {
    let line = headers.iter().find(|it| is_named(it, &[name]))?;
    Some(std::str::from_utf8(line).ok()?.split_once(':')?.1.trim())
}

/// A head of `first` and `headers`, without what is only for a proxy. The connection ends
/// behind what follows it, so that the next request is looked at as well.
pub fn written<'a>(first: &[u8], headers: impl Iterator<Item = &'a Vec<u8>>) -> Vec<u8> {
    let mut all = first.to_vec();
    for line in headers.filter(|it| !is_named(it, HOPS)) {
        all.extend_from_slice(b"\r\n");
        all.extend_from_slice(line);
    }
    all.extend_from_slice(b"\r\nConnection: close\r\n\r\n");
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_head_is_read_to_its_end_and_no_further() {
        let mut from: &[u8] = b"GET / HTTP/1.1\r\nHost:  a \n\r\nbody";
        let lines = head(&mut from).await.unwrap().unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            (value(&lines[1..], "host"), from),
            (Some("a"), &b"body"[..])
        );
        for cut in [&b"GET / HTTP/1.1\r\nHost: a"[..], b"", b"\r\n"] {
            assert_eq!(head(&mut &*cut).await.unwrap(), None);
        }
    }

    #[test]
    fn what_is_for_the_proxy_stays_with_it() {
        let headers =
            ["Keep-Alive: 5", "upgrade : a", "Accept: b"].map(|it| it.as_bytes().to_vec());
        let all = written(b"HTTP/1.1 200 OK", headers.iter());
        assert_eq!(
            all,
            b"HTTP/1.1 200 OK\r\nAccept: b\r\nConnection: close\r\n\r\n"
        );
    }
}
