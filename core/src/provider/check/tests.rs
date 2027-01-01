use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::*;
use crate::config::KeySource;
use crate::provider::ChatCompletionsFactory;

/// A server that answers one request, as many times as `replies` has answers.
async fn serve(replies: Vec<(u16, Value)>) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address = listener.local_addr().expect("has an address");
    let handle = tokio::spawn(async move {
        let mut asked = Vec::new();
        for (status, body) in replies {
            let (mut socket, _) = listener.accept().await.expect("accepts");
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut chunk = [0_u8; 4_096];
                let read = socket.read(&mut chunk).await.expect("reads");
                assert_ne!(read, 0, "the request broke off");
                request.extend_from_slice(&chunk[..read]);
            }
            let body = body.to_string();
            let head = format!(
                "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = socket.write_all((head + &body).as_bytes()).await;
            asked.push(String::from_utf8_lossy(&request).to_lowercase());
        }
        asked
    });
    (format!("http://{address}/v1"), handle)
}

fn factories() -> BTreeMap<String, Arc<dyn ProviderFactory>> {
    let factory: Arc<dyn ProviderFactory> = Arc::new(ChatCompletionsFactory);
    BTreeMap::from([(factory.api().to_owned(), factory)])
}

fn endpoint(base_url: &str, key: KeySource) -> Endpoint {
    Endpoint {
        api: "chat_completions".to_owned(),
        base_url: base_url.to_owned(),
        key,
        extra_body: serde_json::Map::new(),
        headers: BTreeMap::new(),
    }
}

#[tokio::test]
async fn a_list_that_needs_the_key_is_the_check() {
    let list = json!({"data": [{"id": "one"}, {"id": "two"}]});
    let (url, server) = serve(vec![(200, list)]).await;
    let endpoint = endpoint(&url, KeySource::Env("K".to_owned()));
    let check = check_provider(&factories(), &endpoint, &SecretValue::new("sk-mine"))
        .await
        .expect("answers");
    assert_eq!(check.key, KeyVerdict::Accepted);
    assert_eq!(check.listing.models().map(<[_]>::len), Some(2));
    let asked = server.await.expect("served");
    assert!(
        asked[0].contains("authorization: bearer sk-mine"),
        "{asked:?}"
    );
}

#[tokio::test]
async fn a_decision_models_provider_is_checked_by_its_list() {
    let list = json!({"models": [
        {"name": "jev-1.16.0", "description": "x", "release_date": "2026-12-16"},
        {"id": "other", "name": "Other"},
    ]});
    let (url, server) = serve(vec![(200, list)]).await;
    let mut endpoint = endpoint(&url, KeySource::Env("K".to_owned()));
    endpoint.api = "systemone".to_owned();
    let check = check_provider(&factories(), &endpoint, &SecretValue::new("sk-mine"))
        .await
        .expect("answers");
    assert_eq!(check.key, KeyVerdict::Accepted);
    let models = check.listing.models().expect("a list");
    let ids: Vec<&str> = models.iter().map(|model| &*model.id).collect();
    assert_eq!(ids, ["jev-1.16.0", "other"]);
    let asked = server.await.expect("served");
    assert!(asked[0].starts_with("get /v1/models "), "{asked:?}");
    assert!(
        asked[0].contains("authorization: bearer sk-mine"),
        "{asked:?}"
    );

    let (url, _server) = serve(vec![(401, json!({"detail": "no"}))]).await;
    endpoint.base_url = url;
    let error = check_provider(&factories(), &endpoint, &SecretValue::new("sk-mine"))
        .await
        .expect_err("refused");
    let kind = error.error_kind().expect("a kind");
    assert_eq!(
        kind.as_str(),
        servo_agent_plugin_sdk::ErrorKind::INVALID_KEY
    );

    let lister = lister(&factories(), "systemone").expect("asks for models");
    assert_eq!(lister.api(), "systemone");
    let keyed = wire_endpoint(&endpoint, &SecretValue::new("k"), "c");
    assert!(lister.create(&keyed, "jev-1.16.0").is_err());
}

