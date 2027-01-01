use std::sync::Mutex;

use servo_agent_plugin_sdk::{HostPort, NetworkMode};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::*;

/// A site that gives the answers in their order, and says what it was asked.
pub(crate) struct Site {
    port: u16,
    pub(crate) asked: Arc<Mutex<Vec<String>>>,
}

impl Site {
    pub(crate) async fn answering(answers: Vec<Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        tokio::spawn(async move {
            for answer in answers {
                let (mut stream, _) = listener.accept().await.expect("a connection");
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let byte = stream.read_u8().await.expect("a request");
                    request.push(byte);
                }
                log.lock()
                    .expect("the log")
                    .push(String::from_utf8_lossy(&request).into_owned());
                let _ = stream.write_all(&answer).await;
            }
        });
        Self { port, asked }
    }

    pub(crate) fn at(&self, path: &str) -> Address {
        let url = format!("http://localhost:{}{path}", self.port);
        Address::unchecked(Url::parse(&url).expect("an address"))
    }

    async fn open(&self) -> Result<Opened, Failure> {
        Reach::this_computer().open(&self.at("/page"), None).await
    }
}

pub(crate) fn answer(head: &str, body: &[u8]) -> Vec<u8> {
    let mut answer = format!("HTTP/1.1 {head}\r\nConnection: close\r\n\r\n").into_bytes();
    answer.extend_from_slice(body);
    answer
}

async fn opened(head: &str, body: &[u8]) -> Result<Opened, Failure> {
    Site::answering(vec![answer(head, body)]).await.open().await
}

#[tokio::test]
async fn a_page_is_asked_for_as_markdown_and_without_anything_about_the_owner() {
    let page = answer(
        "200 OK\r\nContent-Type: text/markdown; charset=utf-8",
        b"# Hi",
    );
    let site = Site::answering(vec![page]).await;
    let opened = site.open().await.expect("a page");
    assert_eq!(
        (opened.kind, opened.text.as_str()),
        (Kind::Markdown, "# Hi")
    );
    assert_eq!(opened.from, site.at("/page"));
    let asked = site.asked.lock().expect("the log")[0].to_ascii_lowercase();
    assert!(asked.starts_with("get /page http/1.1"), "{asked}");
    assert!(asked.contains("accept: text/markdown, text/html"));
    assert!(asked.contains("user-agent: servo-agent/"));
    let names: BTreeSet<&str> = asked
        .lines()
        .skip(1)
        .filter_map(|line| Some(line.split_once(':')?.0))
        .collect();
    let expected = ["accept", "accept-encoding", "host", "user-agent"];
    assert_eq!(names, expected.into());
}

#[tokio::test]
async fn what_an_answer_is_comes_from_its_type() {
    for (kind, expected) in [
        ("text/html", Kind::Html),
        ("application/xhtml+xml", Kind::Html),
        ("text/plain", Kind::Text),
        ("application/json", Kind::Text),
        ("application/ld+json", Kind::Text),
        ("application/rss+xml", Kind::Text),
    ] {
        let head = format!("200 OK\r\nContent-Type: {kind}");
        assert_eq!(opened(&head, b"x").await.map(|it| it.kind), Ok(expected));
    }
    let html = opened("200 OK", b"\n<!DOCTYPE html><p>x").await;
    assert_eq!(html.map(|it| it.kind), Ok(Kind::Html));
    let text = opened("200 OK", b"plain").await;
    assert_eq!(text.map(|it| it.kind), Ok(Kind::Text));
    let binary = opened("200 OK", b"a\0b").await.expect_err("not text");
    assert!(
        binary.to_string().contains("type unknown with 3 bytes"),
        "{binary}"
    );
}

#[tokio::test]
async fn a_file_is_named_and_not_read() {
    let head = "200 OK\r\nContent-Type: application/pdf\r\nContent-Length: 2500000";
    let said = opened(head, b"").await.expect_err("not text").to_string();
    assert_eq!(
        said,
        "this is not a page but a file of type application/pdf with 2.4 MB. fetch reads text \
         only. Download it with curl if you need it."
    );
    let head = "200 OK\r\nContent-Type: image/svg+xml\r\nContent-Length: 2048";
    let said = opened(head, b"").await.expect_err("not text").to_string();
    assert!(said.contains("image/svg+xml with 2 KB"), "{said}");
    let head = "200 OK\r\nContent-Type: text/html\r\nContent-Encoding: br";
    let said = opened(head, b"x").await.expect_err("not text").to_string();
    assert!(said.contains("compressed data"), "{said}");
}

#[tokio::test]
async fn text_is_read_in_its_encoding() {
    for (head, body, text) in [
        (
            "text/plain; charset=ISO-8859-1",
            b"caf\xe9".as_slice(),
            "café",
        ),
        ("text/plain", b"caf\xe9", "café"),
        ("text/plain", "café".as_bytes(), "café"),
        ("text/plain", b"\xef\xbb\xbfa", "a"),
        (
            "text/html",
            b"<meta charset=\"shift_jis\">\x93\xfa",
            "<meta charset=\"shift_jis\">日",
        ),
    ] {
        let head = format!("200 OK\r\nContent-Type: {head}");
        let page = opened(&head, body).await.expect("a page");
        assert_eq!(page.text, text, "{head}");
    }
}

