//! The way from the page of a canvas to the server that its plugin has for it.
//!
//! The app shows such a page from an address of Servo's own, where a [`Gate`] passes on each
//! request to the plugin's server, and to no other. So the address stays when the server is
//! another one after a restart, the page gets a policy with which it reaches nothing else, and
//! Servo's script comes with it, which tells the app what goes wrong in it.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use servo_agent_plugin_sdk::HostPort;
use servo_agent_plugin_sdk::helpers::http::{head, is_named, value, written};
use servo_agent_plugin_sdk::{Error, Result};
use tokio::io::{AsyncWriteExt as _, BufReader, copy, copy_bidirectional, split};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::timeout;

use crate::hub::locked;

/// How long a request may take to be there, and the server to take a connection.
const WITHIN: Duration = Duration::from_secs(10);

/// Where the page gets Servo's script from.
const SCRIPT_AT: &str = "/.servo/canvas.js";
const SCRIPT: &str = include_str!("live.js");

/// Where a plugin's server has a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    /// As in the address, such as `localhost:4000`.
    site: String,
    addresses: Vec<SocketAddr>,
    /// What follows it, from the slash on.
    path: String,
}

impl Place {
    /// The place that `address` names, which has to be on this computer.
    pub(crate) fn of(address: &str) -> Result<Self> {
        let wrong = |why: &str| {
            let wants = "a canvas comes from a server of the plugin on this computer, such as \
                         http://127.0.0.1:4000/";
            Err(Error::Invalid(format!("{address:?} {why}: {wants}")))
        };
        let Some(rest) = address.strip_prefix("http://") else {
            return wrong("does not start with http://");
        };
        if !rest.bytes().all(|it| it.is_ascii_graphic()) {
            return wrong("has characters that an address cannot have");
        }
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (site, path) = rest.split_at(end);
        let Some(HostPort {
            host,
            port: Some(port),
        }) = HostPort::parse(site)
        else {
            return wrong("has no port");
        };
        let addresses = match host.as_str() {
            "127.0.0.1" => vec![(Ipv4Addr::LOCALHOST, port).into()],
            "::1" => vec![(Ipv6Addr::LOCALHOST, port).into()],
            "localhost" => vec![
                (Ipv4Addr::LOCALHOST, port).into(),
                (Ipv6Addr::LOCALHOST, port).into(),
            ],
            _ => return wrong("is not on this computer"),
        };
        let slash = if path.starts_with('/') { "" } else { "/" };
        Ok(Self {
            site: site.to_owned(),
            addresses,
            path: format!("{slash}{path}"),
        })
    }

    async fn connect(&self) -> Option<TcpStream> {
        for address in &self.addresses {
            if let Ok(Ok(server)) = timeout(WITHIN, TcpStream::connect(address)).await {
                return Some(server);
            }
        }
        None
    }
}

/// An address of Servo's own for one canvas. It is gone when this is dropped.
#[derive(Debug)]
pub(crate) struct Gate {
    port: u16,
    to: Arc<Mutex<Place>>,
    serves: AbortHandle,
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.serves.abort();
    }
}

impl Gate {
    pub(crate) async fn to(place: Place) -> Result<Self> {
        let fails = |error: io::Error| Error::Other(format!("no address for the canvas: {error}"));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await;
        let listener = listener.map_err(fails)?;
        let port = listener.local_addr().map_err(fails)?.port();
        let to = Arc::new(Mutex::new(place));
        let serves = tokio::spawn(serve(listener, port, Arc::clone(&to))).abort_handle();
        Ok(Self { port, to, serves })
    }

    /// Pass on to `place` from now on.
    pub(crate) fn leads_to(&self, place: Place) {
        *locked(&self.to) = place;
    }

    /// Where the page is for the app.
    pub(crate) fn address(&self) -> String {
        format!("http://{}{}", own(self.port), locked(&self.to).path)
    }
}

