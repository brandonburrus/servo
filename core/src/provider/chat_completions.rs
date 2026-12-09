//! The OpenAI-compatible Chat Completions dialect.
//!
//! One `POST {base_url}/chat/completions` per request, `stream: false`, and the
//! whole reply read before a single delta is produced. Server-sent events are a
//! later milestone: byte-level streaming changes `send` and nothing else, so the
//! encoder and the transcript are unaffected.
//!
//! Determinism is the contract here. `encode` builds the body from sorted JSON
//! objects with no timestamps, so encoding the same request twice — in this
//! process or a year from now — produces identical bytes, which is what lets a
//! stored `body_sha256` be re-verified.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use futures::future::BoxFuture;
use futures::stream::BoxStream;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use servo_plugin_api::{Error, Provider, Result};
use servo_protocol::{
    CallId, ContentPart, FinishReason, Message, ModelDelta, ModelRequest, ToolCall, Usage,
    WireRequest,
};
use tokio_util::sync::CancellationToken;

use crate::config::{DEFAULT_API, Endpoint};

/// Bumped whenever the bytes `encode` produces would change.
const ENCODER_VERSION: u32 = 1;

/// How long a whole non-streaming reply may take before the request is abandoned.
///
/// Nothing in the spec pins this yet. It has to be generous: a long answer from a
/// slow model is not a failure, and the user can always cancel.
const REQUEST_TIMEOUT_S: u64 = 600;

/// How much of an error body is kept for the transcript.
const ERROR_BODY_BYTES: usize = 1_024;

/// The built-in encoder for OpenAI-compatible endpoints.
///
/// The key is captured once, when the provider is built, and never printed: this
/// type's `Debug` names the variable the key came from instead.
pub struct ChatCompletions {
    base_url: String,
    model: String,
    api_key_env: String,
    api_key: String,
    extra_body: Map<String, Value>,
    headers: HeaderMap,
    client: reqwest::Client,
}

impl fmt::Debug for ChatCompletions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatCompletions")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key_env", &self.api_key_env)
            .field("extra_body", &self.extra_body)
            // Values can be credentials, so only the names are printed.
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// Turn the configured headers into wire headers once, at startup, so a name or a
/// value the HTTP layer rejects is a config error rather than a failed request.
///
/// Nothing here prints a value: a configured header can be a session token, and
/// the error text ends up in a terminal.
fn build_headers(configured: &BTreeMap<String, String>) -> Result<HeaderMap> {
    let mut headers = HeaderMap::with_capacity(configured.len());
    for (name, value) in configured {
        let header = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| Error::Invalid(format!("{name} is not a valid header name")))?;
        let value = HeaderValue::from_str(value).map_err(|_| {
            Error::Invalid(format!(
                "the {name} header has a value that is not valid in a header"
            ))
        })?;
        headers.insert(header, value);
    }
    Ok(headers)
}

impl ChatCompletions {
    /// Build the encoder for `endpoint`, reading the key the environment variable
    /// named by `endpoint.api_key_env` holds.
    pub fn from_endpoint(endpoint: &Endpoint, model: impl Into<String>) -> Result<Self> {
        let api_key = std::env::var(&endpoint.api_key_env).map_err(|_| {
            Error::Invalid(format!(
                "{} is set to the key's variable but not to a value",
                endpoint.api_key_env
            ))
        })?;
        Self::with_key(endpoint, model, api_key)
    }

    /// Build the encoder with the key already in hand.
    pub fn with_key(
        endpoint: &Endpoint,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Result<Self> {
        let headers = build_headers(&endpoint.headers)?;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_S))
            .build()
            .map_err(|error| Error::Other(format!("could not build the http client: {error}")))?;
        Ok(Self {
            base_url: endpoint.base_url.trim_end_matches('/').to_owned(),
            model: model.into(),
            api_key_env: endpoint.api_key_env.clone(),
            api_key: api_key.into(),
            extra_body: endpoint.extra_body.clone(),
            headers,
            client,
        })
    }

    fn url(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }
}

