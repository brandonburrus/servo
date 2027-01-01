use servo_agent_plugin_sdk::protocol::{BlobRef, Media, ToolCall};

use super::super::Registering;
use super::super::tests::Setup;
use super::*;

/// A program for a shell, which joins with `$1` as its providers.
const PROGRAM: &str = r#"
echo '{"id": 1, "method": "join", "params": {"protocol": 1, "about": "Models", "providers": [PROVIDERS]}}'
number() { rest=${line#*\"$1\":}; echo "$rest" | sed 's/[^0-9].*//'; }
while read -r line; do
  echo "$line" >> heard
  id=$(number id); call=$(number call)
  part() { echo '{"method": "provider.part", "params": {"call": '$call', "part": '"$1"'}}'; }
  end() { echo '{"id": '$id', "result": '"$1"'}'; }
  case "$line" in
    *'"model":"talks"'*)
      part '{"type": "thinking", "text": "hm", "keep": {"signature": "s"}}'
      part '{"type": "text", "text": "Hello"}'
      part '{"type": "call", "id": "c1", "name": "bash", "arguments": "{}"}'
      part '{"type": "song", "text": "what is this"}'
      end '{"usage": {"input": 9, "output": 4, "cached": 3, "thinking": 1, "cost_micros": 2}}' ;;
    *'"model":"refuses"'*) end '{"end": "refused"}' ;;
    *'"model":"long"'*) end '{"end": "length"}' ;;
    *'"model":"files"'*) part '{"type": "file", "media_type": "a/b", "name": "n", "data": ""}'; end '{}' ;;
    *'"model":"busy"'*) end '{"problem": {"message": "later", "status": 429, "retry_after_s": 7}}' ;;
    *'"model":"full"'*) end '{"problem": {"message": "too long", "code": "context_length_exceeded"}}' ;;
    *'"model":"broken"'*) end '{"problem": {"message": "it broke"}}' ;;
    *'"model":"waits"'*) ;;
    *'"provider.models"'*) end '{"models": [{"id": "a"}, {"id": "b", "name": "B", "context_window": 1000, "efforts": ["low"], "images": true}]}' ;;
    *'"provider.connect"'*) end '{"base_url": "http://127.0.0.1:9", "headers": {"x-team": "blue"}}' ;;
  esac
done
"#;

fn program(providers: &str) -> Setup {
    Setup::new(&PROGRAM.replace("PROVIDERS", providers))
}

async fn factory(it: &Setup) -> Arc<dyn ProviderFactory> {
    let registry = it.register(Registering::Anew).await.unwrap();
    registry.into_contributions().providers()[0].item_arc()
}

fn request(messages: Vec<Message>, params: Value) -> ModelRequest {
    let Value::Object(params) = params else {
        panic!("no object")
    };
    let mut media = Media::default();
    media.insert(BlobRef::new("b1"), *b"png");
    ModelRequest::new(
        "Be kind.".to_owned(),
        messages,
        Vec::new(),
        params,
        None,
        false,
        media,
    )
}

fn endpoint() -> ProviderEndpoint {
    ProviderEndpoint::new("acme")
        .with_base_url(Some("https://models.acme.test".to_owned()))
        .with_api_key(Some("key".to_owned()))
}

