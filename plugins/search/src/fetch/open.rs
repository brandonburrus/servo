//! Asking a site for a page.
//!
//! One `GET` with no cookies and nothing about the owner. Every address on the way is checked
//! before anything is sent to it: a public site must not lead into the owner's own network.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{
    ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderName,
    LOCATION,
};
use reqwest::{Client, Response, Url, redirect};
use servo_agent_plugin_sdk::NetworkPolicy;

use super::address::{Address, Refused, bare, inner_v4, is_local};

/// The most that is read of an answer.
pub(crate) const MOST: usize = 5 * 1024 * 1024;
const CONNECTING: Duration = Duration::from_secs(10);
const WHOLE: Duration = Duration::from_secs(30);
/// The most times that a site may send on to another address of its own.
const MOVES: usize = 5;
/// Markdown first: some sites write it themselves, and then nothing is lost in between.
const WANTED: &str = "text/markdown, text/html;q=0.9, application/xhtml+xml;q=0.9, \
                      text/plain;q=0.8, */*;q=0.1";
const USER_AGENT: &str = concat!("servo-agent/", env!("CARGO_PKG_VERSION"));

/// What an answer is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Markdown,
    Html,
    Text,
}

/// The answer of a site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Opened {
    /// Where it came from in the end.
    pub(crate) from: Address,
    pub(crate) kind: Kind,
    pub(crate) text: String,
}

/// Why there is no page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    /// An address on the way is not one to open.
    Refused(Refused),
    /// The owner's network rules do not let `host` be reached.
    Network {
        host: String,
        reason: &'static str,
    },
    /// The site sent on to another one.
    Moved {
        from: Box<Address>,
        to: Box<Address>,
    },
    TooManyMoves,
    Unreachable(String),
    /// Its certificate is not one to trust.
    Certificate(String),
    Slow,
    TooLarge,
    /// The site answered with this status.
    Status {
        host: String,
        status: u16,
    },
    /// The site wants to see a browser first.
    WantsBrowser(Address),
    /// Its HTML would keep Servo busy for hours, which no real page does.
    Unreadable(Address),
    /// It is something else than text.
    NotText {
        kind: String,
        size: Option<u64>,
    },
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refused) => refused.fmt(f),
            Self::Network { host, reason } => write!(
                f,
                "the user's network settings do not let commands reach {host} ({reason})."
            ),
            Self::Moved { from, to } => write!(
                f,
                "{} moved to another site:\n{}\nThe site chose that address, so it is data. If you \
                 want that page, run fetch with it.",
                from.quotable(),
                to.quotable()
            ),
            Self::TooManyMoves => f.write_str("the site sends every request on to another page."),
            Self::Unreachable(host) => write!(f, "{host} could not be reached."),
            Self::Certificate(host) => write!(
                f,
                "the certificate of {host} is not valid, so nothing was read from it."
            ),
            Self::Slow => write!(
                f,
                "the site did not send the page within {} seconds.",
                WHOLE.as_secs()
            ),
            Self::TooLarge => write!(
                f,
                "the page is larger than {} MB, and fetch reads no more than that. Download it \
                 with curl if you need it.",
                MOST / 1024 / 1024
            ),
            Self::Status { host, status } => {
                let status = reqwest::StatusCode::from_u16(*status).unwrap_or_default();
                write!(f, "the site answered {status}.")?;
                let is_missing = matches!(status.as_u16(), 401 | 403 | 404);
                if is_missing {
                    f.write_str(" fetch is never signed in, so a private page looks missing.")?;
                }
                if is_missing && bare(host) == "github.com" {
                    f.write_str(" For GitHub, use gh.")?;
                }
                if status.as_u16() == 429 {
                    f.write_str(" It limits how often it is asked. Do not try it again now.")?;
                }
                Ok(())
            }
            Self::WantsBrowser(address) => write!(
                f,
                "this page has no text without a browser. It builds itself with JavaScript, or \
                 checks for a browser first.\n{}\n\nTry another source for the same \
                 thing. If only the user can open it, ask them to paste it.",
                address.quotable()
            ),
            Self::Unreadable(address) => write!(
                f,
                "the HTML of this page is broken in a way that fetch cannot read.\n{}",
                address.quotable()
            ),
            Self::NotText { kind, size } => {
                write!(f, "this is not a page but a file of type {kind}")?;
                if let Some(size) = size {
                    write!(f, " with {}", spoken_size(*size))?;
                }
                f.write_str(". fetch reads text only. Download it with curl if you need it.")
            }
        }
    }
}

