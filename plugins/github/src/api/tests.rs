use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use super::*;

const SOON: Duration = Duration::from_secs(20);

/// A request as a server got it: the first line, the headers in small letters, and the body.
#[derive(Clone, Debug)]
pub(crate) struct Got {
    pub(crate) line: String,
    pub(crate) headers: String,
    pub(crate) body: String,
}

/// A status, headers, and a body.
pub(crate) type Says = (u16, String, String);

pub(crate) fn json_of(body: &str) -> Says {
    (200, String::new(), body.to_owned())
}

/// A web server on this machine that answers as it is told to.
pub(crate) struct Server {
    pub(crate) address: String,
    got: Arc<Mutex<Vec<Got>>>,
}

impl Server {
    pub(crate) async fn start(says: impl Fn(&Got) -> Says + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = format!("http://{}/", listener.local_addr().expect("an address"));
        let got: Arc<Mutex<Vec<Got>>> = Arc::default();
        let (all, says) = (Arc::clone(&got), Arc::new(says));
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (all, says) = (Arc::clone(&all), Arc::clone(&says));
                tokio::spawn(async move { serve(stream, &all, &*says).await });
            }
        });
        Self { address, got }
    }

    pub(crate) fn api(&self) -> Api {
        Api::at(&self.address, &self.address)
    }

    pub(crate) fn got(&self) -> Vec<Got> {
        self.got.lock().expect("a lock").clone()
    }
}

async fn serve(mut stream: TcpStream, all: &Mutex<Vec<Got>>, says: &(dyn Fn(&Got) -> Says + Sync)) {
    let mut read = Vec::new();
    let mut piece = [0; 4096];
    let got = loop {
        let some = stream.read(&mut piece).await.unwrap_or(0);
        if some == 0 {
            return;
        }
        read.extend_from_slice(&piece[..some]);
        let text = String::from_utf8_lossy(&read).into_owned();
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let (line, headers) = head.split_once("\r\n").unwrap_or((head, ""));
        let headers = headers.to_lowercase();
        let length = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .map_or(0, |length| length.trim().parse().expect("a length"));
        if body.len() >= length {
            break Got {
                line: line.to_owned(),
                headers,
                body: body.to_owned(),
            };
        }
    };
    all.lock().expect("a lock").push(got.clone());
    let (status, headers, body) = says(&got);
    let length = body.len();
    let answer = format!(
        "HTTP/1.1 {status} Said\r\ncontent-length: {length}\r\nconnection: close\r\n{headers}\r\n{body}"
    );
    let _ = stream.write_all(answer.as_bytes()).await;
}

fn shop() -> Repository {
    Repository::on_github("you/shop").expect("a repository")
}

