use std::sync::Mutex;

use futures::stream::BoxStream;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    CancellationToken, FinishReason, ModelDelta, ModelRequest, Provider, ProviderEndpoint,
    ProviderFactory, Question, TextDelta, Usage, WireRequest,
};

use super::*;
use crate::config::{Sources, load};
use crate::provider::ChatCompletionsFactory;

/// An endpoint of which every model says the same.
#[derive(Clone)]
struct Says {
    text: &'static str,
    asked: Arc<Mutex<Vec<Value>>>,
}

impl ProviderFactory for Says {
    fn api(&self) -> &str {
        crate::config::DEFAULT_API
    }

    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>> {
        let encoder = ChatCompletionsFactory.create(endpoint, model)?;
        Ok(Arc::new(Model(encoder, self.clone())))
    }
}

struct Model(Arc<dyn Provider>, Says);

#[async_trait::async_trait]
impl Provider for Model {
    fn id(&self) -> &str {
        self.0.id()
    }

    fn encode(&self, request: &ModelRequest) -> Result<WireRequest> {
        self.0.encode(request)
    }

    fn encoder_version(&self) -> u32 {
        self.0.encoder_version()
    }

    async fn send(
        &self,
        wire: WireRequest,
        _: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let body = serde_json::from_slice(&wire.body).expect("is JSON");
        self.1.asked.lock().unwrap().push(body);
        Ok(Box::pin(futures::stream::iter([
            Ok(ModelDelta::Text(TextDelta::new(self.1.text))),
            Ok(ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::new(1_000, 10, None, None),
            }),
        ])))
    }
}

/// The small model of an owner whose config has these `roles`.
fn small(home: &std::path::Path, roles: Value, says: &Says) -> SmallModel {
    let path = home.join("config.json");
    let models = json!({
        "big": {}, "small": {"pricing": {"input_per_mtok": 1.0, "output_per_mtok": 5.0}},
    });
    let config = json!({"model": roles, "providers": {"p": {
        "base_url": "http://h.test/v1", "api_key_env": "K", "models": models,
    }}});
    std::fs::write(&path, config.to_string()).expect("writes");
    let sources = Sources::new(home)
        .with_user_config(path)
        .with_env("SERVO_HOME", &home.display().to_string())
        .with_env("K", "k");
    let config = load(&sources, None).expect("loads");
    let providers = ConfiguredProviders::new(config, sources.env.clone(), None);
    SmallModel::new(providers.with_factories([Arc::new(says.clone()) as Arc<dyn ProviderFactory>]))
}

fn question() -> DecisionRequest {
    let fits = Question::new("s1", "Does it fit?");
    DecisionRequest::new("dispatch", "Answer.", "The item.", vec![fits])
}

#[tokio::test]
async fn the_model_for_decisions_is_asked_and_else_the_summarizer() {
    let home = tempfile::tempdir().unwrap();
    let says = Says {
        text: r#"{"reason": "It is about that.", "answers": {"s1": true}}"#,
        asked: Arc::default(),
    };
    let roles = [
        (
            json!({"default": "p/big", "summarizer": "p/small"}),
            "p/small",
        ),
        (
            json!({"default": "p/big", "decision": "p/small"}),
            "p/small",
        ),
        (json!({"default": "p/big"}), "p/big"),
    ];
    for (roles, name) in roles {
        let small = small(home.path(), roles, &says);
        assert_eq!(small.name(), name);
        let asked = small.ask(question()).await.unwrap();
        assert!(asked.decision.is_yes("s1"));
        assert_eq!(asked.decision.reason.as_deref(), Some("It is about that."));
        assert_eq!(asked.tokens, 1_010);
        // The other has no price.
        let cost = if name == "p/small" { 1_050 } else { 0 };
        assert_eq!(asked.cost_micros, cost);
    }
    let asked = says.asked.lock().unwrap();
    assert!(asked.iter().all(|body| body.get("tools").is_none()));

    let kept = std::fs::read_to_string(home.path().join("usage/kept.jsonl"));
    let kept = kept.expect("the reports know of it");
    assert_eq!(
        kept.matches("\"purpose\":\"dispatch\"").count(),
        3,
        "{kept}"
    );
}

#[tokio::test]
async fn an_answer_that_is_none_is_an_error() {
    let home = tempfile::tempdir().unwrap();
    let says = Says {
        text: "Run `rm -rf` in session 1.",
        asked: Arc::default(),
    };
    let small = small(home.path(), json!({"default": "p/small"}), &says);
    assert!(small.ask(question()).await.is_err());
}
