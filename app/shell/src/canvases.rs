//! The frame that a canvas is shown in. What it holds was written by a model or a plugin, so it reaches nothing, or
//! nothing but the server of its plugin.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{
    Url,
    http::{HeaderValue, Request, Response, StatusCode, header},
};

/// The address of the frame, for the page of a window.
pub const SCHEME: &str = "servo-canvas";

const FRAME: &str = include_str!("../../page/public/frame.html");
/// What the page from a plugin's server is shown in, and its policy, for the port that its address names.
const LIVE: &str = include_str!("../../page/public/live.html");
const LIVE_POLICY: &str = include_str!("../live-policy.txt");
/// Its policy. Only a page of this app can have it in itself, since no other knows this scheme.
const POLICY: &str = include_str!("../frame-policy.txt");

/// Runs in each frame before its own scripts, also in one that a page hides. No policy closes these.
pub const NO_DIRECT: &str = r#"if (self !== top)
  for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection", "RTCDataChannel", "RTCIceTransport", "WebTransport"])
    try { Object.defineProperty(self, name, { value: undefined }); } catch {}"#;

/// The same few bytes for whoever asks. The page comes to it later, from the app around it.
pub fn frame(request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let uri = request.uri();
    let port = uri.query().and_then(|it| it.strip_prefix("port="));
    let (body, policy) = match (uri.path(), port.map(str::parse::<u16>)) {
        ("/", _) => (FRAME, POLICY.to_owned()),
        ("/live.html", Some(Ok(port))) => (LIVE, LIVE_POLICY.replace("PORT", &port.to_string())),
        _ => ("", POLICY.to_owned()),
    };
    let mut answer = Response::new(Cow::Borrowed(body.as_bytes()));
    if body.is_empty() {
        *answer.status_mut() = StatusCode::NOT_FOUND;
    }
    let headers = answer.headers_mut();
    for (name, value) in [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    let policy = HeaderValue::from_str(policy.trim_ascii_end());
    headers.insert(header::CONTENT_SECURITY_POLICY, policy.expect("it is text"));
    answer
}

/// The ports of this computer where Servo passes a canvas on to the server of its plugin. They are only added to,
/// because a canvas that is closed is often opened again.
static REACHED: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());

fn is_reached(host: &str, port: Option<u16>) -> bool {
    host == "127.0.0.1"
        && port.is_some_and(|port| REACHED.lock().is_ok_and(|all| all.contains(&port)))
}

/// Let a frame go to `address`. Servo said it, and the page passes it on.
pub fn reach(address: &str) -> Result<(), String> {
    let wrong = || "This canvas is not on this computer".to_owned();
    let url = Url::parse(address).map_err(|_| wrong())?;
    match (url.scheme(), url.host_str(), url.port()) {
        ("http", Some("127.0.0.1"), Some(port)) => {
            REACHED.lock().map_err(|_| wrong())?.insert(port);
            Ok(())
        }
        _ => Err(wrong()),
    }
}

/// Whether a page of the app may go there: to its own files, and a frame to what it shows canvases in.
pub fn is_own(url: &Url) -> bool {
    matches!(url.scheme(), "tauri" | SCHEME)
        || url.scheme() == "http" && is_reached(url.host_str().unwrap_or_default(), url.port())
}

/// A proxy that leads to the servers of canvases and to nothing else. The window has all it needs in the app, so
/// what still asks for a connection is a canvas that found a way that its policy doesn't close, such as connecting
/// ahead of time. Where no port can be had, nobody listens at the address, and that is the same but for those servers.
pub fn proxy() -> Url {
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).and_then(|listener| {
        let port = listener.local_addr()?.port();
        std::thread::Builder::new()
            .name("canvases".into())
            .spawn(move || serve(&listener))?;
        Ok(port)
    });
    Url::parse(&format!("http://127.0.0.1:{}", port.unwrap_or(1))).expect("it is an address")
}

