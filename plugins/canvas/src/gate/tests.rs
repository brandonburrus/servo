use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;

/// A server that gives each connection one of `answers`, and what it was asked.
async fn server(answers: &'static [&'static str]) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let site = listener.local_addr().unwrap().to_string();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&asked);
    tokio::spawn(async move {
        for answer in answers {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let lines = head(&mut stream).await.unwrap().unwrap();
            let lines = lines.iter().map(|it| String::from_utf8_lossy(it));
            locked(&heard).push(lines.collect::<Vec<_>>().join("\n"));
            stream.write_all(answer.as_bytes()).await.unwrap();
            if answer.starts_with("HTTP/1.1 101") {
                let mut said = [0; 4];
                stream.read_exact(&mut said).await.unwrap();
                stream.write_all(&said).await.unwrap();
            }
        }
    });
    (site, asked)
}

async fn gate(site: &str, path: &str) -> Gate {
    let place = Place::of(&format!("http://{site}{path}")).unwrap();
    Gate::to(place).await.unwrap()
}

/// All that `gate` answers to a request with `headers`, which has its name when it says none.
async fn ask(gate: &Gate, first: &str, headers: &str) -> String {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, gate.port))
        .await
        .unwrap();
    let host = match headers.contains("Host:") {
        true => String::new(),
        false => format!("Host: {}\r\n", own(gate.port)),
    };
    let headers = headers.replace("OWN", &format!("http://{}", own(gate.port)));
    let all = format!("{first} HTTP/1.1\r\n{host}{headers}\r\n");
    stream.write_all(all.as_bytes()).await.unwrap();
    let mut said = String::new();
    stream.read_to_string(&mut said).await.unwrap();
    said
}

#[test]
fn only_a_server_on_this_computer_has_a_page() {
    for (address, path) in [
        ("http://127.0.0.1:4000", "/"),
        ("http://localhost:4000?team=web", "/?team=web"),
        ("http://[::1]:4000/a?b#c", "/a?b#c"),
    ] {
        assert_eq!(Place::of(address).unwrap().path, path);
    }
    for (address, why) in [
        ("https://127.0.0.1:4000/", "http://"),
        ("http://example.com:4000/", "not on this computer"),
        ("http://127.0.0.1.example.com:80/", "not on this computer"),
        ("http://192.168.1.2:4000/", "not on this computer"),
        ("http://127.0.0.1/", "no port"),
        ("http://a@127.0.0.1:4000/", "no port"),
        ("http://127.0.0.1:4000/a\r\nb", "characters"),
        ("board.html", "http://"),
    ] {
        let refused = Place::of(address).unwrap_err();
        assert!(refused.message().contains(why), "{address}: {refused}");
    }
}

#[tokio::test]
async fn a_page_comes_with_servo_s_script_and_a_policy() {
    let (site, asked) = server(&[
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: 4\r\n\
         X-Frame-Options: DENY\r\nSet-Cookie: a=b\r\n\
         Content-Security-Policy: script-src 'nonce-ab1='; frame-ancestors 'none'\r\n\r\n<p>a",
    ])
    .await;
    let gate = gate(&site, "/a?b=c#d").await;
    assert_eq!(
        gate.address(),
        format!("http://127.0.0.1:{}/a?b=c#d", gate.port)
    );
    let headers =
        "Origin: OWN\r\nReferer: OWN/x\r\nCookie: a=b\r\nAccept-Encoding: gzip\r\nAccept: */*\r\n";
    let said = ask(&gate, "GET /a?b=c", headers).await;
    let body = format!("{}<p>a", opening(" nonce=\"ab1=\""));
    assert!(said.ends_with(&format!("\r\n\r\n{body}")), "{said}");
    assert!(said.contains(&format!("\r\nContent-Length: {}\r\n", body.len())));
    assert!(said.contains("\r\nContent-Security-Policy: script-src 'nonce-ab1='\r\n"));
    assert!(said.contains(&format!(
        "connect-src 'self' data: blob: ws://{};",
        own(gate.port)
    )));
    for gone in ["X-Frame", "Cookie", "frame-ancestors"] {
        assert!(!said.contains(gone), "{said}");
    }
    assert_eq!(
        locked(&asked)[0],
        format!(
            "GET /a?b=c HTTP/1.1\nHost: {site}\nOrigin: http://{site}\nReferer: http://{site}/x\n\
             Accept: */*\nConnection: close"
        )
    );
}