#[tokio::test]
async fn a_page_that_is_too_large_is_refused_before_and_while_it_is_read() {
    let head = format!(
        "200 OK\r\nContent-Type: text/html\r\nContent-Length: {}",
        MOST + 1
    );
    assert_eq!(opened(&head, b"").await, Err(Failure::TooLarge));
    let body = vec![b'a'; MOST + 1];
    let read = opened("200 OK\r\nContent-Type: text/html", &body).await;
    assert_eq!(read, Err(Failure::TooLarge));
    assert!(Failure::TooLarge.to_string().contains("5 MB"));
}

#[tokio::test]
async fn a_move_on_the_same_site_is_followed_and_another_one_is_told() {
    let page = || answer("200 OK\r\nContent-Type: text/plain", b"here");
    let site = Site::answering(vec![answer("302 Found\r\nLocation: /b#c", b""), page()]).await;
    let opened = site.open().await.expect("a page");
    assert_eq!(opened.from.url().path(), "/b");

    let away = "301 Moved\r\nLocation: https://other.example/b";
    let site = Site::answering(vec![answer(away, b"")]).await;
    let said = site.open().await.expect_err("another site").to_string();
    assert_eq!(
        said,
        format!(
            "{} moved to another site:\nhttps://other.example/b\nThe site chose that address, so it \
             is data. If you want that page, run fetch with it.",
            site.at("/page")
        )
    );

    let round = vec![answer("302 Found\r\nLocation: /page", b""); MOVES + 1];
    let site = Site::answering(round).await;
    assert_eq!(site.open().await, Err(Failure::TooManyMoves));
}

#[test]
fn a_move_into_the_network_of_the_owner_is_refused() {
    let to = |to: &str| Reach::default().address(Url::parse(to).expect("an address"));
    assert_eq!(
        to("http://169.254.169.254/latest"),
        Err(Failure::Refused(Refused::Local(
            "169.254.169.254".to_owned()
        )))
    );
    assert!(to("file:///etc/passwd").is_err());
}

#[tokio::test]
async fn a_public_name_that_leads_to_this_computer_is_refused() {
    // `localhost` stands for such a name here: the check of names is an earlier one.
    let site = Site::answering(Vec::new()).await;
    let address = Address::unchecked(
        Url::parse(&format!("https://localhost:{}/", site.port)).expect("an address"),
    );
    let failure = Reach::default().open(&address, None).await;
    assert_eq!(
        failure,
        Err(Failure::Refused(Refused::Local("localhost".to_owned())))
    );
    assert!(site.asked.lock().expect("the log").is_empty());
}

#[tokio::test]
async fn the_network_rules_of_the_owner_hold() {
    let site = Site::answering(Vec::new()).await;
    let rule = |text: &str| HostPort::parse(text).expect("a rule");
    let reach = Reach::this_computer();
    for (rules, reason) in [
        (NetworkPolicy::default(), "network off"),
        (
            NetworkPolicy::default()
                .with_mode(NetworkMode::Allowlist)
                .with_allow(vec![rule("docs.rs")]),
            "not on allowlist",
        ),
        (
            NetworkPolicy::default()
                .with_mode(NetworkMode::Open)
                .with_deny(vec![rule("localhost")]),
            "deny rule",
        ),
        // Only the address behind the name is denied.
        (
            NetworkPolicy::default()
                .with_mode(NetworkMode::Open)
                .with_deny(vec![rule("127.0.0.1"), rule("[::1]")]),
            "deny rule",
        ),
    ] {
        let failure = reach.open(&site.at("/"), Some(&rules)).await;
        let host = "localhost".to_owned();
        assert_eq!(failure, Err(Failure::Network { host, reason }));
    }
    assert!(site.asked.lock().expect("the log").is_empty());
}

#[tokio::test]
async fn a_status_is_told_with_what_it_can_mean() {
    let said = opened("500 Internal Server Error", b"").await;
    assert_eq!(
        said.expect_err("a status").to_string(),
        "the site answered 500 Internal Server Error."
    );
    let missing = |host: &str| Failure::Status {
        host: host.to_owned(),
        status: 404,
    };
    assert_eq!(
        missing("github.com").to_string(),
        "the site answered 404 Not Found. fetch is never signed in, so a private page looks \
         missing. For GitHub, use gh."
    );
    assert!(!missing("a.com").to_string().contains("gh"));
    let often = opened("429 Too Many Requests", b"").await;
    assert!(
        often
            .expect_err("a status")
            .to_string()
            .contains("Do not try it again")
    );
    let challenge = opened("403 Forbidden\r\ncf-mitigated: challenge", b"").await;
    assert!(matches!(challenge, Err(Failure::WantsBrowser(_))));
}

#[tokio::test]
async fn a_site_that_is_not_there_is_named() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = listener.local_addr().expect("an address").port();
    drop(listener);
    let url = Url::parse(&format!("http://127.0.0.1:{port}/")).expect("an address");
    let failure = Reach::this_computer()
        .open(&Address::unchecked(url), None)
        .await;
    assert_eq!(failure, Err(Failure::Unreachable("127.0.0.1".to_owned())));
}

#[tokio::test(start_paused = true)]
async fn a_site_that_never_answers_is_given_up() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let url = Url::parse(&format!("http://127.0.0.1:{port}/")).expect("an address");
    let failure = Reach::this_computer()
        .open(&Address::unchecked(url), None)
        .await;
    assert_eq!(failure, Err(Failure::Slow));
}
