//! What a browser can ask for: the files of the page, which are the same for everyone, and one
//! connection, which says nothing before the browser is known.

use std::fmt;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use axum::Router;
use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, ReadHalf, WriteHalf};

use crate::base64;
use crate::browsers::{Browser, Browsers, Tried, Wants};
use crate::code::Codes;
use crate::door::{Answer, Door, Gives, Refused};
use crate::listen::Listeners;
use crate::passkey::{Asker, Made, Passkey};
use crate::password::Password;
use crate::rooms::{Room, Rooms};

/// How long a browser has to say who it is.
const DOOR: Duration = Duration::from_secs(10);
/// How long one that is known has for the password or the passkey.
const PASSWORD: Duration = Duration::from_secs(5 * 60);
/// How long the settings can go on asking on one connection. The browser is only known to have been
/// allowed in when it came.
const ERRAND: Duration = Duration::from_secs(5 * 60);
/// How often a page is asked whether it is there, and after how long without a word it is not.
const ASKS: Duration = Duration::from_secs(15);
const GONE: Duration = Duration::from_secs(30);
/// The most that a browser sends at once. A longer line comes in parts, so that nobody at the
/// door can have Servo hold much.
const PART_MOST: usize = 1024 * 1024;
/// The most that is sent to a page at once.
const SENT_MOST: usize = 64 * 1024;

/// Only the page's own files, and only from here.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; \
    img-src 'self' blob:; media-src blob:; connect-src 'self'; worker-src 'self'; manifest-src 'self'; \
    frame-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// What a canvas is shown in. The page around it gives it what a model or a plugin wrote, so it is no part of this
/// address, reaches nothing, and takes that only from a page that is from here.
const FRAME: &str = "/frame.html";
/// The same as of the Mac app's frame, in `app/shell/frame-policy.txt`.
const FRAME_POLICY: &str = "default-src 'none'; script-src 'unsafe-inline' blob:; worker-src 'none'; \
    style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; form-action 'none'; \
    base-uri 'none'; sandbox allow-scripts; frame-ancestors 'self'";

/// What the page from the server of a plugin is shown in. The port of that server is in its address, as `?port=`, and
/// in place of `PORT` in its policy.
const LIVE: &str = "/live.html";
/// The same as in `app/shell/live-policy.txt`.
const LIVE_POLICY: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
    frame-src http://127.0.0.1:PORT; form-action 'none'; base-uri 'none'; frame-ancestors 'self'";
/// What holds the view of an MCP server, and its policy, for the sites that its address names. The same is in
/// `app/shell/view-policy.txt`.
const VIEW: &str = "/view.html";
const VIEW_POLICY: &str = "default-src 'none'; script-src 'unsafe-inline' blob: RESOURCES; \
    worker-src 'none'; style-src 'unsafe-inline' RESOURCES; img-src data: blob: RESOURCES; font-src data: RESOURCES; \
    media-src data: blob: RESOURCES; connect-src CONNECT; \
    form-action 'none'; base-uri 'none'; sandbox allow-scripts; frame-ancestors 'self'";

/// The worker that draws Graphviz, which is WebAssembly. It loads nothing, not even from here.
const GRAPHS: &str = "/assets/graph-worker-";
/// The same as in `app/shell/graph-policy.txt`.
const GRAPH_POLICY: &str = "default-src 'none'; script-src 'wasm-unsafe-eval'";

/// Where the one connection is.
const CONNECT: &str = "/connect";
/// Where a page of the settings asks for the browsers, and changes who they are.
const BROWSERS: &str = "/browsers";
const INDEX: &str = "/index.html";

/// A file of the page.
#[derive(Debug, Clone, Copy)]
pub struct File {
    /// From the root on, such as `/index.html`.
    pub path: &'static str,
    pub media: &'static str,
    /// The file, packed with gzip.
    pub packed: &'static [u8],
}

/// Makes one new conversation with `servo rpc`, as lines in both directions. It ends when the
/// server lets go of its end.
pub type Pipe = Box<dyn Fn() -> DuplexStream + Send + Sync>;

