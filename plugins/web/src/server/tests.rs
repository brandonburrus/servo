use std::sync::Mutex;

use serde_json::{Value, json};
use tokio::io::AsyncBufReadExt;
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{self, Message as Said};

use super::*;
use crate::base64;
use crate::listen::listen;
use crate::signed::tests::Key;
use crate::signed::{Does, Signed};

type Socket = tokio_tungstenite::WebSocketStream<TcpStream>;

const PAGE: &[File] = &[
    File {
        path: "/index.html",
        media: "text/html; charset=utf-8",
        packed: b"index",
    },
    File {
        path: "/assets/a.js",
        media: "text/javascript",
        packed: b"script",
    },
];

/// A server whose Servo says back each line, with `heard: ` before it.
struct Running {
    _home: tempfile::TempDir,
    web: Arc<Web>,
    port: u16,
    names: Arc<Mutex<Vec<String>>>,
    stop: Option<oneshot::Sender<()>>,
    done: tokio::task::JoinHandle<io::Result<()>>,
}

impl Running {
    async fn new() -> Self {
        let home = tempfile::tempdir().expect("a folder");
        let names = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&names);
        let web = Web::new(home.path(), PAGE, Box::new(echo), move |it| {
            heard.lock().expect("nobody panicked").push(it.name.clone());
        });
        let web = Arc::new(web.expect("a new one"));
        let on = listen(0).await.expect("a free port");
        let port = on.port();
        let (stop, stopped) = oneshot::channel();
        let done = tokio::spawn(Arc::clone(&web).serve(on, async {
            let _ = stopped.await;
        }));
        Self {
            _home: home,
            web,
            port,
            names,
            stop: Some(stop),
            done,
        }
    }

    fn address(&self) -> String {
        format!("http://localhost:{}", self.port)
    }

    /// Send `request` as it is, and read all that comes back.
    async fn raw(&self, request: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port))
            .await
            .expect("it listens");
        stream.write_all(request.as_bytes()).await.expect("sent");
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await.expect("read");
        String::from_utf8(answer).expect("plain text")
    }

    async fn get(&self, path: &str, host: &str) -> String {
        self.raw(&format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
        ))
        .await
    }

    async fn open(&self, host: &str, origin: Option<&str>) -> Result<Socket, tungstenite::Error> {
        self.open_at(CONNECT, host, origin).await
    }

    async fn open_at(
        &self,
        path: &str,
        host: &str,
        origin: Option<&str>,
    ) -> Result<Socket, tungstenite::Error> {
        let mut request = format!("ws://{host}{path}").into_client_request()?;
        if let Some(origin) = origin {
            request
                .headers_mut()
                .insert("origin", origin.parse().expect("a plain value"));
        }
        let stream = TcpStream::connect(("127.0.0.1", self.port)).await?;
        tokio_tungstenite::client_async(request, stream)
            .await
            .map(|(socket, _)| socket)
    }

    async fn door(&self) -> (Socket, Value) {
        let host = format!("localhost:{}", self.port);
        let mut socket = self
            .open(&host, Some(&self.address()))
            .await
            .expect("it opens");
        let asked = hear(&mut socket).await.expect("it asks");
        (socket, asked)
    }

    fn sign(&self, asked: &Value, key: &Key, does: Does<'_>) -> String {
        let text = |name: &str| asked[name].as_str().expect("a text").to_owned();
        let challenge = base64::decode(&text("challenge")).expect("bytes");
        let (servo, address) = (text("servo"), self.address());
        let signed = Signed {
            servo: &servo,
            address: &address,
            challenge: &challenge,
            does,
        };
        base64::encode(&key.sign(&signed))
    }

    async fn sign_in(&self, key: &Key, code: &str) -> (Socket, Value) {
        let (mut socket, asked) = self.door().await;
        let signature = self.sign(
            &asked,
            key,
            Does::SignIn {
                code,
                key: key.public(),
            },
        );
        let said = json!({
            "do": "sign-in", "code": code, "key": base64::encode(key.public()),
            "name": "Firefox on Linux", "signature": signature,
        });
        socket
            .send(Said::text(said.to_string()))
            .await
            .expect("sent");
        let answer = hear(&mut socket).await.expect("an answer");
        (socket, answer)
    }

    async fn connect(&self, key: &Key, browser: &str) -> (Socket, Value) {
        let (mut socket, asked) = self.door().await;
        let signature = self.sign(&asked, key, Does::Connect);
        let said = json!({ "do": "connect", "browser": browser, "signature": signature });
        socket
            .send(Said::text(said.to_string()))
            .await
            .expect("sent");
        let answer = hear(&mut socket).await.expect("an answer");
        (socket, answer)
    }

    async fn let_in(&self) -> (Socket, Key, String) {
        let key = Key::new();
        let code = self.web.code().expect("random bytes");
        let (socket, answer) = self.sign_in(&key, &code).await;
        let browser = answer["welcome"]["browser"]
            .as_str()
            .expect("it is in")
            .to_owned();
        (socket, key, browser)
    }
}