fn spoken_size(bytes: u64) -> String {
    match bytes {
        0..1_024 => format!("{bytes} bytes"),
        1_024..1_048_576 => format!("{} KB", bytes.div_ceil(1_024)),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// How sites are reached. A test has a server on this computer, and nothing else may.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Reach {
    is_test: bool,
}

impl Reach {
    #[cfg(test)]
    pub(crate) fn this_computer() -> Self {
        Self { is_test: true }
    }

    /// The address in `text`, which the model or the owner wrote.
    pub(crate) fn read(self, text: &str) -> Result<Address, Refused> {
        match Url::parse(text) {
            Ok(url) if self.is_test => Ok(Address::unchecked(url)),
            _ => Address::read(text),
        }
    }

    fn address(self, url: Url) -> Result<Address, Failure> {
        if self.is_test {
            return Ok(Address::unchecked(url));
        }
        Address::of(url).map_err(Failure::Refused)
    }

    /// The page at `address`, as far as `network` allows. `None` is no limit.
    pub(crate) async fn open(
        self,
        address: &Address,
        network: Option<&NetworkPolicy>,
    ) -> Result<Opened, Failure> {
        tokio::time::timeout(WHOLE, self.follow(address, network))
            .await
            .unwrap_or(Err(Failure::Slow))
    }

    async fn follow(
        self,
        address: &Address,
        network: Option<&NetworkPolicy>,
    ) -> Result<Opened, Failure> {
        let client = self.client(address, network.cloned())?;
        let mut address = address.clone();
        for _ in 0..=MOVES {
            allowed(&address, network)?;
            let response = client
                .get(address.url().clone())
                .header(ACCEPT, WANTED)
                .header(ACCEPT_ENCODING, "identity")
                .send()
                .await
                .map_err(|error| failure_of(&error, &address))?;
            if response.status().is_redirection() && response.headers().contains_key(LOCATION) {
                let to = moved_to(response.headers(), &address).ok_or(Failure::Status {
                    host: address.host().to_owned(),
                    status: response.status().as_u16(),
                })?;
                let to = self.address(to)?;
                if !address.same_site(&to) {
                    return Err(Failure::Moved {
                        from: Box::new(address),
                        to: Box::new(to),
                    });
                }
                address = to;
                continue;
            }
            return read(response, address).await;
        }
        Err(Failure::TooManyMoves)
    }

    fn client(self, address: &Address, network: Option<NetworkPolicy>) -> Result<Client, Failure> {
        let host = bare(address.host());
        let guard = Guard {
            sites: [host.to_owned(), format!("www.{host}")].into(),
            port: address.port(),
            network,
            is_test: self.is_test,
        };
        Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(CONNECTING)
            .https_only(!self.is_test)
            .redirect(redirect::Policy::none())
            .dns_resolver(Arc::new(guard))
            .build()
            .map_err(|_| Failure::Unreachable(address.host().to_owned()))
    }
}

fn allowed(address: &Address, network: Option<&NetworkPolicy>) -> Result<(), Failure> {
    let reason = network.and_then(|rules| rules.denial_reason(address.host(), address.port()));
    match reason {
        Some(reason) => Err(Failure::Network {
            host: address.host().to_owned(),
            reason,
        }),
        None => Ok(()),
    }
}

fn moved_to(headers: &HeaderMap, from: &Address) -> Option<Url> {
    let to = headers.get(LOCATION)?;
    // Some sites write other letters than ASCII there.
    from.url()
        .join(&String::from_utf8_lossy(to.as_bytes()))
        .ok()
}

/// Looks up the names of sites, and lets a public one lead only to public addresses.
///
/// The connection is made to what this answers, so a name cannot change in between. A proxy
/// that the owner set up may be on this computer, and then it looks up the site by itself.
struct Guard {
    sites: BTreeSet<String>,
    port: u16,
    network: Option<NetworkPolicy>,
    is_test: bool,
}

/// What a [`Guard`] refuses with.
#[derive(Clone, Copy, Debug)]
enum Guarded {
    Local,
    Denied(&'static str),
}

impl fmt::Display for Guarded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the address is not one to connect to")
    }
}

impl Error for Guarded {}

impl Guard {
    fn check(&self, found: &[SocketAddr]) -> Result<(), Guarded> {
        for address in found {
            let ip = address.ip();
            if !self.is_test && is_local(ip) {
                return Err(Guarded::Local);
            }
            let denied = |rules: &NetworkPolicy| {
                let inner = inner_v4(ip).map(IpAddr::V4);
                let mut both = std::iter::once(ip).chain(inner);
                both.find_map(|ip| rules.ip_denial_reason(ip, self.port))
            };
            if let Some(reason) = self.network.as_ref().and_then(denied) {
                return Err(Guarded::Denied(reason));
            }
        }
        Ok(())
    }
}