impl Provider for ChatCompletions {
    fn id(&self) -> &str {
        DEFAULT_API
    }

    fn encoder_version(&self) -> u32 {
        ENCODER_VERSION
    }

    fn encode(&self, req: &ModelRequest) -> Result<WireRequest> {
        let mut body = self.extra_body.clone();
        // `params` is the request's own knobs, so they win over what the endpoint
        // configures for every request; the fixed keys below win over both
        // because the encoder, not the config, decides the dialect's shape.
        for (key, value) in &req.params {
            body.insert(key.clone(), value.clone());
        }
        body.insert("model".to_owned(), Value::String(self.model.clone()));
        body.insert("messages".to_owned(), Value::Array(wire_messages(req)?));
        body.insert("stream".to_owned(), Value::Bool(false));
        if !req.tools.is_empty() {
            let tools = req
                .tools
                .iter()
                .map(|tool| {
                    serde_json::to_value(tool).map_err(|error| {
                        Error::Invalid(format!("the tool definition is not serializable: {error}"))
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            body.insert("tools".to_owned(), Value::Array(tools));
        }
        let body = serde_json::to_vec(&Value::Object(body))
            .map_err(|error| Error::Invalid(format!("the request body is not json: {error}")))?;
        Ok(WireRequest { body })
    }

    fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<BoxStream<'static, Result<ModelDelta>>>> {
        Box::pin(async move {
            let url = self.url();
            let request = self
                .client
                .post(&url)
                .headers(self.headers.clone())
                .header("authorization", format!("Bearer {}", self.api_key))
                .header("content-type", "application/json")
                .header("accept", "application/json")
                .body(wire.body);
            let response = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(cancelled()),
                response = request.send() => response.map_err(transport)?,
            };
            let status = response.status();
            let retry_after_ms = retry_after_ms(response.headers());
            let body = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(cancelled()),
                body = response.bytes() => body.map_err(|error| {
                    Error::Stream(format!("reading the reply body: {error}"))
                })?,
            };
            if !status.is_success() {
                // A status alone does not say which URL earned it, and a 404 is
                // almost always the URL. Name it here, where it is known.
                return Err(Error::Status {
                    status: status.as_u16(),
                    message: match excerpt(&body).trim() {
                        "" => url,
                        detail => format!("{url}: {detail}"),
                    },
                    retry_after_ms,
                });
            }
            let deltas = decode_body(&body)?;
            Ok(Box::pin(futures::stream::iter(deltas.into_iter().map(Ok)))
                as BoxStream<'static, Result<ModelDelta>>)
        })
    }
}

fn cancelled() -> Error {
    Error::Other("request cancelled".to_owned())
}

/// Map a transport failure onto the kind the retry wrapper understands.
fn transport(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        Error::Timeout(error.to_string())
    } else if error.is_connect() {
        Error::Connect(error.to_string())
    } else if error.is_body() || error.is_decode() {
        Error::Stream(error.to_string())
    } else {
        Error::Other(error.to_string())
    }
}

/// `Retry-After` in milliseconds, when it is the whole-seconds form. The
/// HTTP-date form is rare enough that pacing it by backoff is a better answer
/// than parsing a date here.
fn retry_after_ms(headers: &HeaderMap) -> Option<u64> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?;
    value
        .trim()
        .parse::<u64>()
        .ok()
        .map(|seconds| seconds.saturating_mul(1_000))
}