fn echo() -> DuplexStream {
    let (near, far) = tokio::io::duplex(1024);
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(far);
        let mut lines = tokio::io::BufReader::new(read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let said = format!("heard: {line}\n");
            if write.write_all(said.as_bytes()).await.is_err() {
                break;
            }
        }
    });
    near
}

/// The next thing that is said, or nothing when the connection ends.
async fn hear(socket: &mut Socket) -> Option<Value> {
    loop {
        match socket.next().await?.ok()? {
            Said::Text(text) => return serde_json::from_str(&text).ok(),
            Said::Ping(_) | Said::Pong(_) => {}
            _ => return None,
        }
    }
}

async fn line(socket: &mut Socket) -> String {
    let mut line = Vec::new();
    while !line.ends_with(b"\n") {
        match socket.next().await.expect("more").expect("no error") {
            Said::Binary(part) => line.extend_from_slice(&part),
            Said::Ping(_) | Said::Pong(_) => {}
            other => panic!("{other:?}"),
        }
    }
    String::from_utf8(line).expect("plain text")
}

#[tokio::test]
async fn a_browser_signs_in_talks_and_comes_back() {
    let running = Running::new().await;
    let (mut socket, key, browser) = running.let_in().await;
    assert_eq!(
        *running.names.lock().expect("nobody panicked"),
        ["Firefox on Linux"]
    );
    // A long line can come in parts.
    for part in ["{\"a\":", "1}\n"] {
        socket.send(Said::text(part)).await.expect("sent");
    }
    assert_eq!(line(&mut socket).await, "heard: {\"a\":1}\n");
    let long = "x".repeat(300_000);
    socket
        .send(Said::text(format!("{long}\n")))
        .await
        .expect("sent");
    assert_eq!(line(&mut socket).await, format!("heard: {long}\n"));
    assert!(running.web.known("")[0].is_here, "it has a page open");

    let (mut again, answer) = running.connect(&key, &browser).await;
    assert_eq!(answer["welcome"]["browser"], browser);
    again.send(Said::text("again\n")).await.expect("sent");
    assert_eq!(line(&mut again).await, "heard: again\n");
    assert_eq!(running.names.lock().expect("nobody panicked").len(), 1);
}

#[tokio::test]
async fn nothing_is_passed_on_before_a_browser_is_known() {
    let running = Running::new().await;
    let (mut socket, _) = running.door().await;
    let hello = r#"{"jsonrpc":"2.0","id":1,"method":"hello","params":{"protocol":1}}"#;
    socket
        .send(Said::text(format!("{hello}\n")))
        .await
        .expect("sent");
    assert_eq!(
        hear(&mut socket).await,
        Some(json!({ "refused": "unreadable" }))
    );
    assert_eq!(hear(&mut socket).await, None);
    // One try for each connection.
    let (mut socket, answer) = running.sign_in(&Key::new(), "0000-0000-0000").await;
    assert_eq!(answer, json!({ "refused": "code" }));
    assert_eq!(hear(&mut socket).await, None);
}

#[tokio::test]
async fn a_forgotten_browser_is_out_at_once_with_those_it_let_in() {
    let running = Running::new().await;
    let (mut socket, key, browser) = running.let_in().await;
    let code = running
        .web
        .codes
        .make(Some(browser.clone()), Instant::now())
        .expect("random bytes");
    let (mut second, _) = running.sign_in(&Key::new(), &code).await;
    let code = running
        .web
        .codes
        .make(Some(browser.clone()), Instant::now())
        .expect("random bytes");
    assert_eq!(running.web.forget(&browser).expect("written"), 2);
    assert_eq!(hear(&mut socket).await, None);
    assert_eq!(hear(&mut second).await, None);
    assert_eq!(
        running.connect(&key, &browser).await.1,
        json!({ "refused": "browser" })
    );
    assert_eq!(
        running.sign_in(&key, &code).await.1,
        json!({ "refused": "code" })
    );
}