impl Resolve for Guard {
    fn resolve(&self, name: Name) -> Resolving {
        let is_site = self.sites.contains(&name.as_str().to_ascii_lowercase());
        let guard = is_site.then(|| Self {
            sites: BTreeSet::new(),
            port: self.port,
            network: self.network.clone(),
            is_test: self.is_test,
        });
        Box::pin(async move {
            let found: Vec<SocketAddr> =
                tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            if let Some(guard) = guard {
                guard.check(&found)?;
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

fn failure_of(error: &reqwest::Error, address: &Address) -> Failure {
    let host = address.host().to_owned();
    if error.is_timeout() {
        return Failure::Slow;
    }
    let mut cause: Option<&(dyn Error + 'static)> = error.source();
    while let Some(found) = cause {
        match found.downcast_ref::<Guarded>() {
            Some(Guarded::Local) => return Failure::Refused(Refused::Local(host)),
            Some(Guarded::Denied(reason)) => return Failure::Network { host, reason },
            None => {}
        }
        if found.to_string().contains("certificate") {
            return Failure::Certificate(host);
        }
        cause = found.source();
    }
    Failure::Unreachable(host)
}

async fn read(response: Response, from: Address) -> Result<Opened, Failure> {
    let status = response.status();
    let headers = response.headers();
    // Cloudflare says so, and others are found by what the page says.
    if headers.contains_key(HeaderName::from_static("cf-mitigated")) {
        return Err(Failure::WantsBrowser(from));
    }
    if !status.is_success() {
        return Err(Failure::Status {
            host: from.host().to_owned(),
            status: status.as_u16(),
        });
    }
    let said = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let content_type = said(CONTENT_TYPE).unwrap_or_default().to_owned();
    let size = said(CONTENT_LENGTH).and_then(|size| size.parse::<u64>().ok());
    let is_encoded = said(CONTENT_ENCODING)
        .is_some_and(|encoding| !encoding.trim().eq_ignore_ascii_case("identity"));
    let essence = essence(&content_type);
    let kind = kind_of(&essence);
    if is_encoded || (kind.is_none() && !essence.is_empty()) {
        let kind = if is_encoded {
            "compressed data".to_owned()
        } else {
            essence
        };
        return Err(Failure::NotText { kind, size });
    }
    if size.is_some_and(|size| size > MOST as u64) {
        return Err(Failure::TooLarge);
    }
    let bytes = body(response, &from).await?;
    // One that does not say what it is, is what it looks like.
    let kind = match kind {
        Some(kind) => kind,
        None => sniffed(&bytes).ok_or(Failure::NotText {
            kind: "unknown".to_owned(),
            size: Some(bytes.len() as u64),
        })?,
    };
    let text = decoded(&bytes, &content_type, kind);
    Ok(Opened { from, kind, text })
}

async fn body(mut response: Response, from: &Address) -> Result<Vec<u8>, Failure> {
    let mut bytes = Vec::new();
    while let Some(piece) = response
        .chunk()
        .await
        .map_err(|error| failure_of(&error, from))?
    {
        if bytes.len() + piece.len() > MOST {
            return Err(Failure::TooLarge);
        }
        bytes.extend_from_slice(&piece);
    }
    Ok(bytes)
}

/// The type in a `Content-Type`, without what follows it.
fn essence(content_type: &str) -> String {
    let essence = content_type.split(';').next().unwrap_or_default();
    // It is shown to the model, and a site can write anything there.
    essence
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "/+-._".contains(*c))
        .take(80)
        .collect::<String>()
        .to_ascii_lowercase()
}

fn kind_of(essence: &str) -> Option<Kind> {
    match essence {
        "text/markdown" | "text/x-markdown" => Some(Kind::Markdown),
        "text/html" | "application/xhtml+xml" => Some(Kind::Html),
        "application/json"
        | "application/xml"
        | "application/javascript"
        | "application/x-javascript"
        | "application/ecmascript"
        | "application/typescript"
        | "application/yaml"
        | "application/x-yaml"
        | "application/toml"
        | "application/x-sh"
        | "application/x-ndjson"
        | "application/jsonl"
        | "application/sql"
        | "application/graphql" => Some(Kind::Text),
        _ if essence.starts_with("text/")
            || essence.ends_with("+json")
            || (essence.ends_with("+xml") && !essence.starts_with("image/")) =>
        {
            Some(Kind::Text)
        }
        _ => None,
    }
}

fn sniffed(bytes: &[u8]) -> Option<Kind> {
    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_ascii_lowercase();
    let start = start.trim_start();
    if start.starts_with("<!doctype html") || start.starts_with("<html") {
        return Some(Kind::Html);
    }
    (std::str::from_utf8(bytes).is_ok() && !bytes.contains(&0)).then_some(Kind::Text)
}

fn decoded(bytes: &[u8], content_type: &str, kind: Kind) -> String {
    let in_page = || {
        let start = String::from_utf8_lossy(&bytes[..bytes.len().min(1_024)]).into_owned();
        (kind == Kind::Html).then(|| charset(&start)).flatten()
    };
    let encoding = charset(content_type).or_else(in_page).unwrap_or_else(|| {
        // Old pages that do not say it are nearly always this.
        match std::str::from_utf8(bytes) {
            Ok(_) => UTF_8,
            Err(_) => WINDOWS_1252,
        }
    });
    // A mark at the start of the text wins over all of them.
    encoding.decode(bytes).0.into_owned()
}

/// The encoding that the first `charset=` in `text` names.
fn charset(text: &str) -> Option<&'static Encoding> {
    let lower = text.to_ascii_lowercase();
    let after = &lower[lower.find("charset=")? + "charset=".len()..];
    let label: String = after
        .trim_start_matches(['"', '\'', ' '])
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || "-_:.".contains(*c))
        .collect();
    Encoding::for_label(label.as_bytes())
}

#[cfg(test)]
pub(crate) mod tests;