#[tokio::test]
async fn what_comes_in_parts_goes_on_in_parts() {
    let (site, _) = server(&[
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n0\r\n\r\n",
        "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: 1\n\n",
        "HTTP/1.1 302 Found\r\nLocation: http://SITE/next\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 9\r\n\r\n",
    ])
    .await;
    let gate = gate(&site, "/").await;
    let said = ask(&gate, "GET /", "").await;
    let opening = opening("");
    let parts = format!(
        "\r\n\r\n{:x}\r\n{opening}\r\n1\r\na\r\n0\r\n\r\n",
        opening.len()
    );
    assert!(said.ends_with(&parts), "{said}");
    let said = ask(&gate, "POST /events", "Origin: OWN\r\n").await;
    assert!(said.starts_with("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\n"));
    assert!(said.ends_with("\r\n\r\ndata: 1\n\n"), "{said}");
    // One to another server is left as it is, and the app does not go there.
    let said = ask(&gate, "GET /old", "").await;
    assert!(
        said.contains("\r\nLocation: http://SITE/next\r\n"),
        "{said}"
    );
    let said = ask(&gate, "HEAD /", "").await;
    assert!(said.contains("\r\nContent-Length: 9\r\n"), "{said}");
}

#[test]
fn a_way_to_another_page_of_it_stays_here() {
    let place = Place::of("http://localhost:4000/").unwrap();
    let lines = |to: &str| {
        let all = ["HTTP/1.1 302 Found".to_owned(), format!("Location: {to}")];
        all.map(String::into_bytes)
    };
    let asked = Asked {
        method: "GET",
        path: "/",
        headers: &[],
    };
    for (to, path) in [
        ("http://localhost:4000/a", "/a"),
        ("http://localhost:4000", "/"),
        ("/b", "/b"),
    ] {
        let said = Answer::read(&lines(to)).passed_on(&asked, 9, &place);
        let said = String::from_utf8(said).unwrap();
        assert!(
            said.contains(&format!("\r\nLocation: {path}\r\n")),
            "{said}"
        );
    }
}

#[tokio::test]
async fn a_socket_goes_through_in_both_directions() {
    let (site, asked) = server(&[
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
    ])
    .await;
    let gate = gate(&site, "/").await;
    let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, gate.port)).await;
    let mut stream = BufReader::new(stream.unwrap());
    let own = own(gate.port);
    let all = format!(
        "GET /live HTTP/1.1\r\nHost: {own}\r\nOrigin: http://{own}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n"
    );
    stream.write_all(all.as_bytes()).await.unwrap();
    let lines = head(&mut stream).await.unwrap().unwrap();
    assert!(lines[0].starts_with(b"HTTP/1.1 101"));
    stream.write_all(b"ping").await.unwrap();
    let mut said = String::new();
    stream.read_to_string(&mut said).await.unwrap();
    assert_eq!(said, "ping");
    let asked = locked(&asked)[0].clone();
    assert!(
        asked.ends_with("Upgrade: websocket\nConnection: Upgrade"),
        "{asked}"
    );
    assert!(asked.contains(&format!("\nOrigin: http://{site}\n")));
}

#[tokio::test]
async fn nobody_else_gets_through() {
    let (site, asked) = server(&[]).await;
    let gate = gate(&site, "/").await;
    for (first, headers) in [
        ("GET /", "Host: board.example:80\r\n"),
        ("GET /", "Host: localhost:1\r\n"),
        ("POST /merge", "Origin: https://a.example\r\n"),
        ("POST /merge", "Origin: null\r\n"),
        (
            "GET /",
            "Sec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: no-cors\r\n",
        ),
        (
            "GET /",
            "Sec-Fetch-Site: same-site\r\nSec-Fetch-Mode: cors\r\n",
        ),
    ] {
        let said = ask(&gate, first, headers).await;
        assert!(said.starts_with("HTTP/1.1 403 "), "{headers}: {said}");
    }
    let said = ask(&gate, "GET http://a.example/", "").await;
    assert!(said.starts_with("HTTP/1.1 400 "), "{said}");
    assert!(locked(&asked).is_empty());
}

#[tokio::test]
async fn a_gate_leads_to_what_is_there_now_and_goes_with_its_canvas() {
    let gone = Place::of("http://127.0.0.1:1/").unwrap();
    let gate = Gate::to(gone).await.unwrap();
    let said = ask(
        &gate,
        "GET /",
        "Sec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: navigate\r\n",
    )
    .await;
    assert!(said.contains("does not answer"), "{said}");
    let script = ask(&gate, "GET /.servo/canvas.js", "").await;
    assert!(script.ends_with(SCRIPT), "{script}");

    let (site, _) = server(&["HTTP/1.1 200 OK\r\n\r\nhere"]).await;
    gate.leads_to(Place::of(&format!("http://{site}/b")).unwrap());
    assert!(gate.address().ends_with("/b"));
    assert!(ask(&gate, "GET /b", "").await.ends_with("here"));

    let port = gate.port;
    drop(gate);
    let is_gone = async {
        while TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .is_ok()
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    timeout(WITHIN, is_gone).await.expect("nobody listens");
}