fn own(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

/// Take connections until the canvas is gone, and everything on them with it.
async fn serve(listener: TcpListener, port: u16, to: Arc<Mutex<Place>>) {
    let mut passing = JoinSet::new();
    loop {
        tokio::select! {
            taken = listener.accept() => match taken {
                Ok((client, _)) => {
                    let place = locked(&to).clone();
                    // Whoever left does not wait for anything.
                    passing.spawn(async move { pass(client, port, &place).await.ok() });
                }
                // Too many files are open, which passes.
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            },
            Some(_) = passing.join_next() => {}
        }
    }
}

/// One request, and what it is answered with.
async fn pass(client: TcpStream, port: u16, place: &Place) -> io::Result<()> {
    client.set_nodelay(true)?;
    let mut client = BufReader::new(client);
    let Ok(read) = timeout(WITHIN, head(&mut client)).await else {
        return Ok(());
    };
    let Some(lines) = read? else { return Ok(()) };
    let Some(asked) = Asked::read(&lines) else {
        return say(&mut client, "400 Bad Request", "text/plain", "").await;
    };
    if let Some(why) = asked.refusal(port) {
        return say(&mut client, "403 Forbidden", "text/plain", why).await;
    }
    if asked.path == SCRIPT_AT {
        return say(&mut client, "200 OK", "text/javascript", SCRIPT).await;
    }
    let Some(mut server) = place.connect().await else {
        let page = format!(
            "{}<p>The server of this canvas does not answer.",
            opening("")
        );
        return say(&mut client, "502 Bad Gateway", "text/html", &page).await;
    };
    server.set_nodelay(true)?;
    server.write_all(&asked.passed_on(port, place)).await?;
    if asked.is_socket() {
        return copy_bidirectional(&mut client, &mut server).await.map(drop);
    }
    let (mut from_client, mut to_client) = split(client);
    let (from_server, mut to_server) = split(server);
    let mut from_server = BufReader::new(from_server);
    let answer = async {
        while let Some(lines) = head(&mut from_server).await? {
            let answer = Answer::read(&lines);
            to_client
                .write_all(&answer.passed_on(&asked, port, place))
                .await?;
            // One that only says to go on comes before the real one.
            if !answer.is_first_of_two() {
                copy(&mut from_server, &mut to_client).await?;
                break;
            }
        }
        to_client.shutdown().await
    };
    tokio::select! {
        answered = answer => answered,
        // A browser closes a request that it gave up on, and never only its half.
        sent = copy(&mut from_client, &mut to_server) => sent.map(drop),
    }
}

async fn say(
    client: &mut BufReader<TcpStream>,
    status: &str,
    media: &str,
    text: &str,
) -> io::Result<()> {
    let size = text.len();
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {media}; charset=utf-8\r\nContent-Length: {size}\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n"
    );
    client.write_all(head.as_bytes()).await?;
    client.write_all(text.as_bytes()).await?;
    client.shutdown().await
}

/// What a page begins with here. A second `<!doctype>` behind it is ignored.
fn opening(nonce: &str) -> String {
    format!("<!doctype html><script src=\"{SCRIPT_AT}\"{nonce}></script>")
}

/// A request of the page.
struct Asked<'a> {
    method: &'a str,
    path: &'a str,
    headers: &'a [Vec<u8>],
}

impl<'a> Asked<'a> {
    fn read(lines: &'a [Vec<u8>]) -> Option<Self> {
        let (first, headers) = lines.split_first()?;
        let mut words = std::str::from_utf8(first).ok()?.split(' ');
        let (method, path) = (words.next()?, words.next()?);
        let is_it = words.next()? == "HTTP/1.1" && words.next().is_none() && path.starts_with('/');
        is_it.then_some(Self {
            method,
            path,
            headers,
        })
    }

    /// Why it does not come from the page or the app. Any site in the owner's browser can send
    /// requests here, and the plugin's server sees none of that, because they all look like
    /// its own page's to it.
    fn refusal(&self, port: u16) -> Option<&'static str> {
        let own = own(port);
        // A name that somebody else has lead here.
        if value(self.headers, "host") != Some(&own) {
            return Some("this address has another name");
        }
        let is_own = |origin: &str| origin.strip_prefix("http://") == Some(&own);
        if !value(self.headers, "origin").is_none_or(is_own) {
            return Some("only the page itself can ask for this");
        }
        let from = value(self.headers, "sec-fetch-site").unwrap_or("none");
        let is_page = value(self.headers, "sec-fetch-mode") == Some("navigate");
        let is_from_here = matches!(from, "same-origin" | "none");
        (!is_from_here && !is_page).then_some("only the page itself can ask for this")
    }

    fn is_socket(&self) -> bool {
        value(self.headers, "upgrade").is_some_and(|it| it.eq_ignore_ascii_case("websocket"))
    }

    /// The lines for the plugin's server, which is asked as if by a browser that is there.
    fn passed_on(&self, port: u16, place: &Place) -> Vec<u8> {
        let (own, site) = (format!("http://{}", own(port)), &place.site);
        let mut first = format!("{} {} HTTP/1.1\r\nHost: {site}", self.method, self.path);
        for name in ["Origin", "Referer"] {
            let after = value(self.headers, name).and_then(|it| it.strip_prefix(&own));
            if let Some(after) = after {
                first.push_str(&format!("\r\n{name}: http://{site}{after}"));
            }
        }
        // Cookies of this computer go to every port of it, so they can be of another server.
        // An answer that is packed could not be added to.
        let left = ["host", "origin", "referer", "cookie", "accept-encoding"];
        let headers = self.headers.iter().filter(|it| !is_named(it, &left));
        match self.is_socket() {
            false => written(first.as_bytes(), headers),
            true => {
                let mut all = first.into_bytes();
                for line in headers {
                    all.extend_from_slice(b"\r\n");
                    all.extend_from_slice(line);
                }
                all.extend_from_slice(b"\r\n\r\n");
                all
            }
        }
    }
}

