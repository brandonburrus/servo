//! The little of HTTP/1.1 that `gh` speaks over a socket: one request, and one answer to it.

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, StatusCode};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

/// The longest that a request is before its body, in bytes.
const HEAD_MAX: usize = 64 * 1024;
/// The largest body, which is the text of an issue and what belongs to it.
const BODY_MAX: usize = 2 * 1024 * 1024;
/// The longest line that says how long the next piece of a body is.
const SIZE_MAX: usize = 1024;

/// What one command asks.
#[derive(Debug)]
pub(super) struct Request {
    pub(super) method: Method,
    /// The path with what follows it, as it was sent.
    pub(super) target: String,
    pub(super) host: String,
    pub(super) headers: HeaderMap,
    pub(super) body: Vec<u8>,
}

/// It is no request that can be read.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Unreadable;

/// Read one request from `stream`.
pub(super) async fn read(stream: &mut (impl AsyncRead + Unpin)) -> Result<Request, Unreadable> {
    let mut read = Vec::new();
    let head = line_up_to(stream, &mut read, b"\r\n\r\n", HEAD_MAX).await?;
    let head = String::from_utf8(head).map_err(|_| Unreadable)?;
    let mut lines = head.split("\r\n");
    let first: Vec<&str> = lines.next().ok_or(Unreadable)?.split(' ').collect();
    let [method, target, "HTTP/1.1"] = first.as_slice() else {
        return Err(Unreadable);
    };
    let mut headers = HeaderMap::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(Unreadable)?;
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| Unreadable)?;
        let value = HeaderValue::from_str(value.trim()).map_err(|_| Unreadable)?;
        headers.append(name, value);
    }
    let host = only(&headers, "host")?.ok_or(Unreadable)?.to_owned();
    let length = only(&headers, "content-length")?;
    let body = match (only(&headers, "transfer-encoding")?, length) {
        (None, None) => Vec::new(),
        (None, Some(length)) => {
            let length = length.parse().map_err(|_| Unreadable)?;
            if headers.contains_key("expect") {
                return Err(Unreadable);
            }
            exactly(stream, &mut read, length, BODY_MAX).await?
        }
        (Some("chunked"), None) => in_pieces(stream, &mut read).await?,
        _ => return Err(Unreadable),
    };
    Ok(Request {
        method: Method::from_bytes(method.as_bytes()).map_err(|_| Unreadable)?,
        target: (*target).to_owned(),
        host,
        headers,
        body,
    })
}

/// The one value of `name`.
fn only<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, Unreadable> {
    let mut all = headers.get_all(name).iter();
    let first = all.next();
    if all.next().is_some() {
        return Err(Unreadable);
    }
    first
        .map(|value| value.to_str().map_err(|_| Unreadable))
        .transpose()
}

/// Add what comes next to `read`.
async fn more(stream: &mut (impl AsyncRead + Unpin), read: &mut Vec<u8>) -> Result<(), Unreadable> {
    match stream.read_buf(read).await {
        Ok(0) | Err(_) => Err(Unreadable),
        Ok(_) => Ok(()),
    }
}

/// What comes before `end`, which is taken out of `read` with it.
async fn line_up_to(
    stream: &mut (impl AsyncRead + Unpin),
    read: &mut Vec<u8>,
    end: &[u8],
    most: usize,
) -> Result<Vec<u8>, Unreadable> {
    let mut looked = 0;
    loop {
        let found = read[looked..]
            .windows(end.len())
            .position(|piece| piece == end);
        if let Some(found) = found {
            let at = looked + found;
            let mut line: Vec<u8> = read.drain(..at + end.len()).collect();
            line.truncate(at);
            return Ok(line);
        }
        if read.len() > most {
            return Err(Unreadable);
        }
        looked = read.len().saturating_sub(end.len() - 1);
        more(stream, read).await?;
    }
}

async fn exactly(
    stream: &mut (impl AsyncRead + Unpin),
    read: &mut Vec<u8>,
    length: usize,
    most: usize,
) -> Result<Vec<u8>, Unreadable> {
    if length > most {
        return Err(Unreadable);
    }
    while read.len() < length {
        more(stream, read).await?;
    }
    Ok(read.drain(..length).collect())
}

/// A body that says before each piece how long it is.
async fn in_pieces(
    stream: &mut (impl AsyncRead + Unpin),
    read: &mut Vec<u8>,
) -> Result<Vec<u8>, Unreadable> {
    let mut body = Vec::new();
    loop {
        let size = line_up_to(stream, read, b"\r\n", SIZE_MAX).await?;
        let size = std::str::from_utf8(&size).map_err(|_| Unreadable)?;
        let size = usize::from_str_radix(size, 16).map_err(|_| Unreadable)?;
        let piece = exactly(stream, read, size, BODY_MAX - body.len()).await?;
        body.extend(piece);
        if !exactly(stream, read, 2, 2).await?.eq(b"\r\n") {
            return Err(Unreadable);
        }
        if size == 0 {
            return Ok(body);
        }
    }
}

/// Answer with `body`, which is all of it.
pub(super) async fn answer(
    stream: &mut (impl AsyncWrite + Unpin),
    status: StatusCode,
    body: &str,
) -> std::io::Result<()> {
    let mut headers = HeaderMap::new();
    headers.insert("content-type", HeaderValue::from_static("application/json"));
    headers.insert("content-length", body.len().into());
    head(stream, status, &headers).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.shutdown().await
}

async fn head(
    stream: &mut (impl AsyncWrite + Unpin),
    status: StatusCode,
    headers: &HeaderMap,
) -> std::io::Result<()> {
    let reason = status.canonical_reason().unwrap_or("Unknown");
    let mut head = format!("HTTP/1.1 {} {reason}\r\n", status.as_u16()).into_bytes();
    for (name, value) in headers {
        head.extend_from_slice(name.as_str().as_bytes());
        head.extend_from_slice(b": ");
        head.extend_from_slice(value.as_bytes());
        head.extend_from_slice(b"\r\n");
    }
    head.extend_from_slice(b"connection: close\r\n\r\n");
    stream.write_all(&head).await
}

/// Hand `from` on as it comes. An answer that breaks off is broken off here too.
pub(super) async fn hand_on(
    stream: &mut (impl AsyncWrite + Unpin),
    mut from: reqwest::Response,
    to_head: bool,
) -> std::io::Result<()> {
    let status = from.status();
    let mut headers = from.headers().clone();
    for own in [
        "connection",
        "keep-alive",
        "transfer-encoding",
        "set-cookie",
    ] {
        headers.remove(own);
    }
    let has_none = to_head || matches!(status.as_u16(), 204 | 304);
    let in_pieces = !has_none && !headers.contains_key("content-length");
    if in_pieces {
        headers.insert("transfer-encoding", HeaderValue::from_static("chunked"));
    }
    head(stream, status, &headers).await?;
    if !has_none {
        while let Some(piece) = from.chunk().await.map_err(std::io::Error::other)? {
            if in_pieces && !piece.is_empty() {
                let size = format!("{:x}\r\n", piece.len());
                stream.write_all(size.as_bytes()).await?;
            }
            stream.write_all(&piece).await?;
            if in_pieces && !piece.is_empty() {
                stream.write_all(b"\r\n").await?;
            }
        }
        if in_pieces {
            stream.write_all(b"0\r\n\r\n").await?;
        }
    }
    stream.shutdown().await
}

#[cfg(test)]
mod tests;