fn excerpt(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    if text.len() <= ERROR_BODY_BYTES {
        return text.into_owned();
    }
    let mut end = ERROR_BODY_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

fn wire_messages(req: &ModelRequest) -> Result<Vec<Value>> {
    let mut messages = Vec::with_capacity(req.messages.len() + 1);
    messages.push(json!({ "role": "system", "content": req.system_prompt }));
    for message in &req.messages {
        messages.push(wire_message(message)?);
    }
    Ok(messages)
}

fn wire_message(message: &Message) -> Result<Value> {
    Ok(match message {
        // A one-part text message goes over as the plain string, the form every
        // implementation of this dialect accepts.
        Message::User { content } => match content.as_slice() {
            [ContentPart::Text { text }] => json!({ "role": "user", "content": text }),
            parts => Value::Object(Map::from_iter([
                ("role".to_owned(), json!("user")),
                (
                    "content".to_owned(),
                    Value::Array(parts.iter().map(wire_part).collect::<Result<Vec<_>>>()?),
                ),
            ])),
        },
        Message::Assistant {
            content,
            tool_calls,
        } => {
            let mut object = Map::new();
            object.insert("role".to_owned(), json!("assistant"));
            object.insert(
                "content".to_owned(),
                if content.is_empty() {
                    Value::Null
                } else {
                    Value::String(content.clone())
                },
            );
            if !tool_calls.is_empty() {
                object.insert(
                    "tool_calls".to_owned(),
                    Value::Array(tool_calls.iter().map(wire_tool_call).collect()),
                );
            }
            Value::Object(object)
        }
        Message::Tool {
            tool_call_id,
            content,
        } => json!({
            "role": "tool",
            "tool_call_id": &tool_call_id,
            "content": content,
        }),
    })
}

fn wire_part(part: &ContentPart) -> Result<Value> {
    match part {
        ContentPart::Text { text } => Ok(json!({ "type": "text", "text": text })),
        // An image part names a blob by hash, and blobs are M1. Refusing is better
        // than sending a reference the endpoint cannot read.
        ContentPart::Image { media_type, .. } => Err(Error::Invalid(format!(
            "{media_type} image input is not supported by this encoder yet"
        ))),
    }
}

fn wire_tool_call(call: &ToolCall) -> Value {
    json!({
        "id": &call.call_id,
        "type": "function",
        "function": { "name": call.name, "arguments": call.arguments_raw },
    })
}

fn decode_body(body: &[u8]) -> Result<Vec<ModelDelta>> {
    let envelope: Envelope = serde_json::from_slice(body).map_err(|error| {
        Error::Decode(format!("the reply is not chat-completions json: {error}"))
    })?;
    if let Some(error) = envelope.error {
        return Err(Error::Decode(format!(
            "the endpoint reported an error: {}",
            error.message.as_deref().unwrap_or("no detail")
        )));
    }
    let Some(choice) = envelope.choices.into_iter().next() else {
        return Err(Error::Decode("the reply carried no choices".to_owned()));
    };
    let mut deltas = Vec::new();
    if let Some(text) = choice.message.content.filter(|text| !text.is_empty()) {
        deltas.push(ModelDelta::Text { text });
    }
    for (index, call) in choice.message.tool_calls.into_iter().enumerate() {
        deltas.push(ModelDelta::ToolCall {
            index: u32::try_from(index).unwrap_or(u32::MAX),
            id: Some(CallId::new(call.id)),
            name: Some(call.function.name),
            arguments: Some(call.function.arguments),
        });
    }
    deltas.push(ModelDelta::Finish {
        finish_reason: FinishReason::new(
            choice
                .finish_reason
                .unwrap_or_else(|| FinishReason::STOP.to_owned()),
        ),
        usage: envelope
            .usage
            .map(WireUsage::into_usage)
            .unwrap_or_default(),
    });
    Ok(deltas)
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<WireUsage>,
    #[serde(default)]
    error: Option<WireError>,
}

#[derive(Deserialize)]
struct Choice {
    message: WireMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
struct WireMessage {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<WireCall>,
}

#[derive(Deserialize)]
struct WireCall {
    id: String,
    function: WireFunction,
}

#[derive(Deserialize)]
struct WireFunction {
    name: String,
    #[serde(default)]
    arguments: String,
}

#[derive(Deserialize)]
struct WireError {
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
struct WireUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    prompt_tokens_details: Option<PromptDetails>,
}

#[derive(Deserialize)]
struct PromptDetails {
    #[serde(default)]
    cached_tokens: Option<u64>,
}

impl WireUsage {
    fn into_usage(self) -> Usage {
        Usage {
            input_tokens: self.prompt_tokens,
            output_tokens: self.completion_tokens,
            cached_tokens: self
                .prompt_tokens_details
                .and_then(|details| details.cached_tokens),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::config::Endpoint;
    use servo_protocol::{ToolCall, ToolDefinition};

    fn endpoint(extra_body: Map<String, Value>) -> Endpoint {
        Endpoint {
            api: DEFAULT_API.to_owned(),
            base_url: "http://127.0.0.1:1/v1".to_owned(),
            api_key_env: "SERVO_TEST_KEY".to_owned(),
            extra_body,
            headers: BTreeMap::new(),
        }
    }

    fn subject(extra_body: Map<String, Value>) -> ChatCompletions {
        ChatCompletions::with_key(&endpoint(extra_body), "test-model", "sk-test")
            .expect("the client builds")
    }

    fn request() -> ModelRequest {
        ModelRequest {
            system_prompt: "You are servo.".to_owned(),
            messages: vec![Message::User {
                content: vec![ContentPart::Text {
                    text: "make notes.txt".to_owned(),
                }],
            }],
            tools: ToolDefinition::bash(),
            params: Map::new(),
        }
    }

    /// The reply stream is not `Debug`, so the usual `expect_err` does not apply.
    fn expect_error<T>(result: Result<T>) -> Error {
        match result {
            Ok(_) => panic!("expected an error"),
            Err(error) => error,
        }
    }

    fn body(request: &ModelRequest) -> Value {
        let wire = subject(Map::new()).encode(request).expect("encodes");
        serde_json::from_slice(&wire.body).expect("the body is json")
    }

    #[test]
    fn the_same_request_always_encodes_to_the_same_bytes() {
        let provider = subject(Map::new());
        let request = request();
        let first = provider.encode(&request).expect("encodes");
        let second = provider.encode(&request).expect("encodes");
        assert_eq!(first.body, second.body);
        // Byte-for-byte stable across instances, too: nothing here is random or
        // clock-derived.
        let third = subject(Map::new()).encode(&request).expect("encodes");
        assert_eq!(first.body, third.body);
    }

    #[test]
    fn the_wire_body_has_the_dialect_shape() {
        let body = body(&request());
        assert_eq!(body["model"], "test-model");
        assert_eq!(body["stream"], false);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][0]["content"], "You are servo.");
        assert_eq!(body["messages"][1]["role"], "user");
        assert_eq!(body["messages"][1]["content"], "make notes.txt");
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["name"], "bash");
        assert!(body["tools"][0]["function"]["parameters"]["properties"]["command"].is_object());
    }

    #[test]
    fn an_assistant_turn_with_tool_calls_encodes_as_the_dialect_expects() {
        let mut request = request();
        request.messages.push(Message::Assistant {
            content: String::new(),
            tool_calls: vec![ToolCall {
                call_id: CallId::new("call_7"),
                name: "bash".to_owned(),
                arguments_raw: r#"{"command":"touch notes.txt","description":"Create notes"}"#
                    .to_owned(),
            }],
        });
        request.messages.push(Message::Tool {
            tool_call_id: CallId::new("call_7"),
            content: "exit=0 0.0s\n".to_owned(),
        });
        let body = body(&request);
        let assistant = &body["messages"][2];
        assert_eq!(assistant["role"], "assistant");
        assert_eq!(assistant["content"], Value::Null);
        assert_eq!(assistant["tool_calls"][0]["id"], "call_7");
        assert_eq!(assistant["tool_calls"][0]["function"]["name"], "bash");
        assert_eq!(
            assistant["tool_calls"][0]["function"]["arguments"],
            r#"{"command":"touch notes.txt","description":"Create notes"}"#
        );
        let tool = &body["messages"][3];
        assert_eq!(tool["role"], "tool");
        assert_eq!(tool["tool_call_id"], "call_7");
        assert_eq!(tool["content"], "exit=0 0.0s\n");
    }

    #[test]
    fn params_beat_extra_body_and_the_fixed_keys_beat_both() {
        let mut extra_body = Map::new();
        extra_body.insert("temperature".to_owned(), json!(0.0));
        extra_body.insert("model".to_owned(), json!("from-config"));
        extra_body.insert("stream".to_owned(), json!(true));
        let mut request = request();
        request.params.insert("temperature".to_owned(), json!(0.7));
        let body = body_with(&request, extra_body);
        assert_eq!(body["temperature"], 0.7);
        assert_eq!(body["model"], "test-model");
        assert_eq!(body["stream"], false);
    }

    fn body_with(request: &ModelRequest, extra_body: Map<String, Value>) -> Value {
        let wire = subject(extra_body).encode(request).expect("encodes");
        serde_json::from_slice(&wire.body).expect("the body is json")
    }

    #[test]
    fn a_request_without_tools_omits_the_key_entirely() {
        let mut request = request();
        request.tools.clear();
        assert!(body(&request).get("tools").is_none());
    }

    #[test]
    fn an_image_part_is_refused_rather_than_misencoded() {
        let mut request = request();
        request.messages = vec![Message::User {
            content: vec![ContentPart::Image {
                media_type: "image/png".to_owned(),
                blob: "sha256:abc".to_owned(),
            }],
        }];
        assert!(matches!(
            subject(Map::new()).encode(&request),
            Err(Error::Invalid(message)) if message.contains("image")
        ));
    }

    #[test]
    fn the_reply_decodes_into_text_tool_calls_usage_and_a_finish() {
        let reply = br#"{"choices":[{"message":{"role":"assistant","content":"working",
            "tool_calls":[{"id":"call_1","type":"function",
            "function":{"name":"bash","arguments":"{\"command\":\"ls\"}"}}]},
            "finish_reason":"tool_calls"}],
            "usage":{"prompt_tokens":11,"completion_tokens":7,"prompt_tokens_details":{"cached_tokens":3}}}"#;
        let deltas = decode_body(reply).expect("decodes");
        assert_eq!(
            deltas[0],
            ModelDelta::Text {
                text: "working".into()
            }
        );
        assert_eq!(
            deltas[1],
            ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::new("call_1")),
                name: Some("bash".into()),
                arguments: Some(r#"{"command":"ls"}"#.into()),
            }
        );
        assert_eq!(
            deltas[2],
            ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                usage: Usage {
                    input_tokens: 11,
                    output_tokens: 7,
                    cached_tokens: Some(3),
                },
            }
        );
        assert_eq!(deltas.len(), 3);
    }

    #[test]
    fn a_reply_without_usage_or_a_finish_reason_still_decodes() {
        let reply = br#"{"choices":[{"message":{"content":"done"}}]}"#;
        let deltas = decode_body(reply).expect("decodes");
        assert_eq!(
            deltas[1],
            ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::default(),
            }
        );
    }

    #[test]
    fn an_empty_content_is_not_a_delta() {
        let reply = br#"{"choices":[{"message":{"content":"","tool_calls":[]}}]}"#;
        let deltas = decode_body(reply).expect("decodes");
        assert_eq!(deltas.len(), 1);
    }

    #[test]
    fn a_malformed_reply_is_a_decode_error_not_a_stream_error() {
        // Decode is not retryable; letting a 200 with junk be retried would hide
        // a broken endpoint behind six identical failures.
        assert!(matches!(
            decode_body(b"not json"),
            Err(error) if matches!(error, Error::Decode(_)) && !error.is_retryable()
        ));
        assert!(matches!(
            decode_body(br#"{"choices":[]}"#),
            Err(Error::Decode(_))
        ));
        assert!(matches!(
            decode_body(br#"{"error":{"message":"overloaded"}}"#),
            Err(Error::Decode(message)) if message.contains("overloaded")
        ));
    }

    #[test]
    fn a_retry_after_in_seconds_is_carried_in_milliseconds() {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, "2".parse().expect("a header value"));
        assert_eq!(retry_after_ms(&headers), Some(2_000));
        headers.insert(
            RETRY_AFTER,
            "Wed, 21 Oct 2015 07:28:00 GMT"
                .parse()
                .expect("a header value"),
        );
        assert_eq!(retry_after_ms(&headers), None);
        assert_eq!(retry_after_ms(&HeaderMap::new()), None);
    }

    /// One request to a real socket, with the request bytes captured.
    async fn serve_once(response: String) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address: SocketAddr = listener.local_addr().expect("has an address");
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accepts");
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4_096];
            loop {
                let read = socket.read(&mut chunk).await.expect("reads");
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
                let text = String::from_utf8_lossy(&request);
                if let Some(head) = text.find("\r\n\r\n") {
                    let length = text[..head]
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    if request.len() >= head + 4 + length {
                        break;
                    }
                }
            }
            socket.write_all(response.as_bytes()).await.expect("writes");
            socket.flush().await.expect("flushes");
            String::from_utf8_lossy(&request).into_owned()
        });
        (format!("http://{address}"), handle)
    }

    fn served(response: &str) -> ChatCompletions {
        ChatCompletions::with_key(
            &Endpoint {
                api: DEFAULT_API.to_owned(),
                base_url: response.to_owned(),
                api_key_env: "SERVO_TEST_KEY".to_owned(),
                extra_body: Map::new(),
                headers: BTreeMap::new(),
            },
            "test-model",
            "sk-test",
        )
        .expect("the client builds")
    }

    fn post(body: &str) -> String {
        let content_type = "content-type: application/json\r\n";
        let length = format!("content-length: {}\r\n", body.len());
        format!("HTTP/1.1 200 OK\r\n{content_type}{length}connection: close\r\n\r\n{body}")
    }

    #[tokio::test]
    async fn a_request_reaches_the_endpoint_and_its_reply_becomes_deltas() {
        let (base_url, server) = serve_once(post(
            r#"{"choices":[{"message":{"content":"hi","tool_calls":[]},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":1}}"#,
        ))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let sent = wire.body.clone();
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let mut deltas = Vec::new();
        while let Some(delta) = futures::StreamExt::next(&mut stream).await {
            deltas.push(delta.expect("a delta"));
        }
        assert_eq!(deltas.len(), 2);
        assert_eq!(deltas[0], ModelDelta::Text { text: "hi".into() });
        let captured = server.await.expect("the server finishes");
        assert!(
            captured.starts_with("POST /chat/completions HTTP/1.1"),
            "{captured}"
        );
        assert!(
            captured.contains("authorization: Bearer sk-test"),
            "{captured}"
        );
        // The body arrived byte-for-byte as encoded.
        assert!(
            captured.ends_with(std::str::from_utf8(&sent).expect("utf-8 body")),
            "{captured}"
        );
    }

    #[tokio::test]
    async fn a_configured_header_reaches_the_wire() {
        let (base_url, server) = serve_once(post(
            r#"{"choices":[{"message":{"content":"hi","tool_calls":[]},"finish_reason":"stop"}]}"#,
        ))
        .await;
        let mut endpoint = endpoint(Map::new());
        endpoint.base_url = base_url;
        endpoint.headers = BTreeMap::from([
            ("user-agent".to_owned(), "servo/0.0.0".to_owned()),
            ("x-opencode-session".to_owned(), "ses_123".to_owned()),
        ]);
        let provider =
            ChatCompletions::with_key(&endpoint, "test-model", "sk-test").expect("builds");
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        while let Some(delta) = futures::StreamExt::next(&mut stream).await {
            delta.expect("a delta");
        }
        let captured = server.await.expect("the server finishes");
        assert!(
            captured.contains("x-opencode-session: ses_123"),
            "{captured}"
        );
        assert!(captured.contains("user-agent: servo/0.0.0"), "{captured}");
        // The endpoint's own headers are still exactly one each.
        assert_eq!(captured.matches("authorization:").count(), 1, "{captured}");
    }

    #[test]
    fn a_header_the_http_layer_rejects_fails_at_startup() {
        let mut bad_name = endpoint(Map::new());
        bad_name.headers = BTreeMap::from([("no spaces".to_owned(), "v".to_owned())]);
        assert!(
            ChatCompletions::with_key(&bad_name, "test-model", "sk-test").is_err(),
            "a malformed name is a config error, not a failed request"
        );

        let mut bad_value = endpoint(Map::new());
        bad_value.headers = BTreeMap::from([("x-session".to_owned(), "a\nb".to_owned())]);
        assert!(
            ChatCompletions::with_key(&bad_value, "test-model", "sk-test").is_err(),
            "a value with a newline would split the request"
        );
    }

    #[tokio::test]
    async fn a_rate_limit_becomes_a_retryable_status_error_with_its_hint() {
        let (base_url, server) = serve_once(
            "HTTP/1.1 429 Too Many Requests\r\nretry-after: 2\r\ncontent-length: 10\r\nconnection: close\r\n\r\nslow down!".to_owned(),
        )
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        assert!(
            matches!(error, Error::Status { status: 429, .. }),
            "{error:?}"
        );
        assert!(error.is_retryable());
        assert_eq!(error.retry_after(), Some(Duration::from_secs(2)));
        assert!(error.to_string().contains("slow down!"), "{error}");
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_status_failure_names_the_url_it_earned() {
        let (base_url, server) = serve_once(
            "HTTP/1.1 404 Not Found\r\ncontent-length: 9\r\nconnection: close\r\n\r\nNot Found"
                .to_owned(),
        )
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        // The status alone does not say which URL was asked for, and a 404 is
        // almost always the URL.
        let shown = error.to_string();
        assert!(shown.starts_with("http 404: "), "{shown}");
        assert!(shown.contains("/chat/completions"), "{shown}");
        assert!(shown.contains("Not Found"), "{shown}");
        assert!(
            shown.contains(&format!("{base_url}/chat/completions")),
            "{shown}"
        );
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn an_unreachable_endpoint_is_a_connect_error() {
        // Bind and drop, so the port is a real one that nothing answers.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address = listener.local_addr().expect("has an address");
        drop(listener);
        let provider = served(&format!("http://{address}"));
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        assert!(matches!(error, Error::Connect(_)), "{error:?}");
        assert!(error.is_retryable());
    }

    #[tokio::test]
    async fn a_cancelled_token_stops_the_request() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address = listener.local_addr().expect("has an address");
        // Accept and then say nothing: the client waits for a reply.
        let server = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.expect("accepts");
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let provider = served(&format!("http://{address}"));
        let wire = provider.encode(&request()).expect("encodes");
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            token.cancel();
        });
        let error = expect_error(provider.send(wire, cancel).await);
        assert!(matches!(error, Error::Other(_)), "{error:?}");
        assert!(!error.is_retryable());
        server.abort();
    }

    #[test]
    fn the_key_never_appears_in_debug() {
        let rendered = format!("{:?}", subject(Map::new()));
        assert!(!rendered.contains("sk-test"), "{rendered}");
        assert!(rendered.contains("SERVO_TEST_KEY"), "{rendered}");
    }

    #[test]
    fn the_encoder_version_is_pinned() {
        // Changing this without changing the bytes, or the other way round, makes
        // stored `body_sha256` values uninterpretable.
        assert_eq!(subject(Map::new()).encoder_version(), 1);
        assert_eq!(subject(Map::new()).id(), "chat-completions");
    }
}