#[tokio::test]
async fn a_question_carries_the_token_and_goes_to_the_api() {
    let server = Server::start(|_| json_of(r#"{"data":1}"#)).await;
    let api = server.api();
    let said = api.ask("ghu_a", Asked::Get("repos/you/shop/pulls?state=all"), SOON);
    assert_eq!(said.await.expect("an answer"), br#"{"data":1}"#);
    let variables = json!({"owner": "you"});
    let asked = Asked::Query("query { viewer }", &variables);
    api.ask("ghu_a", asked, SOON).await.expect("an answer");
    let got = server.got();
    assert_eq!(got[0].line, "GET /repos/you/shop/pulls?state=all HTTP/1.1");
    assert!(got[0].headers.contains("authorization: bearer ghu_a"));
    assert_eq!(got[1].line, "POST /graphql HTTP/1.1");
    let body: Value = serde_json::from_str(&got[1].body).expect("JSON");
    assert_eq!(
        body,
        json!({"query": "query { viewer }", "variables": {"owner": "you"}})
    );
}

#[tokio::test]
async fn a_failure_is_told_by_its_kind() {
    let none = String::new;
    let github = || "github.com".to_owned();
    for (says, problem) in [
        ((401, none(), none()), Problem::NotSignedIn(github())),
        ((404, none(), none()), Problem::NoSuch),
        ((403, none(), none()), Problem::NoSuch),
        (
            (403, "x-ratelimit-remaining: 0\r\n".to_owned(), none()),
            Problem::RateLimit,
        ),
        (
            (403, "retry-after: 60\r\n".to_owned(), none()),
            Problem::RateLimit,
        ),
        ((429, none(), none()), Problem::RateLimit),
        ((502, none(), none()), Problem::Status(502)),
    ] {
        let shown = format!("{says:?}");
        let server = Server::start(move |_| says.clone()).await;
        let said = server.api().ask("t", Asked::Get("user"), SOON).await;
        assert_eq!(said, Err(problem), "{shown}");
    }
    let gone = Api::at("http://127.0.0.1:1/", "http://127.0.0.1:1/");
    let said = gone.ask("t", Asked::Get("user"), SOON).await;
    assert_eq!(said, Err(Problem::Unreachable));
}

#[tokio::test]
async fn graphql_says_in_a_good_answer_what_went_wrong() {
    for (kind, problem) in [
        ("NOT_FOUND", Problem::NoSuch),
        ("FORBIDDEN", Problem::NoSuch),
        ("RATE_LIMITED", Problem::RateLimit),
        (
            "RESOURCE_LIMITS_EXCEEDED",
            Problem::Failed("RESOURCE_LIMITS_EXCEEDED".to_owned()),
        ),
        (
            "ghu_1: said somebody",
            Problem::Failed("without a name".to_owned()),
        ),
    ] {
        let says = json!({"data": null, "errors": [{"type": kind}]}).to_string();
        let server = Server::start(move |_| json_of(&says)).await;
        let nothing = json!({});
        let asked = Asked::Query("query { a }", &nothing);
        assert_eq!(server.api().ask("t", asked, SOON).await, Err(problem));
    }
}

/// The log of a job lies on another server, which is not told the token. Nothing else that
/// points to another server is followed.
#[tokio::test]
async fn the_token_goes_to_no_other_server() {
    let other = Server::start(|_| json_of("first line\nlast line")).await;
    let there = format!("location: {}log?signed=1\r\n", other.address);
    let server = Server::start(move |_| (302, there.clone(), String::new())).await;
    let api = server.api();
    let log = api.job_log("ghu_a", &shop(), 5, 9, SOON).await;
    assert_eq!(log.expect("a log"), b"last line");
    let got = other.got();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].line, "GET /log?signed=1 HTTP/1.1");
    assert!(!got[0].headers.contains("authorization"), "{got:?}");

    let said = api.ask("ghu_a", Asked::Get("user"), SOON).await;
    assert_eq!(said, Err(Problem::Status(302)));
    assert_eq!(other.got().len(), 1);
}

/// A picture is asked for small, without the token, and only where GitHub keeps them.
#[tokio::test]
async fn the_picture_of_somebody_comes_from_one_server() {
    let server = Server::start(|_| json_of("a picture")).await;
    let api = server.api();
    let there = format!("{}u/1?s=460&u=ab&v=4", server.address);
    let face = api.face(&there, 9, SOON).await;
    assert_eq!(face.expect("a picture"), b"a picture");
    let got = server.got();
    assert_eq!(got[0].line, "GET /u/1?u=ab&v=4&s=64 HTTP/1.1");
    assert!(!got[0].headers.contains("authorization"), "{got:?}");
    let long = api.face(&there, 8, SOON).await;
    assert_eq!(long, Err(Problem::Unreadable));

    let github = Api::default();
    for other in [
        "http://avatars.githubusercontent.com/u/1",
        "https://avatars.githubusercontent.com.example.com/u/1",
        "https://me@avatars.githubusercontent.com/u/1",
        "https://127.0.0.1/u/1",
        "u/1",
    ] {
        let said = github.face(other, 9, SOON).await;
        assert_eq!(said, Err(Problem::NoSuch), "{other}");
        assert_eq!(github.apart().faces, github.faces);
    }
}

#[tokio::test]
async fn a_repository_that_was_renamed_is_followed() {
    let server = Server::start(|got| match got.line.contains("/old/") {
        true => (301, "location: /new/shop\r\n".to_owned(), String::new()),
        false => json_of("1"),
    });
    let said = server.await.api();
    let said = said.ask("t", Asked::Get("old/shop"), SOON).await;
    assert_eq!(said.expect("an answer"), b"1");
}

#[test]
fn github_itself_is_only_asked_over_tls() {
    let github = Api::default();
    assert_eq!(github.web, "https://github.com/");
    assert_eq!(github.rest, "https://api.github.com/");
}