/// What `model` answers.
async fn said(factory: &dyn ProviderFactory, model: &str) -> Vec<Result<ModelDelta>> {
    let provider = factory.create(&endpoint(), model).unwrap();
    let wire = request(vec![Message::user("Hi")], json!({}));
    let wire = provider.encode(&wire).unwrap();
    let answer = provider.send(wire, CancellationToken::new()).await;
    answer.unwrap().collect().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_program_answers_for_its_models() {
    let it = program(r#"{"api": "acme", "lists": true}"#);
    let factory = factory(&it).await;
    assert_eq!(
        (factory.api(), factory.known_encoder_version()),
        ("acme", Some(1))
    );
    let effort = "high".parse().unwrap();
    factory.accepts_reasoning_effort(&effort).unwrap();

    let all: Vec<ModelDelta> = said(&*factory, "talks")
        .await
        .into_iter()
        .map(Result::unwrap)
        .collect();
    let [
        ModelDelta::Reasoning(thought),
        ModelDelta::Text(text),
        ModelDelta::ToolCall {
            index: 0,
            name: Some(name),
            ..
        },
        ModelDelta::Finish {
            finish_reason,
            usage,
        },
    ] = &all[..]
    else {
        panic!("{all:?}")
    };
    assert_eq!(thought.opaque.as_ref().unwrap().value()["signature"], "s");
    assert_eq!((&*text.text, &**name), ("Hello", "bash"));
    assert_eq!(finish_reason.as_str(), FinishReason::TOOL_CALLS);
    assert_eq!((usage.input_tokens, usage.output_tokens), (9, 4));
    assert_eq!(usage.charged_nano_usd, Some(2000));
    let heard = it.wait("heard", "talks");
    assert!(
        heard.contains(r#""base_url":"https://models.acme.test""#),
        "{heard}"
    );
    assert!(heard.contains(r#""api_key":"key""#), "{heard}");

    let end = async |model| said(&*factory, model).await.pop().unwrap();
    for (model, reason) in [
        ("refuses", FinishReason::REFUSAL),
        ("long", FinishReason::LENGTH),
    ] {
        let Ok(ModelDelta::Finish { finish_reason, .. }) = end(model).await else {
            panic!("{model} did not finish")
        };
        assert_eq!(finish_reason.as_str(), reason);
    }
    for (model, why) in [
        ("busy", "later"),
        ("full", "too long"),
        ("broken", "it broke"),
    ] {
        let error = end(model).await.unwrap_err();
        assert!(error.message().contains(why), "{error:?}");
    }
    assert!(said(&*factory, "files").await[0].is_err());

    let listed = factory
        .list_models(&endpoint(), ModelListFormat::default())
        .await;
    let listed = listed.unwrap().unwrap();
    assert_eq!(
        (&*listed[0].id, listed[1].name.as_deref()),
        ("a", Some("B"))
    );
    assert_eq!(listed[1].context_window, Some(1000));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_program_hears_that_nobody_waits_any_more() {
    let it = program(r#"{"api": "acme"}"#);
    let factory = factory(&it).await;
    let none = factory
        .list_models(&endpoint(), ModelListFormat::default())
        .await;
    assert!(none.unwrap().is_none());
    let provider = factory.create(&endpoint(), "waits").unwrap();
    assert_eq!((provider.id(), provider.encoder_version()), ("acme", 1));
    let wire = provider
        .encode(&request(vec![Message::user("Hi")], json!({})))
        .unwrap();
    let cancel = CancellationToken::new();
    let mut answer = provider.send(wire, cancel.clone()).await.unwrap();
    let waiting = tokio::spawn(async move { answer.next().await });
    it.wait("heard", "waits");
    cancel.cancel();
    assert!(waiting.await.unwrap().unwrap().is_err());
    it.wait("heard", r#""method":"cancel""#);
    assert!(locked(&it.held.answers).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_in_a_format_of_servo_only_says_where_a_request_goes() {
    let it = program(r#"{"api": "corp", "speaks": "chat_completions"}"#);
    let factory = factory(&it).await;
    assert!(factory.known_encoder_version() > Some(1));
    factory
        .accepts_reasoning_effort(&"high".parse().unwrap())
        .unwrap();
    let provider = factory.create(&endpoint(), "m").unwrap();
    provider
        .accepts_reasoning_effort(&"high".parse().unwrap())
        .unwrap();
    assert_eq!(
        Some(provider.encoder_version()),
        factory.known_encoder_version()
    );
    let wire = provider
        .encode(&request(vec![Message::user("Hi")], json!({})))
        .unwrap();
    let body: Value = serde_json::from_slice(&wire.body).unwrap();
    assert_eq!(body["messages"][1]["content"], "Hi");

    // Nobody listens where it leads to.
    let sent = provider.send(wire, CancellationToken::new()).await;
    assert!(sent.is_err() || sent.unwrap().next().await.unwrap().is_err());
    it.wait("heard", "provider.connect");
    let line = Line {
        held: Arc::downgrade(&it.held),
        api: "corp".to_owned(),
    };
    let there = line.connect(&endpoint()).await.unwrap();
    assert_eq!(there.base_url.as_deref(), Some("http://127.0.0.1:9"));
    assert_eq!(
        (there.api_key.as_deref(), &*there.headers["x-team"]),
        (Some("key"), "blue")
    );
    assert!(
        factory
            .list_models(&endpoint(), ModelListFormat::default())
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_is_nowhere_says_so() {
    let silent = PROGRAM.replace(r#""base_url": "http://127.0.0.1:9", "#, "");
    let offered = r#"{"api": "corp", "speaks": "messages"}"#;
    let it = Setup::new(&silent.replace("PROVIDERS", offered));
    let _factory = factory(&it).await;
    let line = Line {
        held: Arc::downgrade(&it.held),
        api: "corp".to_owned(),
    };
    let nowhere = ProviderEndpoint::new("corp").with_base_url(Some(String::new()));
    let Err(error) = line.connect(&nowhere).await else {
        panic!("it is somewhere")
    };
    assert!(error.message().contains("does not say where"), "{error:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_api_that_cannot_be_is_refused() {
    for (offered, why) in [
        (r#"{"api": "No spaces"}"#, "lower-case letters"),
        (r#"{"api": "messages"}"#, "one of Servo's"),
        (
            r#"{"api": "acme", "speaks": "latin"}"#,
            "Servo speaks chat_completions",
        ),
    ] {
        let Err(error) = program(offered).register(Registering::Anew).await else {
            panic!("{offered} is registered")
        };
        assert!(error.message().contains(why), "{error:?}");
    }
}

#[test]
fn a_request_has_the_whole_conversation() {
    let kept = Some(ProviderOpaque::new(json!({"signature": "s"})));
    let call = ToolCall::new(CallId::new("c1"), "bash".to_owned(), "{}".to_owned());
    let image = ContentPart::Image {
        media_type: "image/png".to_owned(),
        blob: BlobRef::new("b1"),
        name: None,
    };
    let messages = vec![
        Message::user("Look"),
        Message::developer("A note"),
        Message::assistant_blocks(vec![
            AssistantBlock::reasoning("hm", kept),
            AssistantBlock::text("Well"),
            AssistantBlock::tool_call(call),
        ]),
        Message::tool(CallId::new("c1"), vec![image], true),
    ];
    let params = json!({
        "stream": true,
        "tool_choice": "auto",
        "temperature": 0.5,
        "top_p": null,
        "response_format": {"type": "json_schema", "json_schema": {"schema": {"type": "object"}}},
    });
    let asked = request(messages, params);
    let request = encode("m", &Map::new(), &asked).unwrap();
    assert!(request.system.starts_with("Be kind."));
    assert_eq!(request.schema, Some(json!({"type": "object"})));
    assert_eq!(Value::Object(request.settings), json!({"temperature": 0.5}));
    let roles: Vec<&str> = request.messages.iter().map(|it| &*it.role).collect();
    assert_eq!(roles, ["user", "user", "assistant", "tool"]);
    assert_eq!(
        serde_json::to_value(&request.messages[1].parts).unwrap(),
        json!([{"type": "text", "text": "<harness>\nA note\n</harness>"}])
    );
    assert_eq!(
        serde_json::to_value(&request.messages[2].parts).unwrap(),
        json!([
            {"type": "thinking", "text": "hm", "keep": {"signature": "s"}},
            {"type": "text", "text": "Well"},
            {"type": "call", "id": "c1", "name": "bash", "arguments": "{}"},
        ])
    );
    let result = &request.messages[3];
    assert_eq!((result.call.as_deref(), result.failed), (Some("c1"), true));
    assert_eq!(
        serde_json::to_value(&result.parts).unwrap(),
        json!([{"type": "file", "media_type": "image/png", "name": "image", "data": "cG5n"}])
    );

    let missing = ContentPart::Image {
        media_type: "image/png".to_owned(),
        blob: BlobRef::new("gone"),
        name: None,
    };
    let asked = self::request(
        vec![Message::tool(CallId::new("c"), vec![missing], false)],
        json!({}),
    );
    assert!(encode("m", &Map::new(), &asked).is_err());
}
