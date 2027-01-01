use serde_json::json;
use servo_agent_plugin_sdk::{ErrorKind, ProviderFactory};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::*;
use crate::provider::{
    ChatCompletionsFactory, GenerateContentFactory, InteractionsFactory, MessagesFactory,
    ResponsesFactory,
};

/// Answer one request with each of `replies` in turn, and hand back what was asked.
async fn serve(replies: Vec<(&str, String)>) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address = listener.local_addr().expect("has an address");
    let replies: Vec<_> = replies
        .into_iter()
        .map(|(status, body)| {
            format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
        })
        .collect();
    let handle = tokio::spawn(async move {
        let mut asked = Vec::new();
        for reply in replies {
            let (mut socket, _) = listener.accept().await.expect("accepts");
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut chunk = [0_u8; 4_096];
                let read = socket.read(&mut chunk).await.expect("reads");
                assert_ne!(read, 0, "the request broke off");
                request.extend_from_slice(&chunk[..read]);
            }
            // A client that has read enough hangs up on the rest.
            let _ = socket.write_all(reply.as_bytes()).await;
            asked.push(String::from_utf8_lossy(&request).to_lowercase());
        }
        asked
    });
    (format!("http://{address}/v1"), handle)
}

fn endpoint(base_url: &str) -> ProviderEndpoint {
    ProviderEndpoint::new("any")
        .with_base_url(Some(base_url.to_owned()))
        .with_api_key(Some("sk-test-key".to_owned()))
        .with_headers([("x-team".to_owned(), "blue-team".to_owned())].into())
}

async fn ask(
    factory: &dyn ProviderFactory,
    replies: Vec<(&str, String)>,
) -> (Result<Option<Vec<ListedModel>>>, Vec<String>) {
    ask_as(factory, ModelListFormat::Api, replies).await
}

async fn ask_as(
    factory: &dyn ProviderFactory,
    format: ModelListFormat,
    replies: Vec<(&str, String)>,
) -> (Result<Option<Vec<ListedModel>>>, Vec<String>) {
    let (base_url, server) = serve(replies).await;
    let listed = factory.list_models(&endpoint(&base_url), format).await;
    (listed, server.await.expect("served"))
}

fn efforts(names: &[&str]) -> Option<Vec<ReasoningEffort>> {
    Some(levels(names.iter().copied()))
}

#[tokio::test]
async fn the_openai_apis_list_ids_and_nothing_else() {
    let body = json!({"object": "list", "data": [
        {"id": "gpt-6.2-sol", "object": "model", "owned_by": "openai", "type": "chat"},
        {"object": "model"},
        {"id": 7},
    ]});
    for factory in [
        &ChatCompletionsFactory as &dyn ProviderFactory,
        &ResponsesFactory,
    ] {
        let (listed, asked) = ask(factory, vec![("200 OK", body.to_string())]).await;
        assert_eq!(
            listed.expect("lists"),
            Some(vec![ListedModel::new("gpt-6.2-sol")])
        );
        assert!(asked[0].starts_with("get /v1/models http/1.1"), "{asked:?}");
        assert!(asked[0].contains("authorization: bearer sk-test-key"));
        assert!(asked[0].contains("x-team: blue-team"));
    }
    let judge = json!([{"id": "judge-1", "type": "decision"}]).to_string();
    let (listed, _) = ask(&ChatCompletionsFactory, vec![("200 OK", judge)]).await;
    assert_eq!(
        listed.expect("lists"),
        Some(vec![ListedModel::new("judge-1").with_decides(true)])
    );
    let bare = json!([{"id": "local"}]).to_string();
    let (listed, _) = ask(&ChatCompletionsFactory, vec![("200 OK", bare)]).await;
    assert_eq!(
        listed.expect("lists"),
        Some(vec![ListedModel::new("local")])
    );
}

