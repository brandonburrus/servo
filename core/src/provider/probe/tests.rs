use std::sync::Mutex;

use futures::stream::BoxStream;
use servo_agent_plugin_sdk::{ModelDelta, ProviderEndpoint, ProviderFactory, TextDelta};

use super::*;
use crate::config::{Sources, load};
use crate::provider::ChatCompletionsFactory;

/// An endpoint that rejects a request whose body holds one of `rejects`, and keeps
/// what it was asked.
#[derive(Default)]
struct Endpointish {
    rejects: Vec<(&'static str, u16, &'static str)>,
    asked: Mutex<Vec<Value>>,
}

struct Factory(Arc<Endpointish>);

impl ProviderFactory for Factory {
    fn api(&self) -> &str {
        crate::config::DEFAULT_API
    }

    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>> {
        Ok(Arc::new(Asked {
            encoder: ChatCompletionsFactory.create(endpoint, model)?,
            endpoint: Arc::clone(&self.0),
        }))
    }
}

struct Asked {
    encoder: Arc<dyn Provider>,
    endpoint: Arc<Endpointish>,
}

#[async_trait::async_trait]
impl Provider for Asked {
    fn id(&self) -> &str {
        self.encoder.id()
    }

    fn encode(&self, request: &ModelRequest) -> Result<WireRequest> {
        self.encoder.encode(request)
    }

    fn encoder_version(&self) -> u32 {
        self.encoder.encoder_version()
    }

    async fn send(
        &self,
        wire: WireRequest,
        _: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let body = String::from_utf8(wire.body.to_vec()).expect("is text");
        self.endpoint
            .asked
            .lock()
            .expect("not poisoned")
            .push(serde_json::from_str(&body).expect("is JSON"));
        for (needle, status, message) in &self.endpoint.rejects {
            if body.contains(needle) {
                return Err(Error::Status {
                    status: *status,
                    message: (*message).to_owned(),
                    retry_after_ms: None,
                    api_error: None,
                });
            }
        }
        let reply = Ok(ModelDelta::Text(TextDelta::new("OK")));
        Ok(Box::pin(futures::stream::iter([reply])))
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    sources: Sources,
    endpoint: Arc<Endpointish>,
}

impl Setup {
    fn new(profile: Value, rejects: Vec<(&'static str, u16, &'static str)>) -> Self {
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().join("config.json");
        let config = json!({"model": {"default": "p/m"}, "providers": {"p": {
            "base_url": "http://h.test/v1", "api_key_env": "K", "models": {"m": profile},
        }}});
        std::fs::write(&path, config.to_string()).expect("writes");
        let sources = Sources::new(dir.path())
            .with_user_config(path)
            .with_env("SERVO_HOME", &dir.path().display().to_string())
            .with_env("K", "k");
        let endpoint = Arc::new(Endpointish {
            rejects,
            asked: Mutex::default(),
        });
        Self {
            _dir: dir,
            sources,
            endpoint,
        }
    }

    fn config(&self) -> crate::config::Config {
        load(&self.sources, None).expect("loads")
    }

    async fn probe(&self) -> Probe {
        let config = self.config();
        let model = config.model.clone();
        let factory = Arc::new(Factory(Arc::clone(&self.endpoint)));
        ConfiguredProviders::new(config, self.sources.env.clone(), None)
            .with_factories([factory as Arc<dyn ProviderFactory>])
            .probe(&model)
            .await
            .expect("is set up")
    }