#[tokio::test]
async fn only_its_own_page_can_connect() {
    let running = Running::new().await;
    let port = running.port;
    let (host, own) = (format!("localhost:{port}"), running.address());
    let code = |opened: Result<Socket, tungstenite::Error>| match opened {
        Err(tungstenite::Error::Http(answer)) => answer.status().as_u16(),
        other => panic!("{other:?}"),
    };
    for origin in [
        None,
        Some("null"),
        Some("http://localhost:3000"),
        Some("https://example.com"),
        Some(&*format!("https://localhost:{port}")),
        Some(&*format!("http://127.0.0.1:{port}")),
    ] {
        assert_eq!(code(running.open(&host, origin).await), 403, "{origin:?}");
    }
    for host in [
        format!("example.com:{port}"),
        format!("127.0.0.1:{port}"),
        "localhost".into(),
    ] {
        assert_eq!(code(running.open(&host, Some(&own)).await), 403, "{host}");
    }
}

#[tokio::test]
async fn it_answers_to_one_name() {
    let running = Running::new().await;
    let port = running.port;
    for host in [
        "example.com",
        "localhost",
        "localhost:1",
        &format!("localhost.example.com:{port}"),
    ] {
        let answer = running.get("/", host).await;
        assert!(answer.starts_with("HTTP/1.1 403"), "{host}: {answer}");
        assert!(!answer.contains("index"));
    }
    for host in [format!("127.0.0.1:{port}"), format!("[::1]:{port}")] {
        let answer = running.get("/s/1?a=b", &host).await;
        assert!(answer.starts_with("HTTP/1.1 307"), "{answer}");
        assert!(
            answer.contains(&format!("location: http://localhost:{port}/s/1?a=b\r\n")),
            "{answer}"
        );
    }
    let twice =
        format!("GET / HTTP/1.1\r\nHost: localhost:{port}\r\nHost: a\r\nConnection: close\r\n\r\n");
    assert!(!running.raw(&twice).await.starts_with("HTTP/1.1 200"));
}

