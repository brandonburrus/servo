//! The proxy itself: one request for each connection, checked, then passed on.

use std::net::SocketAddr;
use std::sync::Weak;
use std::time::Duration;

use servo_agent_plugin_sdk::HostPort;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader, copy,
    copy_bidirectional, split,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

use super::reach::Refused;
use crate::rpc::App;

/// The most that the lines before a body may take, as in Chromium.
const HEAD_MOST: u64 = 256 * 1024;

/// How long a request may take to be there.
const HEAD_WITHIN: Duration = Duration::from_secs(30);

const CONNECTS_WITHIN: Duration = Duration::from_secs(20);

/// What is between this proxy and one end, and not meant for the other.
const HOPS: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "upgrade",
];

/// Take connections until the app is gone.
pub(super) async fn serve(app: Weak<App>, listener: TcpListener) {
    loop {
        let Ok((client, _)) = listener.accept().await else {
            // Too many files are open, which passes.
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let Some(app) = app.upgrade() else { return };
        tokio::spawn(async move {
            // Whoever left does not wait for anything.
            let _ = app.over.run_until_cancelled(pass(&app, client)).await;
        });
    }
}

async fn pass(app: &App, client: TcpStream) -> std::io::Result<()> {
    client.set_nodelay(true)?;
    let mut client = BufReader::new(client);
    let Ok(read) = timeout(HEAD_WITHIN, head(&mut client)).await else {
        return Ok(());
    };
    let Some(lines) = read? else {
        return Ok(());
    };
    let Some(request) = Request::read(&lines) else {
        return refuse(&mut client, "400 Bad Request", "").await;
    };
    let profiles = &app.browsing.profiles;
    let password = request.value("proxy-authorization");
    let Some((profile, reach)) = password.and_then(|it| profiles.behind(it)) else {
        // Chromium asks the app for it then, which has one for each profile and none for what
        // Chromium wants by itself.
        let asks = "Proxy-Authenticate: Basic realm=\"servo\"\r\n";
        return refuse(&mut client, "407 Proxy Authentication Required", asks).await;
    };
    let (host, port) = (&request.host, request.port);
    let addresses = match reach.settle(host, port, &profiles.watched).await {
        Ok(addresses) => addresses,
        Err(Refused::Unknown) => return refuse(&mut client, "502 Bad Gateway", "").await,
        Err(Refused::By(why)) => {
            if let Some(refused) = profiles.refused(&profile, &request.site(), why) {
                app.tell(&refused);
            }
            return refuse(&mut client, "403 Forbidden", "").await;
        }
    };
    let Some(mut server) = connect(&addresses).await else {
        return refuse(&mut client, "502 Bad Gateway", "").await;
    };
    server.set_nodelay(true)?;
    if request.is_tunnel() {
        let made = b"HTTP/1.1 200 Connection Established\r\n\r\n";
        client.write_all(made).await?;
        return copy_bidirectional(&mut client, &mut server).await.map(drop);
    }
    server.write_all(&request.passed_on()).await?;
    let (mut from_client, mut to_client) = split(client);
    let (from_server, mut to_server) = split(server);
    let mut from_server = BufReader::new(from_server);
    let answer = async {
        // One that only says to go on comes before the real one.
        while let Some(lines) = head(&mut from_server).await? {
            to_client.write_all(&answered(&lines)).await?;
            if lines[0].get(9).is_none_or(|digit| *digit != b'1') {
                copy(&mut from_server, &mut to_client).await?;
                break;
            }
        }
        to_client.shutdown().await
    };
    tokio::select! {
        answered = answer => answered,
        // Chromium closes a request that it gave up on, and never only its half.
        sent = copy(&mut from_client, &mut to_server) => sent.map(drop),
    }
}

/// The first of `addresses` that answers.
async fn connect(addresses: &[SocketAddr]) -> Option<TcpStream> {
    let each = CONNECTS_WITHIN / u32::try_from(addresses.len().max(1)).unwrap_or(1);
    for address in addresses {
        if let Ok(Ok(stream)) = timeout(each, TcpStream::connect(address)).await {
            return Some(stream);
        }
    }
    None
}

/// The lines before the body, or nothing when they do not end as they should.
async fn head(from: &mut (impl AsyncBufRead + Unpin)) -> std::io::Result<Option<Vec<Vec<u8>>>> {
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

async fn refuse(
    client: &mut BufReader<TcpStream>,
    status: &str,
    header: &str,
) -> std::io::Result<()> {
    let says =
        format!("HTTP/1.1 {status}\r\n{header}Content-Length: 0\r\nConnection: close\r\n\r\n");
    client.write_all(says.as_bytes()).await?;
    client.shutdown().await
}

/// What Chromium asks the proxy for.
#[derive(Debug, PartialEq, Eq)]
struct Request<'a> {
    method: &'a str,
    host: String,
    port: u16,
    /// What the server is asked for. Nothing for a tunnel, which holds anything.
    path: Option<String>,
    headers: &'a [Vec<u8>],
}

impl<'a> Request<'a> {
    fn read(lines: &'a [Vec<u8>]) -> Option<Self> {
        let (first, headers) = lines.split_first()?;
        let mut words = std::str::from_utf8(first).ok()?.split(' ');
        let (method, target) = (words.next()?, words.next()?);
        if words.next()? != "HTTP/1.1" || words.next().is_some() {
            return None;
        }
        let (site, path) = if method == "CONNECT" {
            (target, None)
        } else {
            let rest = target.strip_prefix("http://")?;
            let end = rest.find(['/', '?']).unwrap_or(rest.len());
            let slash = if rest[end..].starts_with('/') {
                ""
            } else {
                "/"
            };
            (&rest[..end], Some(format!("{slash}{}", &rest[end..])))
        };
        let site = HostPort::parse(site)?;
        if site.host.contains('*') {
            return None;
        }
        Some(Self {
            method,
            port: site.port.unwrap_or(if path.is_some() { 80 } else { 443 }),
            host: site.host,
            path,
            headers,
        })
    }

    fn is_tunnel(&self) -> bool {
        self.path.is_none()
    }

    fn site(&self) -> String {
        match self.host.contains(':') {
            true => format!("[{}]:{}", self.host, self.port),
            false => format!("{}:{}", self.host, self.port),
        }
    }

    fn value(&self, name: &str) -> Option<&str> {
        let line = self.headers.iter().find(|it| is_named(it, &[name]))?;
        Some(std::str::from_utf8(line).ok()?.split_once(':')?.1.trim())
    }

    /// The lines for the server. It closes the connection behind its answer, so that the next
    /// request, which can be for another site, is looked at as well.
    fn passed_on(&self) -> Vec<u8> {
        let path = self.path.as_deref().unwrap_or_default();
        let site = match self.port {
            80 => self.site().trim_end_matches(":80").to_owned(),
            _ => self.site(),
        };
        let first = format!("{} {path} HTTP/1.1\r\nHost: {site}", self.method);
        let headers = self.headers.iter().filter(|it| !is_named(it, &["host"]));
        written(first.as_bytes(), headers)
    }
}

/// The lines of an answer for Chromium, which closes the connection behind it as well.
fn answered(lines: &[Vec<u8>]) -> Vec<u8> {
    match lines.split_first() {
        Some((first, headers)) => written(first, headers.iter()),
        None => Vec::new(),
    }
}

fn written<'a>(first: &[u8], headers: impl Iterator<Item = &'a Vec<u8>>) -> Vec<u8> {
    let mut all = first.to_vec();
    for line in headers.filter(|it| !is_named(it, HOPS)) {
        all.extend_from_slice(b"\r\n");
        all.extend_from_slice(line);
    }
    all.extend_from_slice(b"\r\nConnection: close\r\n\r\n");
    all
}

fn is_named(line: &[u8], names: &[&str]) -> bool {
    let name = line.split(|it| *it == b':').next().unwrap_or_default();
    let name = name.trim_ascii();
    names
        .iter()
        .any(|it| name.eq_ignore_ascii_case(it.as_bytes()))
}

#[cfg(test)]
mod tests;