/// The web interface.
pub struct Web {
    browsers: Browsers,
    codes: Codes,
    rooms: Arc<Rooms>,
    page: &'static [File],
    pipe: Pipe,
    /// Told of each browser that signs in.
    signed_in: Box<dyn Fn(&Browser) + Send + Sync>,
}

impl fmt::Debug for Web {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Web")
            .field("rooms", &self.rooms)
            .finish_non_exhaustive()
    }
}

/// A browser that is signed in, as it is shown to the owner.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Seen {
    pub id: String,
    pub name: String,
    pub address: String,
    /// The name of the browser that let it in, and nobody when it was a terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// When it was let in and last there, in seconds since 1970.
    pub since: u64,
    pub seen: u64,
    /// Whether it has a page open.
    pub is_here: bool,
    /// Whether it is the one that asks.
    pub is_own: bool,
    /// Whether it is asked for a passkey when it comes back.
    #[serde(default)]
    pub has_passkey: bool,
}

/// `browsers` as they are shown. Neither their keys nor how often they were wrong is said.
pub(crate) fn seen(browsers: Vec<Browser>, own: &str, is_here: &dyn Fn(&str) -> bool) -> Vec<Seen> {
    let names: Vec<(String, String)> = browsers
        .iter()
        .map(|it| (it.id.clone(), it.name.clone()))
        .collect();
    let name = |id: &str| names.iter().find(|it| it.0 == id).map(|it| it.1.clone());
    browsers
        .into_iter()
        .map(|it| Seen {
            is_here: is_here(&it.id),
            is_own: it.id == own,
            has_passkey: it.passkey.is_some(),
            by: it.by.as_deref().and_then(name),
            id: it.id,
            name: it.name,
            address: it.address,
            since: it.since,
            seen: it.seen,
        })
        .collect()
}

/// The server at one port.
struct Here {
    web: Arc<Web>,
    port: u16,
    /// The one name that it answers to.
    host: String,
    address: String,
}

impl Web {
    /// The web interface that keeps its browsers in `folder`.
    ///
    /// # Errors
    ///
    /// When the browsers that are signed in cannot be read.
    pub fn new(
        folder: &Path,
        page: &'static [File],
        pipe: Pipe,
        signed_in: impl Fn(&Browser) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        Ok(Self {
            browsers: Browsers::open(folder)?,
            codes: Codes::default(),
            rooms: Arc::default(),
            page,
            pipe,
            signed_in: Box::new(signed_in),
        })
    }

    /// Keep the commands in the sandbox off `port` from now on, also while Servo is not
    /// there. Someone else there could give a browser a page that stays.
    ///
    /// # Errors
    ///
    /// When it cannot be written down.
    pub fn keep_port(&self, port: u16) -> io::Result<()> {
        self.browsers.keep_port(port)
    }

    /// A code that lets one browser in. The one before it stops working.
    ///
    /// # Errors
    ///
    /// When the system gives no random bytes.
    pub fn code(&self) -> io::Result<String> {
        self.codes.make(None, Instant::now())
    }

    /// The browsers that are signed in, as `own` sees them.
    pub(crate) fn known(&self, own: &str) -> Vec<Seen> {
        let there = self.rooms.there();
        seen(self.browsers.list(SystemTime::now()), own, &|id| {
            there.contains(id)
        })
    }

    /// What `browser` has to give before it is let in.
    fn asks(&self, browser: &str) -> Option<Wants> {
        let is_here = self.rooms.there().contains(browser);
        self.browsers.asks(browser, SystemTime::now(), is_here)
    }

    /// End the pages of browsers that are not known any more, and void their codes.
    fn settle(&self) {
        let known = self.browsers.list(SystemTime::now());
        let is_gone = |id: &str| known.iter().all(|it| it.id != id);
        self.codes.void(is_gone);
        self.rooms.end(is_gone);
    }

    /// Sign out `browser` and those it let in, end their pages, and void a code that one of
    /// them asked for. It answers how many are gone.
    ///
    /// # Errors
    ///
    /// When that cannot be kept. Then all of them stay.
    pub fn forget(&self, browser: &str) -> io::Result<usize> {
        let gone = self.browsers.forget(browser)?;
        self.codes.void(|by| gone.contains(by));
        self.rooms.end(|it| gone.contains(it));
        Ok(gone.len())
    }