#[tokio::test]
async fn the_page_is_the_same_for_everyone_and_closed_to_other_sites() {
    let running = Running::new().await;
    let host = format!("localhost:{}", running.port);
    let index = running.get("/", &host).await;
    assert!(
        index.starts_with("HTTP/1.1 200") && index.ends_with("\r\n\r\nindex"),
        "{index}"
    );
    assert_eq!(index.matches("cache-control: no-cache").count(), 1);
    assert!(
        running
            .get("/s/01ABC", &host)
            .await
            .ends_with("\r\n\r\nindex")
    );
    let script = running.get("/assets/a.js", &host).await;
    assert!(
        script.contains("immutable") && script.contains("content-encoding: gzip"),
        "{script}"
    );
    let none = running.get("/browsers.json", &host).await;
    assert!(none.starts_with("HTTP/1.1 404"), "{none}");
    let post = format!(
        "POST / HTTP/1.1\r\nHost: {host}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let post = running.raw(&post).await;
    assert!(post.starts_with("HTTP/1.1 405"), "{post}");
    let strange = running.get("/", "example.com").await;
    for answer in [index, script, none, post, strange] {
        for header in [
            "content-security-policy: default-src 'none'; script-src 'self';",
            "frame-ancestors 'none'",
            "x-content-type-options: nosniff",
            "referrer-policy: no-referrer",
            "cross-origin-opener-policy: same-origin",
            "cross-origin-resource-policy: same-origin",
        ] {
            assert!(answer.contains(header), "{header} in {answer}");
        }
        assert!(!answer.contains("access-control-"), "{answer}");
        assert!(!answer.contains("set-cookie"), "{answer}");
    }
}

#[tokio::test]
async fn it_stops_with_its_pages() {
    let mut running = Running::new().await;
    let (mut socket, ..) = running.let_in().await;
    running
        .stop
        .take()
        .expect("it runs")
        .send(())
        .expect("it listens");
    (&mut running.done)
        .await
        .expect("no panic")
        .expect("no error");
    assert_eq!(hear(&mut socket).await, None);
    TcpStream::connect(("127.0.0.1", running.port))
        .await
        .expect_err("nobody is there");
}

#[tokio::test(start_paused = true)]
async fn a_page_that_says_nothing_is_gone() {
    let running = Running::new().await;
    let (socket, ..) = running.let_in().await;
    assert!(running.web.known("")[0].is_here);
    // A socket that is not read answers no ping.
    tokio::time::sleep(GONE + Duration::from_secs(1)).await;
    for _ in 0..100 {
        if !running.web.known("")[0].is_here {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!running.web.known("")[0].is_here);
    drop(socket);
}

/// Over a slow line the question whether it is there comes late, and with it the answer.
#[tokio::test(start_paused = true)]
async fn a_page_that_says_something_empty_is_there() {
    let running = Running::new().await;
    let (mut socket, ..) = running.let_in().await;
    for _ in 0..6 {
        tokio::time::sleep(GONE / 3).await;
        socket.send(Said::text("")).await.expect("sent");
    }
    socket.send(Said::text("still\n")).await.expect("sent");
    assert_eq!(line(&mut socket).await, "heard: still\n");
    assert!(running.web.known("")[0].is_here);
}

/// What the browser says when it is asked for the password, and what it hears then.
async fn give(socket: &mut Socket, text: &str) -> Option<Value> {
    let said = json!({ "password": text }).to_string();
    socket.send(Said::text(said)).await.expect("sent");
    hear(socket).await
}

#[tokio::test]
async fn a_password_is_asked_for_after_the_link_and_of_those_who_were_in() {
    let running = Running::new().await;
    let (mut open, key, browser) = running.let_in().await;
    let password = Password::with("correct horse", 10).expect("random bytes");
    let count = running.web.set_password(Some(password));
    assert_eq!(count.expect("written"), 1);
    assert_eq!(hear(&mut open).await, None, "a page that was open ends");

    let asked = |browser: &str, left| json!({ "password": { "browser": browser, "left": left, "away": false } });
    let (mut back, answer) = running.connect(&key, &browser).await;
    assert_eq!(answer, asked(&browser, 5));
    assert_eq!(give(&mut back, "no").await, Some(asked(&browser, 4)));
    // Leaving gives no more tries, and coming again is not being let in.
    drop(back);
    let (mut back, answer) = running.connect(&key, &browser).await;
    assert_eq!(answer, asked(&browser, 4));
    let welcome = give(&mut back, "correct horse").await.expect("it is right");
    assert_eq!(welcome["welcome"]["browser"], browser);
    back.send(Said::text("in\n")).await.expect("sent");
    assert_eq!(line(&mut back).await, "heard: in\n");
    // It is asked no more while it comes and goes.
    let (_page, answer) = running.connect(&key, &browser).await;
    assert_eq!(answer["welcome"]["browser"], browser);

    // A new browser is not in before it gave the password, whatever else it says.
    let names = || running.names.lock().expect("nobody panicked").len();
    let before = names();
    let code = running.web.code().expect("random bytes");
    let (mut new, answer) = running.sign_in(&Key::new(), &code).await;
    assert_eq!(answer["password"]["left"], 5);
    assert_eq!(names(), before);
    new.send(Said::text("{}\n")).await.expect("sent");
    assert_eq!(
        hear(&mut new).await,
        Some(json!({ "refused": "unreadable" }))
    );

    running.web.set_password(None).expect("written");
    let (_page, answer) = running.connect(&key, &browser).await;
    assert_eq!(answer["welcome"]["browser"], browser);
}

/// One that was away waits for the password, and was not there because of that.
#[tokio::test]
async fn a_browser_that_waits_for_the_password_was_not_there() {
    let mut running = Running::new().await;
    let (open, key, browser) = running.let_in().await;
    // Its page writes down when it was there as it goes.
    drop(open);
    while running.web.known("")[0].is_here {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let password = Password::with("correct horse", 10).expect("random bytes");
    running.web.set_password(Some(password)).expect("written");
    let long_ago = SystemTime::now() - Duration::from_secs(24 * 60 * 60);
    running.web.browsers.pretend(&browser, long_ago);
    let (mut waits, answer) = running.connect(&key, &browser).await;
    assert_eq!(answer["password"]["away"], true, "{answer}");
    assert!(!running.web.known("")[0].is_here);
    let asks = |web: &Web| web.browsers.asks(&browser, SystemTime::now());
    assert!(asks(&running.web).is_some());

    let stop = running.stop.take().expect("it runs");
    stop.send(()).expect("it listens");
    let done = (&mut running.done).await.expect("no panic");
    done.expect("no error");
    assert_eq!(hear(&mut waits).await, None);
    assert!(asks(&running.web).is_some(), "it still has to give it");
}

#[tokio::test]
async fn five_wrong_passwords_forget_the_browser_and_whom_it_let_in() {
    let running = Running::new().await;
    let (_open, key, browser) = running.let_in().await;
    let code = running
        .web
        .codes
        .make(Some(browser.clone()), Instant::now());
    let second = Key::new();
    let (_open, answer) = running.sign_in(&second, &code.expect("random bytes")).await;
    let other = answer["welcome"]["browser"]
        .as_str()
        .expect("it is in")
        .to_owned();
    let password = Password::with("correct horse", 10).expect("random bytes");
    running.web.set_password(Some(password)).expect("written");
    // Many at once are no more tries than one after the other.
    let (mut one, _) = running.connect(&key, &browser).await;
    let (mut two, _) = running.connect(&key, &browser).await;
    for left in [4, 3, 2, 1] {
        let socket = if left % 2 == 0 { &mut one } else { &mut two };
        assert_eq!(
            give(socket, "no").await.expect("asked")["password"]["left"],
            left
        );
    }
    let said = give(&mut one, "no").await;
    assert!(
        said.is_none() || said == Some(json!({ "refused": "password" })),
        "{said:?}"
    );
    let refused = json!({ "refused": "browser" });
    assert_eq!(running.connect(&key, &browser).await.1, refused);
    assert_eq!(running.connect(&second, &other).await.1, refused);
    assert_eq!(hear(&mut two).await, None);
}

#[tokio::test]
async fn a_page_of_the_settings_lists_lets_in_and_forgets() {
    let running = Running::new().await;
    let (mut talks, key, browser) = running.let_in().await;
    let mut socket = {
        let (host, own) = (format!("localhost:{}", running.port), running.address());
        assert!(running.open_at(BROWSERS, &host, None).await.is_err());
        let opened = running.open_at(BROWSERS, &host, Some(&own)).await;
        opened.expect("it opens")
    };
    let asked = hear(&mut socket).await.expect("a challenge");
    let signature = running.sign(&asked, &key, Does::Connect);
    let ask = |what: Value| Said::text(what.to_string());
    let connect = json!({ "do": "connect", "browser": browser, "signature": signature });
    socket.send(ask(connect)).await.expect("sent");
    assert_eq!(
        hear(&mut socket).await.expect("in")["welcome"]["browser"],
        browser
    );

    socket
        .send(ask(json!({ "do": "list" })))
        .await
        .expect("sent");
    let all = hear(&mut socket).await.expect("the browsers");
    assert_eq!(all["password"], false);
    assert_eq!(all["browsers"][0]["is_own"], true);
    assert_eq!(all["browsers"][0]["is_here"], true);
    assert!(all["browsers"][0].get("key").is_none());

    socket
        .send(ask(json!({ "do": "link" })))
        .await
        .expect("sent");
    let link = hear(&mut socket).await.expect("a link")["link"].clone();
    let code = link
        .as_str()
        .and_then(|it| it.split_once("/#"))
        .expect("a link")
        .1;
    let (_second, answer) = running.sign_in(&Key::new(), code).await;
    let second = answer["welcome"]["browser"].clone();
    socket
        .send(ask(json!({ "do": "forget", "browser": second })))
        .await
        .expect("sent");
    let left = hear(&mut socket).await.expect("the browsers");
    assert_eq!(left["browsers"].as_array().map(Vec::len), Some(1));

    socket
        .send(ask(json!({ "do": "else" })))
        .await
        .expect("sent");
    assert!(hear(&mut socket).await.expect("an answer")["failed"].is_string());
    // It ends with its browser, and the page that talks to Servo does too.
    socket
        .send(ask(json!({ "do": "forget", "browser": browser })))
        .await
        .expect("sent");
    while hear(&mut socket).await.is_some() {}
    assert_eq!(hear(&mut talks).await, None);
}