/// The lines of an answer.
struct Answer<'a> {
    first: &'a [u8],
    headers: &'a [Vec<u8>],
}

impl<'a> Answer<'a> {
    fn read(lines: &'a [Vec<u8>]) -> Self {
        Self {
            first: &lines[0],
            headers: &lines[1..],
        }
    }

    fn status(&self) -> &[u8] {
        self.first.get(9..12).unwrap_or_default()
    }

    fn is_first_of_two(&self) -> bool {
        self.status().starts_with(b"1")
    }

    /// Whether what follows is a page from its beginning.
    fn is_page(&self, asked: &Asked<'_>) -> bool {
        let media = value(self.headers, "content-type").unwrap_or_default();
        let media = media.split(';').next().unwrap_or_default().trim();
        media.eq_ignore_ascii_case("text/html")
            && value(self.headers, "content-encoding").is_none_or(|it| it == "identity")
            && asked.method != "HEAD"
            && !matches!(self.status(), b"204" | b"206" | b"304")
    }

    /// The lines for the page, with Servo's script behind them when a page follows.
    fn passed_on(&self, asked: &Asked<'_>, port: u16, place: &Place) -> Vec<u8> {
        if self.is_first_of_two() {
            return [self.first, b"\r\n\r\n"].concat();
        }
        let policies = self.headers.iter();
        let policies = policies.filter(|it| is_named(it, &["content-security-policy"]));
        let policies: Vec<String> = policies
            .filter_map(|it| std::str::from_utf8(it).ok()?.split_once(':'))
            .map(|(_, it)| without_frames(it))
            .collect();
        let size = value(self.headers, "content-length").and_then(|it| it.parse::<usize>().ok());
        let is_page = self.is_page(asked);
        let opening = opening(&nonce(&policies));
        let mut first = self.first.to_vec();
        let mut says = |line: String| first.extend_from_slice(format!("\r\n{line}").as_bytes());
        for policy in policies.iter().filter(|it| !it.is_empty()) {
            says(format!("Content-Security-Policy: {policy}"));
        }
        says(format!("Content-Security-Policy: {}", policy(port)));
        if let Some(size) = size {
            let more = if is_page { opening.len() } else { 0 };
            says(format!("Content-Length: {}", size + more));
        }
        if let Some(to) = value(self.headers, "location") {
            // To another path of it, and not past this gate.
            let own = to.strip_prefix(&format!("http://{}", place.site));
            let path = own.map(|it| if it.starts_with('/') { it } else { "/" });
            says(format!("Location: {}", path.unwrap_or(to)));
        }
        let left = [
            "content-security-policy",
            "content-length",
            "location",
            "set-cookie",
            "x-frame-options",
        ];
        let headers = self.headers.iter().filter(|it| !is_named(it, &left));
        let mut all = written(&first, headers);
        if is_page {
            let coding = value(self.headers, "transfer-encoding").unwrap_or_default();
            match coding.to_ascii_lowercase().contains("chunked") {
                true => all
                    .extend_from_slice(format!("{:x}\r\n{opening}\r\n", opening.len()).as_bytes()),
                false => all.extend_from_slice(opening.as_bytes()),
            }
        }
        all
    }
}

/// With it a page has what it has in a browser, and reaches only the gate at `port`.
fn policy(port: u16) -> String {
    format!(
        "default-src 'self' 'unsafe-inline' 'unsafe-eval' data: blob:; \
         connect-src 'self' data: blob: ws://{}; frame-src 'self'; object-src 'none'; \
         base-uri 'self'; form-action 'self'",
        own(port)
    )
}

/// A policy of the plugin's server, which stays in force, without what it says of the app.
fn without_frames(policy: &str) -> String {
    let parts = policy.split(';').map(str::trim);
    let parts = parts.filter(|it| !it.to_ascii_lowercase().starts_with("frame-ancestors"));
    parts.collect::<Vec<_>>().join("; ")
}

/// What lets Servo's script run where a policy wants each to have a number.
fn nonce(policies: &[String]) -> String {
    let is_fine = |it: &&str| {
        it.bytes()
            .all(|it| it.is_ascii_alphanumeric() || b"+/=_-".contains(&it))
    };
    policies
        .iter()
        .find_map(|it| it.split_once("'nonce-")?.1.split_once('\''))
        .map(|(nonce, _)| nonce)
        .filter(is_fine)
        .map_or_else(String::new, |it| format!(" nonce=\"{it}\""))
}

#[cfg(test)]
mod tests;