    /// Set the password that is asked for on top of the link, or take it away. For a new one every page
    /// ends, and each browser is asked for it. It answers how many there are.
    ///
    /// # Errors
    ///
    /// When that cannot be kept. Then nothing changes.
    pub fn set_password(&self, password: Option<Password>) -> io::Result<usize> {
        let is_set = password.is_some();
        let count = self.browsers.set_password(password, SystemTime::now())?;
        if is_set {
            self.rooms.end(|_| true);
        } else {
            // One that waits can have a passkey, which it has to use now.
            self.rooms.end_known();
        }
        Ok(count)
    }

    #[must_use]
    pub fn has_password(&self) -> bool {
        self.browsers.has_password()
    }

    /// Serve until `stopped` is done.
    ///
    /// # Errors
    ///
    /// When the system takes a listener away.
    pub async fn serve(
        self: Arc<Self>,
        on: Listeners,
        stopped: impl Future<Output = ()>,
    ) -> io::Result<()> {
        let host = format!("localhost:{}", on.port);
        let here = Arc::new(Here {
            web: Arc::clone(&self),
            port: on.port,
            address: format!("http://{host}"),
            host,
        });
        let app = Router::new()
            .route(CONNECT, any(connect))
            .route(BROWSERS, any(browsers))
            .fallback(file)
            .layer(middleware::from_fn_with_state(Arc::clone(&here), guard))
            .with_state(here);
        let all = on
            .all
            .into_iter()
            .map(|it| axum::serve(it, app.clone()).into_future());
        let served = tokio::select! {
            served = futures::future::try_join_all(all) => served.map(drop),
            () = stopped => Ok(()),
        };
        let there = self.rooms.there();
        self.rooms.end_all();
        // They were in until now, so nobody who comes back soon is asked for the password.
        for browser in there {
            let _ = self.browsers.see(&browser, SystemTime::now());
        }
        served
    }
}

/// Answer only who asked for this server by its name, and say in each answer what a browser may
/// do with it.
///
/// A site can have its own name lead to this computer. The name it was asked by is then still
/// that of the site.
async fn guard(State(here): State<Arc<Here>>, request: Request, next: Next) -> Response {
    let asked = one(request.headers(), &header::HOST);
    let port = request
        .uri()
        .query()
        .and_then(|it| it.strip_prefix("port="));
    let policy = match (request.uri().path(), port.map(str::parse::<u16>)) {
        (LIVE, Some(Ok(port))) => {
            let policy = LIVE_POLICY.replace("PORT", &port.to_string());
            HeaderValue::from_str(&policy).expect("a number is fine in a header")
        }
        (path, _) if path == VIEW || path == FRAME && request.uri().query().is_some() => request
            .uri()
            .query()
            .and_then(view_policy)
            .and_then(|it| HeaderValue::from_str(&it).ok())
            .unwrap_or(HeaderValue::from_static(FRAME_POLICY)),
        (LIVE | FRAME, _) => HeaderValue::from_static(FRAME_POLICY),
        (path, _) if path.starts_with(GRAPHS) => HeaderValue::from_static(GRAPH_POLICY),
        _ => HeaderValue::from_static(POLICY),
    };
    let mut answer = if asked == Some(here.host.as_str()) {
        next.run(request).await
    } else if asked.is_some_and(|it| is_number(it, here.port))
        && !matches!(request.uri().path(), CONNECT | BROWSERS)
    {
        // A key is good for one address, so there is one.
        let path = request.uri().path_and_query().map_or("/", |it| it.as_str());
        let to = HeaderValue::from_str(&format!("{}{path}", here.address));
        match to {
            Ok(to) => (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, to)]).into_response(),
            Err(_) => StatusCode::BAD_REQUEST.into_response(),
        }
    } else {
        StatusCode::FORBIDDEN.into_response()
    };
    let headers = answer.headers_mut();
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers.insert("content-security-policy", policy);
    answer
}

