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

use crate::browsers::{Browser, Browsers};
use crate::code::Codes;
use crate::door::{Answer, Door, Refused};
use crate::listen::Listeners;
use crate::rooms::{Room, Rooms};

/// How long a browser has to say who it is.
const DOOR: Duration = Duration::from_secs(10);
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
    img-src 'self' blob:; connect-src 'self'; worker-src 'self'; manifest-src 'self'; \
    base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// Where the one connection is.
const CONNECT: &str = "/connect";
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

    /// A code that lets one browser in. The one before it stops working.
    ///
    /// # Errors
    ///
    /// When the system gives no random bytes.
    pub fn code(&self) -> io::Result<String> {
        self.codes.make(None, Instant::now())
    }

    /// The browsers that are signed in, and whether each has a page open.
    #[must_use]
    pub fn browsers(&self) -> Vec<(Browser, bool)> {
        let there = self.rooms.there();
        let all = self.browsers.list(SystemTime::now()).into_iter();
        all.map(|it| (there.contains(&it.id), it))
            .map(|(is_there, it)| (it, is_there))
            .collect()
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
        self.rooms.end(&gone);
        Ok(gone.len())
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
        self.rooms.end_all();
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
    let mut answer = if asked == Some(here.host.as_str()) {
        next.run(request).await
    } else if asked.is_some_and(|it| is_number(it, here.port)) && request.uri().path() != CONNECT {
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
        ("content-security-policy", POLICY),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    answer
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

async fn connect(
    State(here): State<Arc<Here>>,
    headers: HeaderMap,
    socket: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Response {
    // A browser says which site a page is from, and a page cannot change it.
    if one(&headers, &header::ORIGIN) != Some(here.address.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match socket {
        Ok(socket) => socket
            .max_message_size(PART_MOST)
            .max_frame_size(PART_MOST)
            .on_upgrade(move |socket| async move { admit(&here, socket).await }),
        Err(refused) => refused.into_response(),
    }
}

/// See who it is, and let them talk to Servo.
async fn admit(here: &Here, mut socket: WebSocket) {
    let web = &here.web;
    let room = web.rooms.wait();
    let known = tokio::select! {
        known = tokio::time::timeout(DOOR, greet(here, &mut socket, &room)) => known,
        () = room.ends.cancelled() => return,
    };
    let Ok(Some(())) = known else {
        return;
    };
    talk(socket, (web.pipe)(), &room).await;
}

async fn say(socket: &mut WebSocket, what: &impl serde::Serialize) -> Option<()> {
    let text = serde_json::to_string(what).ok()?;
    socket.send(Message::Text(text.into())).await.ok()
}

async fn greet(here: &Here, socket: &mut WebSocket, room: &Room) -> Option<()> {
    let web = &here.web;
    let door = Door::new(here.address.clone()).ok()?;
    say(socket, &door.asks(&web.browsers)).await?;
    let said = loop {
        match socket.recv().await?.ok()? {
            Message::Text(said) => break said,
            Message::Ping(_) | Message::Pong(_) => {}
            Message::Binary(_) | Message::Close(_) => return None,
        }
    };
    let heard = {
        let web = Arc::clone(web);
        // It waits for the disk.
        let hears = move || {
            let now = (Instant::now(), SystemTime::now());
            door.hear(&said, &web.browsers, &web.codes, now)
        };
        tokio::task::spawn_blocking(hears).await.ok()?
    };
    let refused = match heard {
        Ok(browser) => {
            if browser.is_new {
                (web.signed_in)(&browser.browser);
            }
            let id = browser.browser.id;
            if !room.enter(&id) {
                Refused::Full
            // It can have been forgotten before it had a place that could be ended.
            } else if web.browsers.find(&id, SystemTime::now()).is_none() {
                Refused::Browser
            } else {
                return say(socket, &Answer::Welcome { browser: id }).await;
            }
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
        () = hear(from_page, to_servo) => {}
        () = tell(from_servo, to_page) => {}
        () = room.ends.cancelled() => {}
    }
}

async fn hear(mut page: SplitStream<WebSocket>, mut servo: WriteHalf<DuplexStream>) {
    // An answer to what `tell` asks counts as a word.
    while let Ok(Some(Ok(said))) = tokio::time::timeout(GONE, page.next()).await {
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

async fn tell(mut servo: ReadHalf<DuplexStream>, mut page: SplitSink<WebSocket, Message>) {
    let mut asks = tokio::time::interval(ASKS);
    asks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut part = vec![0; SENT_MOST];
    loop {
        let message = tokio::select! {
            read = servo.read(&mut part) => match read {
                Ok(0) | Err(_) => break,
                Ok(count) => Message::Binary(part[..count].to_vec().into()),
            },
            _ = asks.tick() => Message::Ping(Vec::new().into()),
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