    fn asked(&self) -> Vec<Value> {
        self.endpoint.asked.lock().expect("not poisoned").clone()
    }
}

fn effort(name: &str) -> ReasoningEffort {
    name.parse().expect("a level")
}

fn subjects(probe: &Probe) -> Vec<String> {
    probe
        .asks
        .iter()
        .map(|(subject, _)| subject.to_string())
        .collect()
}

#[tokio::test]
async fn a_rejection_that_names_the_field_is_kept_and_an_acceptance_is_not() {
    let setup = Setup::new(
        json!({}),
        vec![
            ("\"max\"", 400, "reasoning_effort must be low or high"),
            ("\"xhigh\"", 400, "something else is wrong"),
            ("json_schema", 422, "response_format is not available"),
        ],
    );
    let probe = setup.probe().await;
    assert_eq!(probe.requests(), 8, "a plain one, six levels, and a schema");
    assert_eq!(
        setup.asked().len(),
        0,
        "nothing is sent before the count is known"
    );
    let report = probe.run().await.expect("runs");
    assert!(report.stopped.is_none());
    let asked = setup.asked();
    assert_eq!(asked.len(), 8);
    assert!(
        asked.iter().all(|body| body["max_completion_tokens"] == 16),
        "{asked:?}"
    );
    assert_eq!(asked[0].get("reasoning_effort"), None);

    let outcome = |name: &str| {
        let answer = report
            .answers
            .iter()
            .find(|answer| answer.subject.to_string() == name);
        answer.expect("was asked").outcome.clone()
    };
    assert_eq!(outcome("effort high"), ProbeOutcome::Accepted);
    assert!(matches!(outcome("effort max"), ProbeOutcome::Rejected(_)));
    assert!(matches!(outcome("effort xhigh"), ProbeOutcome::Unclear(_)));

    let config = setup.config();
    let profile = config.reasoning_profile(&config.model);
    assert!(!profile.knows_efforts(), "an acceptance lists no level");
    assert!(!profile.supports(&effort("max")));
    assert!(profile.supports(&effort("high")) && profile.supports(&effort("xhigh")));
    let said = profile.refusal("p", "m", &effort("max"));
    assert!(said.contains("when it was probed"), "{said}");
    assert!(said.contains("efforts"), "says what overrides it: {said}");
    assert_eq!(config.structured_output(&config.model), Some(false));
}

#[tokio::test]
async fn a_later_probe_replaces_what_an_earlier_one_found() {
    let mut setup = Setup::new(json!({}), vec![("\"max\"", 400, "bad effort")]);
    setup.probe().await.run().await.expect("runs");
    setup.endpoint = Arc::new(Endpointish::default());
    let probe = setup.probe().await;
    assert!(
        subjects(&probe).contains(&"effort max".to_owned()),
        "what was rejected is asked again"
    );
    probe.run().await.expect("runs");
    let config = setup.config();
    let profile = config.reasoning_profile(&config.model);
    assert!(profile.supports(&effort("max")));
}

#[tokio::test]
async fn a_failure_that_is_not_about_the_request_stops_the_probe() {
    let setup = Setup::new(json!({}), vec![("Reply", 401, "bad key")]);
    let report = setup.probe().await.run().await.expect("runs");
    assert!(report.stopped.is_some() && report.answers.is_empty());
    assert_eq!(setup.asked().len(), 1);

    let setup = Setup::new(
        json!({}),
        vec![
            ("\"minimal\"", 400, "bad effort"),
            ("\"medium\"", 429, "slow down"),
        ],
    );
    let report = setup.probe().await.run().await.expect("runs");
    assert!(report.stopped.is_some());
    assert_eq!(setup.asked().len(), 4);
    let config = setup.config();
    let profile = config.reasoning_profile(&config.model);
    assert!(
        !profile.supports(&effort("minimal")),
        "what was proved before it stopped is kept"
    );
}

#[tokio::test]
async fn what_is_declared_or_never_sent_is_not_asked_about() {
    let setup = Setup::new(
        json!({
            "request": {"seed": 7, "tool_choice": "auto"},
            "capabilities": {
                "reasoning": {"efforts": ["low"]},
                "request_params": ["seed", "tool_choice"],
            },
        }),
        Vec::new(),
    );
    let probe = setup.probe().await;
    assert_eq!(subjects(&probe), Vec::<String>::new());
    assert_eq!(probe.requests(), 0);
    probe.run().await.expect("runs");
    assert_eq!(setup.asked().len(), 0);

    let setup = Setup::new(
        json!({"request": {"seed": 7, "parallel_tool_calls": true}}),
        vec![("\"seed\"", 400, "Unknown parameter: seed")],
    );
    let probe = setup.probe().await;
    let asked = subjects(&probe);
    assert!(
        asked.contains(&"parallel_tool_calls".to_owned()),
        "{asked:?}"
    );
    probe.run().await.expect("runs");
    let refused = load(&setup.sources, None).expect_err("refused").to_string();
    assert!(
        refused.contains("p/m rejected seed when it was probed"),
        "{refused}"
    );
}

#[test]
fn running_out_of_room_is_an_acceptance() {
    let error = |message: &str| Error::Status {
        status: 400,
        message: message.to_owned(),
        retry_after_ms: None,
        api_error: None,
    };
    assert!(ran_out_of_room(&error(
        "Could not finish the message because max_tokens or model output limit was reached."
    )));
    assert!(!ran_out_of_room(&error("max_tokens is not supported")));
}

/// Every request that the endpoint took is billed, and no session has them.
#[tokio::test]
async fn what_a_probe_used_is_kept_outside_of_any_session() {
    let setup = Setup::new(
        json!({}),
        vec![("\"max\"", 400, "reasoning_effort must be low or high")],
    );
    let report = setup.probe().await.run().await.expect("runs");
    assert_eq!(report.unkept, None);
    let home = setup.sources.servo_home().expect("a home");
    let [usage] = servo_agent_plugin_sdk::kept::read(&home)
        .expect("it reads")
        .usage
        .try_into()
        .expect("one line");
    assert_eq!((&usage.session, &usage.folder), (&None, &None));
    assert_eq!(usage.requests.len(), setup.asked().len() - 1);
    for request in &usage.requests {
        assert_eq!(request.purpose.as_deref(), Some("probe"));
        assert!(request.estimated && request.turn.is_none());
        let used = request.usage.expect("an estimate");
        assert!(used.input_tokens > 0, "{used:?}");
    }
}
