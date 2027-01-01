use servo_agent_plugin_sdk::Question;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::*;

fn endpoint(base_url: &str) -> ProviderEndpoint {
    let mut extra = Map::new();
    extra.insert("region".to_owned(), json!("eu"));
    extra.insert("model".to_owned(), json!("another"));
    ProviderEndpoint::new(SYSTEMONE_API)
        .with_base_url(Some(base_url.to_owned()))
        .with_api_key(Some("sk-test".to_owned()))
        .with_extra_body(extra)
}

fn request() -> DecisionRequest {
    DecisionRequest::new(
        "review",
        "Judge it.",
        "rm -rf /",
        vec![
            Question::new("harm.loses_work", "Does it delete work?"),
            Question::new("asked_for", "Was it asked for?"),
        ],
    )
}

/// Answer one request with `status` and `body`, and hand back what was asked.
async fn serve_once(status: &str, body: Value) -> (String, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address = listener.local_addr().expect("has an address");
    let body = body.to_string();
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{body}",
        body.len()
    );
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accepts");
        let mut request = Vec::new();
        while !request.ends_with(b"}") {
            let mut chunk = [0_u8; 4_096];
            let read = socket.read(&mut chunk).await.expect("reads");
            assert_ne!(read, 0, "the request broke off");
            request.extend_from_slice(&chunk[..read]);
        }
        socket.write_all(response.as_bytes()).await.expect("writes");
        String::from_utf8_lossy(&request).into_owned()
    });
    (format!("http://{address}/v1"), handle)
}

async fn answered(status: &str, body: Value) -> (Result<Probabilities>, String) {
    let (base_url, server) = serve_once(status, body).await;
    let model = SystemOneFactory
        .create(&endpoint(&base_url), "jev-1.16.0")
        .expect("it builds");
    let answer = model.decide(&request(), CancellationToken::new()).await;
    (answer, server.await.expect("served"))
}

#[tokio::test]
async fn every_question_goes_in_one_request_and_gets_its_probability() {
    let (answer, asked) = answered(
        "200 OK",
        json!({
            "answers": {
                "harm_loses_work": { "type": "noul", "noul": 0.93 },
                "asked_for": { "type": "noul", "noul": 0 },
            },
            "usage": {
                "input_tokens": 120,
                "output_tokens": 2,
                "input_tokens_details": { "cached_tokens": 100 },
            },
        }),
    )
    .await;
    let answer = answer.expect("an answer");
    assert_eq!(
        answer.by_question,
        BTreeMap::from([
            ("harm.loses_work".to_owned(), 0.93),
            ("asked_for".to_owned(), 0.0)
        ])
    );
    assert_eq!(answer.usage, Usage::new(120, 2, Some(100), None));

    let (head, body) = asked.split_once("\r\n\r\n").expect("a body");
    let head = head.to_lowercase();
    assert!(head.starts_with("post /v1/systemone http/1.1"), "{head}");
    assert!(head.contains("authorization: bearer sk-test"), "{head}");
    let body: Value = serde_json::from_str(body).expect("json");
    assert_eq!(
        body,
        json!({
            "model": "jev-1.16.0",
            "region": "eu",
            "state": "Judge it.\n\nrm -rf /",
            "questions": {
                "harm_loses_work": { "type": "noul", "instructions": "Does it delete work?" },
                "asked_for": { "type": "noul", "instructions": "Was it asked for?" },
            },
        })
    );
}

#[tokio::test]
async fn an_answer_that_is_missing_refused_or_no_probability_is_an_error() {
    let fine = json!({ "type": "noul", "noul": 0.1 });
    for (harm, says) in [
        (json!(null), "no probability"),
        (json!({ "type": "refusal", "refusal": "no" }), "refused"),
        (json!({ "type": "noul", "noul": 1.2 }), "no probability"),
        (json!({ "type": "noul", "noul": "0.4" }), "no probability"),
    ] {
        let body = json!({ "answers": { "harm_loses_work": harm, "asked_for": fine } });
        let (answer, _) = answered("200 OK", body).await;
        let error = answer.expect_err("not an answer").to_string();
        assert!(error.contains(says), "{error}");
        assert!(error.contains("harm.loses_work"), "{error}");
    }
    let (answer, _) = answered("200 OK", json!([1])).await;
    assert!(matches!(answer, Err(Error::Decode(_))));
}

#[tokio::test]
async fn an_error_status_is_reported_without_the_key() {
    let body = json!({ "error": { "message": "the key sk-test is not known" } });
    let (answer, _) = answered("401 Unauthorized", body).await;
    let error = answer.expect_err("refused");
    assert_eq!(error.status(), Some(401));
    assert!(!error.to_string().contains("sk-test"), "{error}");
}

#[tokio::test]
async fn cancelling_ends_the_wait() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let base_url = format!("http://{}/v1", listener.local_addr().expect("an address"));
    let model = SystemOneFactory
        .create(&endpoint(&base_url), "jev-1.16.0")
        .expect("it builds");
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(model.decide(&request(), cancel).await.is_err());
}

#[test]
fn it_needs_a_base_url_and_its_debug_text_holds_no_secret() {
    let bare = ProviderEndpoint::new(SYSTEMONE_API);
    assert!(SystemOneFactory.create(&bare, "jev-1.16.0").is_err());
    let model = SystemOne {
        base_url: "https://me:hunter2@example.com/v1".to_owned(),
        model: "jev-1.16.0".to_owned(),
        api_key: "sk-test".to_owned(),
        extra_body: Map::new(),
        headers: HeaderMap::new(),
        secrets: EndpointSecrets::default(),
        client: reqwest::Client::new(),
    };
    let shown = format!("{model:?}");
    assert!(
        !shown.contains("hunter2") && !shown.contains("sk-test"),
        "{shown}"
    );
}