/// The policy of a view whose address ends with `connect=`, `&resources=`, and its sites. The same is in
/// `app/shell/src/canvases.rs`.
fn view_policy(query: &str) -> Option<String> {
    let (connect, resources) = query.strip_prefix("connect=")?.split_once("&resources=")?;
    let sites = |list: &str| {
        let sites: Vec<&str> = list.split(',').filter(|it| !it.is_empty()).collect();
        sites.iter().all(|it| is_site(it)).then(|| sites.join(" "))
    };
    let connect = Some(sites(connect)?).filter(|it| !it.is_empty());
    let connect = connect.as_deref().unwrap_or("'none'");
    let policy = VIEW_POLICY.replace(" RESOURCES", &format!(" {}", sites(resources)?));
    Some(policy.replace("CONNECT", connect))
}

/// Whether `text` is a site as Servo spells one, such as `https://*.example.com:8443`.
fn is_site(text: &str) -> bool {
    let rest = text
        .strip_prefix("https://")
        .or(text.strip_prefix("wss://"));
    let name = rest.map(|it| it.strip_prefix("*.").unwrap_or(it));
    name.is_some_and(|it| {
        let (name, port) = it.split_once(':').unwrap_or((it, "443"));
        name.contains('.')
            && name
                .bytes()
                .all(|it| it.is_ascii_lowercase() || it.is_ascii_digit() || b"-.".contains(&it))
            && !port.is_empty()
            && port.bytes().all(|it| it.is_ascii_digit())
    })
}

/// The value of a header that is there once.
fn one<'a>(headers: &'a HeaderMap, name: &header::HeaderName) -> Option<&'a str> {
    let mut all = headers.get_all(name).iter();
    let first = all.next()?.to_str().ok()?;
    all.next().is_none().then_some(first)
}

fn is_number(host: &str, port: u16) -> bool {
    host == format!("127.0.0.1:{port}") || host == format!("[::1]:{port}")
}