#[tokio::test]
async fn a_refused_key_is_told_apart_and_never_repeated() {
    let refusal = json!({"error": {"message": "bad key sk-mine", "code": "invalid_api_key"}});
    let (url, _server) = serve(vec![(401, refusal)]).await;
    let endpoint = endpoint(&url, KeySource::Env("K".to_owned()));
    let error = check_provider(&factories(), &endpoint, &SecretValue::new("sk-mine"))
        .await
        .expect_err("refused");
    assert_eq!(
        error.error_kind().map(|kind| kind.as_str().to_owned()),
        Some(servo_agent_plugin_sdk::ErrorKind::INVALID_KEY.to_owned())
    );
    assert!(!error.to_string().contains("sk-mine"), "{error}");
}

#[tokio::test]
async fn an_endpoint_without_a_list_checks_no_key_and_a_local_one_needs_none() {
    let (url, _server) = serve(vec![(404, json!({}))]).await;
    let hosted = endpoint(&url, KeySource::Env("K".to_owned()));
    let check = check_provider(&factories(), &hosted, &SecretValue::new("k")).await;
    assert_eq!(check.expect("answers").key, KeyVerdict::NotChecked);

    let (url, server) = serve(vec![(200, json!({"data": []}))]).await;
    let local = endpoint(&url, KeySource::Unneeded);
    let check = check_provider(&factories(), &local, &SecretValue::new("")).await;
    assert_eq!(check.expect("answers").key, KeyVerdict::Unneeded);
    let asked = server.await.expect("served");
    assert!(!asked[0].contains("authorization"), "{asked:?}");
}

#[tokio::test]
async fn a_gateway_is_asked_about_the_key_and_its_credit() {
    let ask = |status: u16, body: Value| async move {
        let (url, server) = serve(vec![(status, body)]).await;
        let endpoint = endpoint(&url, KeySource::Env("K".to_owned()));
        let keyed = wire_endpoint(&endpoint, &SecretValue::new("sk-mine"), "servo");
        let answer = ask_about_key(&format!("{url}/key"), &keyed).await;
        let asked = server.await.expect("served");
        assert!(asked[0].starts_with("get /v1/key "), "{asked:?}");
        assert!(asked[0].contains("bearer sk-mine"), "{asked:?}");
        answer
    };
    let unlimited = ask(200, json!({"data": {"limit_remaining": null}})).await;
    assert_eq!(unlimited.expect("answers"), KeyVerdict::Accepted);
    let spent = ask(200, json!({"data": {"limit_remaining": 0}})).await;
    assert_eq!(spent.expect("answers"), KeyVerdict::NoCredit);
    let refused = ask(401, json!({"error": {"message": "no"}})).await;
    assert!(refused.is_err());
}

#[test]
fn only_gateways_with_a_free_question_are_asked_one() {
    assert_eq!(
        key_question("https://openrouter.ai/api/v1").as_deref(),
        Some("https://openrouter.ai/api/v1/key")
    );
    assert_eq!(
        key_question("https://ai-gateway.vercel.sh/v1").as_deref(),
        Some("https://ai-gateway.vercel.sh/v1/credits")
    );
    assert_eq!(
        key_question("https://opencode.ai/inference/openai/v1"),
        None
    );
    assert!(model_list_is_public(
        "https://opencode.ai/inference/openai/v1"
    ));
    assert_eq!(verdict(&json!({"balance": "0.00"})), KeyVerdict::NoCredit);
    assert_eq!(verdict(&json!({"balance": "4.20"})), KeyVerdict::Accepted);
}

#[tokio::test]
async fn an_api_nothing_implements_asks_nobody() {
    let mut endpoint = endpoint("http://127.0.0.1:1/v1", KeySource::Unneeded);
    endpoint.api = "smoke_signals".to_owned();
    let error = check_provider(&factories(), &endpoint, &SecretValue::new(""))
        .await
        .expect_err("refused");
    assert!(error.to_string().contains("chat_completions"), "{error}");
}

#[tokio::test]
async fn a_local_server_is_found_only_when_it_lists_models() {
    let (url, _server) = serve(vec![(200, json!({"data": [{"id": "qwen"}]}))]).await;
    let models = local_models(&url).await.expect("runs");
    assert_eq!(models[0].id, "qwen");
    assert!(local_models("http://127.0.0.1:1/v1").await.is_none());
}
