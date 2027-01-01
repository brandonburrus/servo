use serde_json::json;
use servo_agent_plugin_sdk::protocol::Message;

use super::*;
use crate::tests::{Standin, asks};

fn endpoint() -> ProviderEndpoint {
    ProviderEndpoint::new(API).with_base_url(Some(GITHUB.to_owned()))
}

#[test]
fn a_provider_answers_for_its_model_without_starting_anything() {
    let factory = CopilotFactory::default();
    assert_eq!(factory.api(), "copilot");
    assert_eq!(factory.known_encoder_version(), Some(3));
    let fusion = factory.create(&endpoint(), "fusion").expect("a provider");
    assert_eq!((fusion.id(), fusion.encoder_version()), ("copilot", 3));
    let level = |name: &str| ReasoningEffort::parse(name).expect("a level");
    assert!(fusion.accepts_reasoning_effort(&level("max")).is_ok());
    let refused = fusion
        .accepts_reasoning_effort(&level("low"))
        .expect_err("refused");
    assert!(
        refused
            .message()
            .ends_with("use one of standard, high, max")
    );
    let request = asks(vec![Message::user("Hi")]);
    let wire = fusion.encode(&request).expect("encodes");
    assert_eq!(wire.declared_stream(), Some(true));
    assert_eq!(wire, fusion.encode(&request).expect("encodes"));
}

#[test]
fn settings_that_would_do_nothing_are_refused() {
    let refused = |endpoint: ProviderEndpoint, named: &str| {
        let error = token(&endpoint).expect_err("refused");
        assert!(error.message().contains(named), "{error}");
    };
    refused(
        endpoint().with_base_url(Some("https://x.test".to_owned())),
        "base_url",
    );
    refused(
        endpoint().with_headers([("x-a".to_owned(), "b".to_owned())].into()),
        "x-a",
    );
    let mut extra = serde_json::Map::new();
    extra.insert("top_p".to_owned(), json!(1));
    refused(endpoint().with_extra_body(extra), "top_p");
    assert_eq!(
        token(&endpoint().with_api_key(Some(String::new()))),
        Ok(None)
    );
    let keyed = endpoint().with_api_key(Some("github_pat_x".to_owned()));
    assert_eq!(token(&keyed), Ok(Some("github_pat_x".to_owned())));
}

#[tokio::test]
async fn a_program_that_hangs_is_let_go_of() {
    let standin = Standin::new().await;
    let mut running = Some(Arc::clone(&standin.runtime));
    assert!(usable(&mut running).is_some());
    standin.runtime.gave_no_answer();
    assert!(usable(&mut running).is_none() && running.is_none());
}