#[tokio::test]
async fn anthropics_list_states_limits_inputs_and_levels_on_every_page() {
    let yes = json!({"supported": true});
    let no = json!({"supported": false});
    let first = json!({
        "data": [{
            "id": "claude-opus-5-6",
            "max_input_tokens": 1_000_000,
            "max_tokens": 128_000,
            "capabilities": {
                "effort": {"supported": true, "max": yes, "high": yes, "low": yes, "medium": yes,
                    "xhigh": null},
                "image_input": yes, "pdf_input": yes, "structured_outputs": yes,
            },
        }],
        "has_more": true,
        "last_id": "claude-opus-5-6",
    });
    let second = json!({
        "data": [
            {
                "id": "claude-small",
                "max_input_tokens": 0,
                "max_tokens": null,
                "capabilities": {
                    "effort": {"supported": false, "low": no},
                    "image_input": no, "pdf_input": no, "structured_outputs": no,
                },
            },
            {"id": "claude-unknown", "capabilities": null},
        ],
        "has_more": false,
        "last_id": "claude-unknown",
    });
    let (listed, asked) = ask(
        &MessagesFactory,
        vec![
            ("200 OK", first.to_string()),
            ("200 OK", second.to_string()),
        ],
    )
    .await;
    assert_eq!(
        listed.expect("lists").expect("has a list"),
        [
            ListedModel::new("claude-opus-5-6")
                .with_context_window(Some(1_000_000))
                .with_max_output_tokens(Some(128_000))
                .with_efforts(efforts(&["low", "medium", "high", "max"]))
                .with_image_input(Some(true))
                .with_pdf_input(Some(true))
                .with_structured_output(Some(true)),
            ListedModel::new("claude-small")
                .with_efforts(Some(Vec::new()))
                .with_image_input(Some(false))
                .with_pdf_input(Some(false))
                .with_structured_output(Some(false)),
            ListedModel::new("claude-unknown"),
        ]
    );
    assert!(
        asked[0].starts_with("get /v1/models?limit=1000 http/1.1"),
        "{asked:?}"
    );
    assert!(asked[0].contains("x-api-key: sk-test-key"));
    assert!(asked[0].contains("anthropic-version: "));
    assert!(
        asked[1].starts_with("get /v1/models?limit=1000&after_id=claude-opus-5-6 "),
        "{asked:?}"
    );
}

#[tokio::test]
async fn googles_list_states_the_token_limits_on_both_of_its_apis() {
    let first = json!({
        "models": [{
            "name": "models/gemini-pro", "inputTokenLimit": 1_048_576, "outputTokenLimit": 65_536,
            "thinking": true,
        }],
        "nextPageToken": "more/please",
    });
    let second = json!({"models": [{"name": "models/gemini-flash"}]});
    for factory in [
        &GenerateContentFactory as &dyn ProviderFactory,
        &InteractionsFactory,
    ] {
        let (listed, asked) = ask(
            factory,
            vec![
                ("200 OK", first.to_string()),
                ("200 OK", second.to_string()),
            ],
        )
        .await;
        assert_eq!(
            listed.expect("lists").expect("has a list"),
            [
                ListedModel::new("gemini-pro")
                    .with_context_window(Some(1_048_576))
                    .with_max_output_tokens(Some(65_536)),
                ListedModel::new("gemini-flash"),
            ]
        );
        assert!(asked[0].contains("x-goog-api-key: sk-test-key"));
        assert!(
            asked[1].starts_with("get /v1/models?pagesize=1000&pagetoken=more%2fplease "),
            "{asked:?}"
        );
    }
}

#[tokio::test]
async fn openrouters_list_is_read_for_what_it_adds() {
    let body = json!({"data": [
        {
            "id": "maker/thinks",
            "context_length": 400_000,
            "top_provider": {"context_length": 200_000, "max_completion_tokens": 32_000},
            "architecture": {"input_modalities": ["text", "image", "file"]},
            "supported_parameters": ["tools", "structured_outputs"],
            "reasoning": {"mandatory": false, "supported_efforts": ["high", "medium", "low"]},
        },
        {
            "id": "maker/any-level",
            "context_length": 100_000,
            "top_provider": {"context_length": null, "max_completion_tokens": null},
            "architecture": {"input_modalities": ["text"]},
            "supported_parameters": ["tools", "response_format"],
            "reasoning": {"mandatory": true, "supported_efforts": null},
        },
        {"id": "maker/no-levels", "reasoning": {"mandatory": true}},
        {"id": "maker/says-nothing", "supported_parameters": [], "reasoning": null},
    ]});
    let (listed, _) = ask_as(
        &ChatCompletionsFactory,
        ModelListFormat::OpenRouter,
        vec![("200 OK", body.to_string())],
    )
    .await;
    assert_eq!(
        listed.expect("lists").expect("has a list"),
        [
            ListedModel::new("maker/thinks")
                .with_context_window(Some(200_000))
                .with_max_output_tokens(Some(32_000))
                .with_efforts(efforts(&["low", "medium", "high"]))
                .with_image_input(Some(true))
                .with_pdf_input(Some(true))
                .with_audio_input(Some(false))
                .with_structured_output(Some(true)),
            ListedModel::new("maker/any-level")
                .with_context_window(Some(100_000))
                .with_efforts(efforts(&LEVELS))
                .with_image_input(Some(false))
                .with_audio_input(Some(false))
                .with_structured_output(Some(false)),
            ListedModel::new("maker/no-levels").with_efforts(Some(Vec::new())),
            ListedModel::new("maker/says-nothing"),
        ]
    );
}

