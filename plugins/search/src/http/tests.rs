use std::sync::{Arc, Mutex};
use std::time::Instant;

use servo_agent_plugin_sdk::SecretValue;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use super::*;

/// A request as the stand-in for a service got it, with its headers in small letters.
#[derive(Clone, Debug)]
pub(crate) struct Got {
    pub(crate) line: String,
    pub(crate) headers: String,
    pub(crate) body: String,
}

/// A status, further headers, and a body.
pub(crate) type Says = (u16, String, String);

pub(crate) const PAGE: &str =
    r#"{"results":[{"title":"Found","url":"https://a.com/x","content":"it is here"}]}"#;

pub(crate) fn status(status: u16) -> Says {
    (status, String::new(), String::new())
}

pub(crate) fn page() -> Says {
    (200, String::new(), PAGE.to_owned())
}

/// A web server on this computer that answers as it is told to.
pub(crate) struct Stand {
    pub(crate) address: String,
    got: Arc<Mutex<Vec<Got>>>,
}

impl Stand {
    /// `says` gets how many requests came before, and the request.
    pub(crate) async fn start(says: impl Fn(usize, &Got) -> Says + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let address = format!("http://{}", listener.local_addr().expect("an address"));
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

    pub(crate) fn web(&self) -> Web {
        Web {
            stand_in: Some(self.address.clone()),
            ..Web::default()
        }
    }

    pub(crate) fn got(&self) -> Vec<Got> {
        self.got.lock().expect("a lock").clone()
    }
}

async fn serve(
    mut stream: TcpStream,
    all: &Mutex<Vec<Got>>,
    says: &(dyn Fn(usize, &Got) -> Says + Sync),
) {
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
    let before = {
        let mut all = all.lock().expect("a lock");
        all.push(got.clone());
        all.len() - 1
    };
    let (status, headers, body) = says(before, &got);
    let length = body.len();
    let answer = format!(
        "HTTP/1.1 {status} Said\r\ncontent-length: {length}\r\nconnection: close\r\n{headers}\r\n{body}"
    );
    let _ = stream.write_all(answer.as_bytes()).await;
}

fn query() -> Query {
    Query::read(&["rust async".to_owned()]).expect("a query")
}

fn tavily() -> Access {
    Access::Key(Service::Tavily, SecretValue::new("the-key"))
}

#[tokio::test]
async fn a_search_is_one_request_with_the_key_in_its_header() {
    let stand = Stand::start(|_, _| page()).await;
    let found = stand.web().search(&tavily(), &query()).await;
    assert_eq!(found.expect("results")[0].title, "Found");
    let [got] = stand.got().try_into().expect("one request");
    let Got {
        line,
        headers,
        body,
    } = got;
    assert_eq!(line, "POST /search HTTP/1.1");
    assert!(headers.contains("authorization: bearer the-key"));
    assert!(headers.contains(&format!("user-agent: {AGENT}")));
    assert!(headers.contains("content-type: application/json"));
    assert!(!body.contains("the-key"));
}

#[tokio::test]
async fn a_server_of_ones_own_is_asked_at_its_address() {
    let stand = Stand::start(|_, _| page()).await;
    let access = Access::Server(format!("{}/searx", stand.address));
    let found = Web::default().search(&access, &query()).await;
    assert_eq!(found.expect("results").len(), 1);
    assert_eq!(
        stand.got()[0].line,
        "GET /searx/search?format=json&q=rust+async HTTP/1.1"
    );
}

#[tokio::test]
async fn each_status_is_told_apart() {
    let no = |why: &str| Failure::NoAnswer(why.to_owned());
    let cases = [
        (Service::Tavily, 401, Failure::Key),
        (Service::Tavily, 403, Failure::Key),
        (Service::Tavily, 429, Failure::Limit),
        (Service::Tavily, 432, Failure::Limit),
        (Service::Tavily, 433, Failure::Limit),
        (Service::Exa, 402, Failure::Limit),
        (Service::Firecrawl, 402, Failure::Limit),
        (Service::Tavily, 402, no("it answered with HTTP 402")),
        (Service::Exa, 500, no("it answered with HTTP 500")),
        (Service::Searxng, 403, Failure::NoJson),
        (Service::Searxng, 401, no("it answered with HTTP 401")),
        (Service::Exa, 200, no("its reply could not be read")),
    ];
    for (service, code, expected) in cases {
        let stand = Stand::start(move |_, _| status(code)).await;
        let access = match service {
            Service::Searxng => Access::Server(stand.address.clone()),
            _ => Access::Key(service, SecretValue::new("k")),
        };
        let failure = stand.web().search(&access, &query()).await;
        assert_eq!(failure, Err(expected), "{service:?} {code}");
        assert_eq!(stand.got().len(), 1);
    }
}

#[tokio::test]
async fn a_short_wait_is_waited_for_once() {
    let wait = |seconds: u64| (429, format!("retry-after: {seconds}\r\n"), String::new());
    let stand = Stand::start(move |before, _| if before == 0 { wait(1) } else { page() }).await;
    let started = Instant::now();
    let found = stand.web().search(&tavily(), &query()).await;
    assert_eq!(found.expect("results").len(), 1);
    assert!(started.elapsed() >= Duration::from_secs(1));

    let again = Stand::start(move |_, _| wait(0)).await;
    let failure = again.web().search(&tavily(), &query()).await;
    assert_eq!((failure, again.got().len()), (Err(Failure::Limit), 2));

    let long = Stand::start(move |_, _| wait(11)).await;
    let failure = long.web().search(&tavily(), &query()).await;
    assert_eq!((failure, long.got().len()), (Err(Failure::Limit), 1));
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let other = Stand::start(|_, _| page()).await;
    let to = format!("location: {}/search\r\n", other.address);
    let stand = Stand::start(move |_, _| (307, to.clone(), String::new())).await;
    let failure = stand.web().search(&tavily(), &query()).await;
    let expected = Failure::NoAnswer("it answered with HTTP 307".to_owned());
    assert_eq!(failure, Err(expected));
    assert_eq!(other.got().len(), 0, "the key goes nowhere else");
}

#[tokio::test]
async fn a_reply_that_is_too_long_and_a_dead_address_say_so() {
    let stand = Stand::start(|_, _| (200, String::new(), "a".repeat(REPLY_MAX + 1))).await;
    let failure = stand.web().search(&tavily(), &query()).await;
    let expected = Failure::NoAnswer("its reply is too long".to_owned());
    assert_eq!(failure, Err(expected));

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    drop(listener);
    let failure = Web::default()
        .search(&Access::Server(address), &query())
        .await;
    let expected = Failure::NoAnswer("it could not be reached".to_owned());
    assert_eq!(failure, Err(expected));
}

#[tokio::test(start_paused = true)]
async fn a_service_that_never_answers_is_given_up_on() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let address = format!("http://{}", listener.local_addr().expect("an address"));
    let failure = Web::default()
        .search(&Access::Server(address), &query())
        .await;
    let expected = Failure::NoAnswer("it did not answer within 20 seconds".to_owned());
    assert_eq!(failure, Err(expected));
}

#[tokio::test]
async fn a_service_with_a_key_is_only_asked_over_https() {
    let web = Web::default();
    for service in [Service::Tavily, Service::Firecrawl, Service::Exa] {
        assert!(service.address().starts_with("https://"));
    }
    for service in [Service::Exa, Service::Trial] {
        let client = web.client(service, "https://a.com").expect("a client");
        assert!(client.get("http://127.0.0.1:9/").send().await.is_err());
    }
}