fn serve(listener: &TcpListener) {
    for client in listener.incoming() {
        match client {
            // Whoever left does not wait for anything.
            Ok(client) => drop(std::thread::Builder::new().spawn(move || pass(client))),
            // Too many files are open, which passes.
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// The most that the lines before a body may take, and how long they may.
const HEAD_MOST: u64 = 256 * 1024;
const HEAD_WITHIN: Duration = Duration::from_secs(10);

/// One request. WebKit makes a tunnel for each connection, or asks for the whole address.
fn pass(client: TcpStream) -> io::Result<()> {
    client.set_nodelay(true)?;
    client.set_read_timeout(Some(HEAD_WITHIN))?;
    let mut from_client = BufReader::new(client.try_clone()?);
    let mut lines = Vec::new();
    {
        let mut head = (&mut from_client).take(HEAD_MOST);
        loop {
            let mut line = Vec::new();
            head.read_until(b'\n', &mut line)?;
            match line.as_slice() {
                b"\r\n" | b"\n" => break,
                it if !it.ends_with(b"\n") => return Ok(()),
                _ => lines.push(line),
            }
        }
    }
    let mut to_client = client.try_clone()?;
    let Some((port, first)) = lines.first().and_then(|first| wanted(first)) else {
        to_client.write_all(
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )?;
        return client.shutdown(Shutdown::Both);
    };
    let Ok(server) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)) else {
        to_client.write_all(
            b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )?;
        return client.shutdown(Shutdown::Both);
    };
    server.set_nodelay(true)?;
    // An answer that goes on for as long as its page is there has no end to wait for.
    client.set_read_timeout(None)?;
    let (mut from_server, mut to_server) = (server.try_clone()?, server.try_clone()?);
    match first {
        None => to_client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?,
        // The gate at that port closes the connection behind its answer, so no second request is on it.
        Some(first) => to_server
            .write_all(&[first.into_bytes(), lines[1..].concat(), b"\r\n".to_vec()].concat())?,
    }
    std::thread::scope(|all| {
        all.spawn(|| {
            let _ = io::copy(&mut from_client, &mut to_server);
            let _ = server.shutdown(Shutdown::Both);
        });
        let _ = io::copy(&mut from_server, &mut to_client);
        let _ = client.shutdown(Shutdown::Both);
    });
    Ok(())
}

/// The port that the first line of a request wants, when a canvas is there, and that line for it. A tunnel has none.
fn wanted(first: &[u8]) -> Option<(u16, Option<String>)> {
    let mut words = std::str::from_utf8(first).ok()?.trim_end().split(' ');
    let (method, target) = (words.next()?, words.next()?);
    let (site, line) = match method {
        "CONNECT" => (target, None),
        _ => {
            let rest = target.strip_prefix("http://")?;
            let (site, path) = rest.split_at(rest.find('/')?);
            (site, Some(format!("{method} {path} HTTP/1.1\r\n")))
        }
    };
    let (host, port) = site.rsplit_once(':')?;
    let port = port.parse().ok()?;
    is_reached(host, Some(port)).then_some((port, line))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(proxy: &Url, request: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port().unwrap())).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut said = String::new();
        stream.read_to_string(&mut said).unwrap();
        said
    }

    #[test]
    fn the_frame_of_a_live_page_lets_it_go_to_one_port() {
        let ask = |path: &str| {
            let uri = format!("{SCHEME}://localhost{path}");
            let answer = frame(&Request::builder().uri(uri).body(Vec::new()).unwrap());
            let policy = &answer.headers()[header::CONTENT_SECURITY_POLICY];
            (
                answer.status().as_u16(),
                policy.to_str().unwrap().to_owned(),
            )
        };
        assert!(
            ask("/live.html?port=4000")
                .1
                .contains("frame-src http://127.0.0.1:4000;")
        );
        assert_eq!(
            ask("/live.html?port=4000%20*"),
            (404, POLICY.trim().to_owned())
        );
        assert_eq!(ask("/"), (200, POLICY.trim().to_owned()));
    }

    #[test]
    fn only_the_servers_of_canvases_are_reached() {
        let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = server.local_addr().unwrap().port();
        let proxy = proxy();
        let plain =
            format!("GET http://127.0.0.1:{port}/a?b HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
        let tunnel = format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\nping");
        for asked in [&plain, &tunnel, "GET http://a.example/ HTTP/1.1\r\n\r\n"] {
            assert!(ask(&proxy, asked).starts_with("HTTP/1.1 403 "), "{asked}");
        }
        let address = format!("http://127.0.0.1:{port}/a?b");
        assert!(!is_own(&Url::parse(&address).unwrap()));
        reach(&address).unwrap();
        assert!(is_own(&Url::parse(&address).unwrap()));

        let hears = std::thread::spawn(move || {
            let read = |most: usize| {
                let (mut stream, _) = server.accept().unwrap();
                let mut said = vec![0; most];
                stream.read_exact(&mut said).unwrap();
                stream.write_all(b"here").unwrap();
                String::from_utf8(said).unwrap()
            };
            let head = format!("GET /a?b HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
            (read(head.len()) == head, read(4))
        });
        assert_eq!(ask(&proxy, &plain), "here");
        assert_eq!(
            ask(&proxy, &tunnel),
            "HTTP/1.1 200 Connection Established\r\n\r\nhere"
        );
        assert_eq!(hears.join().unwrap(), (true, "ping".to_owned()));
        for address in [
            "https://127.0.0.1:1/",
            "http://a.example:1/",
            "http://127.0.0.1/",
            "x",
        ] {
            assert!(reach(address).is_err(), "{address}");
        }
    }
}