/// An entry for Anthropic or Google with no `api` speaks the OpenAI one, whose list
/// neither of them serves as OpenAI does.
#[test]
fn anthropic_and_google_are_asked_for_their_own_list_whatever_the_api() {
    let anthropic = "https://api.anthropic.com/v1";
    let google = "https://generativelanguage.googleapis.com/v1beta";
    for (base_url, publisher, asked) in [
        (anthropic, Publisher::Anthropic, anthropic),
        (
            "https://api.anthropic.com/v1/",
            Publisher::Anthropic,
            "https://api.anthropic.com/v1/",
        ),
        (google, Publisher::Google, google),
        (
            "https://generativelanguage.googleapis.com/v1beta/openai",
            Publisher::Google,
            google,
        ),
        (
            "https://generativelanguage.googleapis.com/v1beta/openai/",
            Publisher::Google,
            google,
        ),
        (
            "https://api.openai.com/v1",
            Publisher::OpenAi,
            "https://api.openai.com/v1",
        ),
        (
            "https://gateway.test/api.anthropic.com/openai",
            Publisher::OpenAi,
            "https://gateway.test/api.anthropic.com/openai",
        ),
    ] {
        assert_eq!(
            publisher_at(Publisher::OpenAi, base_url),
            (publisher, asked.to_owned()),
            "{base_url}"
        );
    }
}

/// `chat_completions` lets the config set the headers that `messages` sends itself.
#[tokio::test]
async fn a_configured_version_header_is_sent_once() {
    let (base_url, server) = serve(vec![("200 OK", json!({"data": []}).to_string())]).await;
    let endpoint = endpoint(&base_url)
        .with_headers([("anthropic-version".to_owned(), "2030-01-01".to_owned())].into());
    let listed = MessagesFactory.list_models(&endpoint, ModelListFormat::Api);
    assert_eq!(listed.await.expect("lists"), Some(Vec::new()));
    let asked = server.await.expect("served").remove(0);
    assert_eq!(asked.matches("anthropic-version").count(), 1, "{asked}");
    assert!(asked.contains("2030-01-01"), "{asked}");
    assert!(asked.contains("x-api-key: sk-test-key"), "{asked}");
}

#[test]
fn only_openrouters_own_hosts_get_its_format() {
    assert_eq!(
        format_of("https://openrouter.ai/api/v1"),
        ModelListFormat::OpenRouter
    );
    for other in [
        "https://notopenrouter.ai/v1",
        "https://h.test/openrouter.ai",
        "",
    ] {
        assert_eq!(format_of(other), ModelListFormat::Api, "{other}");
    }
}

#[tokio::test]
async fn an_endpoint_without_the_address_cannot_list() {
    for status in [
        "404 Not Found",
        "405 Method Not Allowed",
        "501 Not Implemented",
    ] {
        let (listed, _) = ask(&ChatCompletionsFactory, vec![(status, String::new())]).await;
        assert_eq!(listed.expect("is not an error"), None, "{status}");
    }
}