async fn file(State(here): State<Arc<Here>>, method: Method, uri: Uri) -> Response {
    if !matches!(method, Method::GET | Method::HEAD) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = match uri.path() {
        "/" => INDEX,
        path if path.starts_with("/s/") => INDEX,
        path => path,
    };
    let Some(file) = here.web.page.iter().find(|it| it.path == path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // The name of what is in there changes with what it holds.
    let kept = match path.starts_with("/assets/") {
        true => "public, max-age=31536000, immutable",
        false => "no-cache",
    };
    let headers = [
        (header::CONTENT_TYPE, file.media),
        (header::CONTENT_ENCODING, "gzip"),
        (header::CACHE_CONTROL, kept),
    ];
    (headers, Body::from(file.packed)).into_response()
}

type Upgrade = Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>;

async fn connect(State(here): State<Arc<Here>>, headers: HeaderMap, socket: Upgrade) -> Response {
    opens(here, &headers, socket, Errand::Talks)
}

async fn browsers(State(here): State<Arc<Here>>, headers: HeaderMap, socket: Upgrade) -> Response {
    opens(here, &headers, socket, Errand::Manages)
}

/// What a connection is for, once the browser is in.
#[derive(Clone, Copy)]
enum Errand {
    Talks,
    Manages,
}

fn opens(here: Arc<Here>, headers: &HeaderMap, socket: Upgrade, errand: Errand) -> Response {
    // A browser says which site a page is from, and a page cannot change it.
    if one(headers, &header::ORIGIN) != Some(here.address.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match socket {
        Ok(socket) => socket
            .max_message_size(PART_MOST)
            .max_frame_size(PART_MOST)
            .on_upgrade(move |socket| async move { admit(&here, socket, errand).await }),
        Err(refused) => refused.into_response(),
    }
}

/// See who it is, and let them talk to Servo.
async fn admit(here: &Here, mut socket: WebSocket, errand: Errand) {
    let web = &here.web;
    let room = web.rooms.wait();
    let known = tokio::select! {
        known = enter(here, &mut socket, &room) => known,
        () = room.ends.cancelled() => return,
    };
    let Some(browser) = known else {
        return;
    };
    match errand {
        Errand::Talks => {
            // Only this one is asked whether it is still there, so only this one says so.
            room.is_awake();
            talk(socket, (web.pipe)(), &room).await;
        }
        Errand::Manages => tokio::select! {
            () = manage(here, &mut socket, &browser) => {}
            () = room.ends.cancelled() => {}
        },
    }
    // How long it was away is counted from here on.
    let Some(last) = room.last() else {
        return;
    };
    let web = Arc::clone(web);
    let sees = move || web.browsers.see(&browser, last);
    let _ = tokio::task::spawn_blocking(sees).await;
}

/// See who it is, and have them give the password or the passkey when they need to. It answers the ID of the
/// browser that is in.
async fn enter(here: &Here, socket: &mut WebSocket, room: &Room) -> Option<String> {
    let web = &here.web;
    let known = tokio::time::timeout(DOOR, greet(here, socket, room));
    let (browser, is_new) = known.await.ok()??;
    let wants = web.asks(&browser.id);
    let is_first = matches!(wants, Some(Wants::Password { away: false, .. }));
    if let Some(wants) = wants {
        let gives = give(here, socket, room, &browser.id, wants);
        tokio::time::timeout(PASSWORD, gives).await.ok()??;
    }
    if !room.enter() {
        let _ = say(socket, &Answer::Refused(Refused::Full)).await;
        return None;
    }
    // It can have been forgotten before it had a place that could be ended.
    if web.browsers.find(&browser.id, SystemTime::now()).is_none() {
        let _ = say(socket, &Answer::Refused(Refused::Browser)).await;
        return None;
    }
    if is_new || is_first {
        (web.signed_in)(&browser);
    }
    let id = browser.id;
    say(
        socket,
        &Answer::Welcome {
            browser: id.clone(),
        },
    )
    .await?;
    Some(id)
}

/// Ask for what `wants` says until it is given.
async fn give(
    here: &Here,
    socket: &mut WebSocket,
    room: &Room,
    browser: &str,
    wants: Wants,
) -> Option<()> {
    let (left, away, given) = match wants {
        Wants::Password { left, away } => (left, away, None),
        Wants::Passkey { passkey, left } => {
            let password = used(here, socket, browser, passkey, left).await?;
            let (Some(password), Some(left)) = (password, left) else {
                return Some(());
            };
            (left, true, Some(password))
        }
    };
    password(&here.web, socket, room, browser, (left, away), given).await
}

/// Ask for the passkey, once. It answers with the password when that is given in its place, and
/// is nothing when the browser stays outside.
async fn used(
    here: &Here,
    socket: &mut WebSocket,
    browser: &str,
    passkey: Passkey,
    left: Option<u32>,
) -> Option<Option<String>> {
    let mut challenge = [0; 32];
    getrandom::fill(&mut challenge).ok()?;
    let asks = Answer::Passkey {
        browser: browser.to_owned(),
        passkey: passkey.id.clone(),
        challenge: base64::encode(&challenge),
        left,
    };
    say(socket, &asks).await?;
    let gives = Gives::read(&hear_text(socket).await?);
    let (web, id) = (Arc::clone(&here.web), browser.to_owned());
    let refused = match gives {
        Some(Gives::Password(text)) if left.is_some() => return Some(Some(text)),
        Some(Gives::Passkey(used)) => {
            let asker = Asker {
                address: &here.address,
                challenge: &challenge,
            };
            if passkey.is_used(&used, asker) {
                let sees = move || web.browsers.see(&id, SystemTime::now());
                match tokio::task::spawn_blocking(sees).await.ok()? {
                    Ok(true) => return Some(None),
                    Ok(false) => Refused::Browser,
                    Err(_) => Refused::Failed,
                }
            } else {
                Refused::Passkey
            }
        }
        Some(Gives::Code(code)) if left.is_none() => {
            let takes = move || {
                web.codes
                    .take(&code, Instant::now(), |by| match by {
                        // Another browser can be the one that was stolen too.
                        Some(_) => Err(None),
                        None => web.browsers.set_passkey(&id, None).map_err(Some),
                    })
                    .map(|done| {
                        done.and_then(|_| {
                            let seen = web.browsers.see(&id, SystemTime::now());
                            seen.map_err(Some)
                        })
                    })
            };
            match tokio::task::spawn_blocking(takes).await.ok()? {
                Some(Ok(true)) => return Some(None),
                Some(Ok(false)) => Refused::Browser,
                Some(Err(Some(_))) => Refused::Failed,
                Some(Err(None)) | None => Refused::Code,
            }
        }
        _ => Refused::Unreadable,
    };
    let _ = say(socket, &Answer::Refused(refused)).await;
    None
}

/// Ask for the password until it is right. The first one can be `given` already.
async fn password(
    web: &Arc<Web>,
    socket: &mut WebSocket,
    room: &Room,
    known: &str,
    (mut left, away): (u32, bool),
    mut given: Option<String>,
) -> Option<()> {
    loop {
        let browser = known.to_owned();
        let text = if let Some(text) = given.take() {
            text
        } else {
            let asks = Answer::Password {
                browser: browser.clone(),
                left,
                away,
            };
            say(socket, &asks).await?;
            let Some(Gives::Password(text)) = Gives::read(&hear_text(socket).await?) else {
                let _ = say(socket, &Answer::Refused(Refused::Unreadable)).await;
                return None;
            };
            text
        };
        let (web, number) = (Arc::clone(web), room.number);
        let tries = move || {
            let tried = web.browsers.tries(&browser, &text, SystemTime::now());
            if matches!(tried, Ok(Tried::Forgotten)) {
                // Its other pages and those of whom it let in go along. This one is told first.
                web.rooms.show_out(number);
                web.settle();
            }
            tried
        };
        let refused = match tokio::task::spawn_blocking(tries).await.ok()? {
            Ok(Tried::Right) => return Some(()),
            Ok(Tried::Wrong(more)) => {
                left = more;
                continue;
            }
            Ok(Tried::Forgotten) => Refused::Password,
            Err(_) => Refused::Failed,
        };
        let _ = say(socket, &Answer::Refused(refused)).await;
        return None;
    }
}

/// What a page of the settings can ask.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case", deny_unknown_fields)]
enum Asks {
    /// Who is signed in.
    List,
    /// A code that lets another browser in.
    Link,
    Forget {
        browser: String,
    },
    /// What to have a new passkey sign.
    Passkey,
    /// Ask this browser for the passkey that was made, from now on.
    KeepPasskey {
        passkey: Made,
    },
    DropPasskey,
}

/// Answer what a page of the settings asks, one after the other.
async fn manage(here: &Here, socket: &mut WebSocket, own: &str) {
    let (ends, came) = (Instant::now() + ERRAND, SystemTime::now());
    // Good for one passkey.
    let mut challenge: Option<[u8; 32]> = None;
    while let Ok(Some(said)) = tokio::time::timeout_at(ends.into(), hear_text(socket)).await {
        // The computer can have slept meanwhile, which only the clock on the wall shows.
        if came.elapsed().is_ok_and(|it| it >= ERRAND) {
            return;
        }
        let web = Arc::clone(&here.web);
        let asks = serde_json::from_str(&said);
        let asked = challenge.take();
        if matches!(asks, Ok(Asks::Passkey)) {
            let mut bytes = [0; 32];
            if getrandom::fill(&mut bytes).is_err() {
                return;
            }
            challenge = Some(bytes);
            let answer = serde_json::json!({
                "passkey": { "browser": own, "challenge": base64::encode(&bytes) },
            });
            if say(socket, &answer).await.is_none() {
                return;
            }
            continue;
        }
        let (own, address) = (own.to_owned(), here.address.clone());
        let answers = move || {
            let answer = match asks {
                Ok(Asks::List | Asks::Passkey) => Ok(()),
                Ok(Asks::DropPasskey) => web.browsers.set_passkey(&own, None).map(drop),
                Ok(Asks::KeepPasskey { passkey }) => {
                    let made = asked.and_then(|challenge| {
                        passkey.by(Asker {
                            address: &address,
                            challenge: &challenge,
                        })
                    });
                    match made {
                        Some(made) => web.browsers.set_passkey(&own, Some(made)).map(drop),
                        None => Err(io::Error::other("this passkey can't be used here")),
                    }
                }
                Ok(Asks::Link) => {
                    return match web.codes.make(Some(own), Instant::now()) {
                        Ok(code) => serde_json::json!({ "link": format!("{address}/#{code}") }),
                        Err(error) => serde_json::json!({ "failed": error.to_string() }),
                    };
                }
                Ok(Asks::Forget { browser }) => web.forget(&browser).map(drop),
                Err(error) => Err(error.into()),
            };
            match answer {
                Ok(()) => serde_json::json!({
                    "browsers": web.known(&own), "password": web.has_password(),
                }),
                Err(error) => serde_json::json!({ "failed": error.to_string() }),
            }
        };
        let Ok(answer) = tokio::task::spawn_blocking(answers).await else {
            return;
        };
        if say(socket, &answer).await.is_none() {
            return;
        }
    }
}

/// The next text that a browser sends.
async fn hear_text(socket: &mut WebSocket) -> Option<axum::extract::ws::Utf8Bytes> {
    loop {
        match socket.recv().await?.ok()? {
            Message::Text(said) => return Some(said),
            Message::Ping(_) | Message::Pong(_) => {}
            Message::Binary(_) | Message::Close(_) => return None,
        }
    }
}

async fn say(socket: &mut WebSocket, what: &impl serde::Serialize) -> Option<()> {
    let text = serde_json::to_string(what).ok()?;
    socket.send(Message::Text(text.into())).await.ok()
}

/// See who it is. It answers whether it signed in just now.
async fn greet(here: &Here, socket: &mut WebSocket, room: &Room) -> Option<(Browser, bool)> {
    let web = &here.web;
    let door = Door::new(here.address.clone()).ok()?;
    say(socket, &door.asks(&web.browsers)).await?;
    let said = hear_text(socket).await?;
    let heard = {
        let web = Arc::clone(web);
        // It waits for the disk.
        let hears = move || {
            let now = (Instant::now(), SystemTime::now());
            let there = web.rooms.there();
            let is_here = |id: &str| there.contains(id);
            door.hear(&said, &web.browsers, &web.codes, now, is_here)
        };
        tokio::task::spawn_blocking(hears).await.ok()?
    };
    let refused = match heard {
        Ok(known) => {
            room.is_of(&known.browser.id);
            return Some((known.browser, known.is_new));
        }
        Err(refused) => refused,
    };
    let _ = say(socket, &Answer::Refused(refused)).await;
    None
}

/// Carry what a page and Servo say to one another, unread, until one of them is gone.
async fn talk(socket: WebSocket, pipe: DuplexStream, room: &Room) {
    let (to_page, from_page) = socket.split();
    let (from_servo, to_servo) = tokio::io::split(pipe);
    tokio::select! {
        () = hear(from_page, to_servo, room) => {}
        () = tell(from_servo, to_page, room) => {}
        () = room.ends.cancelled() => {}
    }
}

async fn hear(mut page: SplitStream<WebSocket>, mut servo: WriteHalf<DuplexStream>, room: &Room) {
    // An answer to what `tell` asks counts as a word. Over a slow line that question waits behind
    // all that is sent, so a page also says something empty by itself.
    while let Ok(Some(Ok(said))) = tokio::time::timeout(GONE, page.next()).await {
        // What is typed right after a long sleep is not known to be the owner's.
        if !room.is_awake() {
            break;
        }
        let written = match &said {
            Message::Text(text) => servo.write_all(text.as_bytes()).await,
            Message::Binary(bytes) => servo.write_all(bytes).await,
            Message::Ping(_) | Message::Pong(_) => Ok(()),
            Message::Close(_) => break,
        };
        if written.is_err() {
            break;
        }
    }
}

async fn tell(
    mut servo: ReadHalf<DuplexStream>,
    mut page: SplitSink<WebSocket, Message>,
    room: &Room,
) {
    let mut asks = tokio::time::interval(ASKS);
    asks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut part = vec![0; SENT_MOST];
    loop {
        let message = tokio::select! {
            read = servo.read(&mut part) => match read {
                Ok(0) | Err(_) => break,
                Ok(count) => Message::Binary(part[..count].to_vec().into()),
            },
            _ = asks.tick() => {
                if !room.is_awake() {
                    break;
                }
                Message::Ping(Vec::new().into())
            }
        };
        // A slow page slows this down, and with it what Servo sends.
        if page.send(message).await.is_err() {
            return;
        }
    }
    let _ = page.close().await;
}

#[cfg(test)]
mod tests;
