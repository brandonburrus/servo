use std::path::Path;

use servo_agent_plugin_sdk::{FinishReason, Provider, ReplyEnd};

use super::*;
use crate::config::ReasoningProfile;
use crate::session::ModelChoice;
use crate::side_request::tests::{Hides, Scripted, says, unavailable};

/// `provider` as the owner's own model, at a dollar for each million tokens in and ten out.
fn own(provider: &Arc<Scripted>, home: Option<&Path>, structured: bool) -> Own {
    let choice = ModelChoice {
        provider: "test".to_owned(),
        model: "small".to_owned(),
        api: "chat".to_owned(),
    };
    let provider = Arc::clone(provider) as Arc<dyn Provider>;
    Own {
        served: OwnServed {
            served: (provider, choice, ReasoningProfile::default()),
            price: Some(Pricing::per_mtok(1.0, 10.0).expect("a price")),
            structured,
            home: home.map(Path::to_path_buf),
        },
        retry: RetryPolicy::immediate(),
        redaction: RedactionBoundary::new(Some(Arc::new(Hides)), None),
    }
}

fn request() -> OwnRequest {
    OwnRequest::new("reflection", "find lessons", "the key is sk-secret")
        .with_schema(Some(serde_json::json!({"type": "object"})))
}

#[tokio::test]
async fn an_answer_says_what_it_cost_and_is_kept_without_a_session() {
    let home = tempfile::tempdir().expect("a home");
    let provider = Scripted::new([unavailable(), says("one lesson", FinishReason::STOP)]);
    let own = own(&provider, Some(home.path()), true);

    let reply = own.ask(request()).await.expect("an answer");

    assert_eq!(
        (reply.text.as_str(), reply.end),
        ("one lesson", ReplyEnd::Complete)
    );
    // 120 tokens in and 30 out.
    assert_eq!(reply.cost_micros, Some(420));
    assert_eq!(own.model(), ModelRef::new("test", "small"));
    let asked = provider.asked();
    let sent = serde_json::to_string(&asked[0].messages).expect("messages");
    assert!(!sent.contains("sk-secret"), "{sent}");
    let format = &asked[0].params["response_format"];
    assert_eq!(format["json_schema"]["schema"]["type"], "object");
    let kept = servo_agent_plugin_sdk::kept::read(home.path()).expect("the reports");
    let [kept] = &kept.usage[..] else {
        panic!("one record: {kept:?}");
    };
    assert_eq!(kept.session, None);
    assert_eq!(
        kept.requests.last().unwrap().purpose.as_deref(),
        Some("reflection")
    );
}

#[tokio::test]
async fn a_model_not_known_to_keep_to_a_schema_gets_none() {
    let provider = Scripted::new([says("{}", FinishReason::STOP)]);

    own(&provider, None, false)
        .ask(request())
        .await
        .expect("an answer");

    assert!(provider.asked()[0].params["response_format"].is_null());
}

#[tokio::test]
async fn a_request_that_can_cost_more_than_is_left_is_not_sent() {
    let provider = Scripted::new([]);
    let own = own(&provider, None, true);
    let most = own.most(&request()).expect("a price");
    assert!(most > 40_960, "all of the answer counts: {most}");

    let refused = own.ask(request().with_limit_micros(Some(most - 1))).await;

    let refused = refused.expect_err("too much").to_string();
    assert!(refused.contains("is left for it"), "{refused}");
    assert!(provider.asked().is_empty());
}