#[tokio::test]
async fn a_rejected_key_is_an_error_of_that_kind_without_the_key() {
    let google = json!({"error": {
        "code": 400, "status": "INVALID_ARGUMENT", "message": "API key sk-test-key not valid.",
        "details": [{"reason": "API_KEY_INVALID"}],
    }});
    let anthropic = json!({"type": "error", "error": {
        "type": "authentication_error", "message": "invalid x-api-key sk-test-key",
    }});
    let cases: [(&dyn ProviderFactory, &str, String); 3] = [
        (
            &GenerateContentFactory,
            "400 Bad Request",
            google.to_string(),
        ),
        (&InteractionsFactory, "400 Bad Request", google.to_string()),
        (&MessagesFactory, "401 Unauthorized", anthropic.to_string()),
    ];
    for (factory, status, body) in cases {
        let (listed, _) = ask(factory, vec![(status, body)]).await;
        let error = listed.expect_err("refused");
        assert_eq!(
            error.error_kind().map(|kind| kind.as_str().to_owned()),
            Some(ErrorKind::INVALID_KEY.to_owned())
        );
        assert!(
            matches!(error, Error::Status { status: 401, .. }),
            "{error:?}"
        );
        let said = error.to_string();
        assert!(said.contains("/v1/models"), "{said}");
        assert!(!said.contains("sk-test-key"), "{said}");
    }
}

#[tokio::test]
async fn an_answer_that_is_not_a_list_names_the_setting_to_check() {
    for body in ["<html>Sign in</html>", r#"{"ok": true}"#] {
        let (listed, _) = ask(&ChatCompletionsFactory, vec![("200 OK", body.to_owned())]).await;
        let said = listed.expect_err("not a list").to_string();
        assert!(said.contains("base_url"), "{said}");
    }
}

#[tokio::test]
async fn a_list_is_bounded_in_size_and_time_and_a_page_is_not_read_twice() {
    let page = json!({"data": [{"id": "one"}], "has_more": true, "last_id": "one"}).to_string();
    let within = |base_url: String, timeout, max_bytes| async move {
        models_within::<messages::decode::Decoder>(
            Publisher::Anthropic,
            "",
            &endpoint(&base_url),
            ModelListFormat::Api,
            timeout,
            max_bytes,
        )
        .await
    };

    let (base_url, server) = serve(vec![("200 OK", page.clone()), ("200 OK", page.clone())]).await;
    let listed = within(base_url, TIMEOUT, MAX_BYTES).await.expect("ends");
    assert_eq!(server.await.expect("served").len(), 2);
    assert_eq!(
        kept(listed.expect("a list"), &EndpointSecrets::default()).len(),
        1
    );

    // The bound is on the whole list and not on each of its pages.
    let (base_url, _server) = serve(vec![("200 OK", page.clone()), ("200 OK", page.clone())]).await;
    let error = within(base_url, TIMEOUT, page.len() + 1)
        .await
        .expect_err("too large");
    assert!(error.to_string().contains("larger"), "{error}");

    let silent = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let base_url = format!("http://{}/v1", silent.local_addr().expect("an address"));
    let error = within(base_url, Duration::from_millis(50), MAX_BYTES)
        .await
        .expect_err("too slow");
    assert!(matches!(error, Error::Timeout(_)), "{error:?}");
}

#[test]
fn an_id_that_cannot_be_shown_or_repeats_a_credential_is_left_out() {
    let secrets = EndpointSecrets::from_endpoint(&endpoint("https://h.test/v1"));
    let listed = [
        "good",
        "good",
        "",
        "clears\u{1b}[2J",
        "reorders\u{202e}",
        "echoes-sk-test-key",
        &"long".repeat(100),
        "also/good:free",
    ];
    let ids: Vec<_> = kept(listed.into_iter().map(ListedModel::new).collect(), &secrets)
        .into_iter()
        .map(|model| model.id)
        .collect();
    assert_eq!(ids, ["good", "also/good:free"]);

    let short = ProviderEndpoint::new("any").with_api_key(Some("local".to_owned()));
    let ids = kept(
        vec![ListedModel::new("local-llama")],
        &EndpointSecrets::from_endpoint(&short),
    );
    assert_eq!(ids.len(), 1, "a placeholder key is part of many names");
}

#[test]
fn a_model_named_like_a_setting_of_its_endpoint_is_kept() {
    let mut endpoint = endpoint("https://h.test/v1");
    endpoint.headers = [("x-team".to_owned(), "anthropic".to_owned())].into();
    let settings = serde_json::json!({"provider": {"only": ["anthropic"]}});
    endpoint.extra_body = settings.as_object().expect("an object").clone();
    let ids = kept(
        vec![ListedModel::new("anthropic/claude-sonnet-4.5")],
        &EndpointSecrets::of_sign_in(&endpoint),
    );
    assert_eq!(ids.len(), 1);
}
