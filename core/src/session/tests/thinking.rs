//! Thinking sent back over whole sessions, encoded by the real Messages encoder
//! and stored in a real log.

use std::collections::VecDeque;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    ContextEdit, ContextOp, EventPayload, ProviderEndpoint, ProviderError, ProviderFactory as _,
    ProviderOpaque,
};

use super::*;
use crate::{NewSession, OpenSession, SessionStore};

mod generate_content;
mod interactions;

type Attempt = Vec<super::super::Result<ModelDelta>>;

/// Encodes as the Messages API and answers from a script.
struct Signs {
    encoder: Arc<dyn Provider>,
    attempts: Mutex<VecDeque<Attempt>>,
    bodies: Mutex<Vec<Value>>,
}

#[async_trait]
impl Provider for Signs {
    fn id(&self) -> &str {
        "messages"
    }

    fn encoder_version(&self) -> u32 {
        self.encoder.encoder_version()
    }

    fn encode(&self, req: &ModelRequest) -> super::super::Result<WireRequest> {
        self.encoder.encode(req)
    }

    async fn send(
        &self,
        wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::super::Result<BoxStream<'static, super::super::Result<ModelDelta>>> {
        let body = serde_json::from_slice(&wire.body).expect("json");
        self.bodies.lock().unwrap().push(body);
        let attempt = self.attempts.lock().unwrap().pop_front();
        Ok(Box::pin(futures::stream::iter(
            attempt.expect("the test scripted this request"),
        )))
    }
}

/// Writes what a request marks to go back, in the shape [`Run::signatures`] reads.
/// It stands in for the encoders of the APIs whose thinking is tied to who made it.
struct WritesMarked;

#[async_trait]
impl Provider for WritesMarked {
    fn id(&self) -> &str {
        "marked"
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    fn encode(&self, req: &ModelRequest) -> super::super::Result<WireRequest> {
        let messages: Vec<Value> = req
            .replay_thinking
            .iter()
            .map(|&index| {
                let content: Vec<_> = req.messages[index]
                    .blocks()
                    .iter()
                    .filter_map(|block| block.opaque().map(|opaque| opaque.value().clone()))
                    .collect();
                json!({ "content": content })
            })
            .collect();
        let body = json!({ "messages": messages });
        Ok(WireRequest::new(serde_json::to_vec(&body).expect("json")))
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::super::Result<BoxStream<'static, super::super::Result<ModelDelta>>> {
        unreachable!("the script answers")
    }
}

struct Run {
    dir: tempfile::TempDir,
    store: SessionStore,
    open: Arc<OpenSession>,
    provider: Arc<Signs>,
    session: Session,
    shown: Keeps,
}

/// Resolves any `provider/model` to the encoder this test holds, on its API.
struct FixedModels {
    encoder: Arc<dyn Provider>,
    api: String,
    dialect: servo_agent_plugin_sdk::Dialect,
}

impl std::fmt::Debug for FixedModels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FixedModels")
            .field("api", &self.api)
            .field("dialect", &self.dialect)
            .finish_non_exhaustive()
    }
}

impl crate::session::Providers for FixedModels {
    fn resolve(
        &self,
        spec: &str,
    ) -> servo_agent_plugin_sdk::Result<crate::session::ResolvedProvider> {
        let (provider, model) = spec
            .split_once('/')
            .expect("a model is named provider/model");
        Ok((
            Arc::clone(&self.encoder),
            crate::session::ModelChoice {
                provider: provider.to_owned(),
                model: model.to_owned(),
                api: self.api.clone(),
            },
            crate::config::ReasoningProfile {
                dialect: self.dialect,
                ..Default::default()
            },
        ))
    }
}

/// The warnings the log holds.
fn warnings(run: &Run) -> Vec<(String, String, String)> {
    run.events()
        .into_iter()
        .filter_map(|event| match event.payload {
            EventPayload::Warning {
                code,
                message,
                hint,
            } => Some((code, message, hint.unwrap_or_default())),
            _ => None,
        })
        .collect()
}

fn thought(signature: &str) -> ModelDelta {
    let opaque = json!({"type": "thinking", "signature": signature});
    ModelDelta::Reasoning(
        ReasoningDelta::new(format!("thinking {signature}"))
            .with_block(Some(0))
            .with_opaque(Some(ProviderOpaque::new(opaque))),
    )
}

fn finish(reason: &str) -> ModelDelta {
    ModelDelta::Finish {
        finish_reason: FinishReason::new(reason),
        usage: Usage::default(),
    }
}

fn says(signature: &str, text: &str) -> Attempt {
    vec![
        Ok(thought(signature)),
        Ok(ModelDelta::Text(TextDelta::new(text))),
        Ok(finish(FinishReason::STOP)),
    ]
}

fn calls(signature: &str) -> Attempt {
    vec![
        Ok(thought(signature)),
        Ok(ModelDelta::ToolCall {
            index: 1,
            id: Some(CallId::from(format!("toolu_{signature}"))),
            name: Some("bash".to_owned()),
            arguments: Some(r#"{"command":"true"}"#.to_owned()),
            opaque: None,
        }),
        Ok(finish(FinishReason::TOOL_CALLS)),
    ]
}

fn rejects() -> Attempt {
    vec![Err(ProviderError::Status {
        status: 400,
        message: "Invalid `signature` in `thinking` block".to_owned(),
        retry_after_ms: None,
        code: Some("invalid_thinking".to_owned()),
        error_type: Some("invalid_request_error".to_owned()),
        param: None,
    }
    .into())]
}

fn fails_for_now() -> Attempt {
    vec![Err(ProviderError::Status {
        status: 529,
        message: "Overloaded".to_owned(),
        retry_after_ms: Some(0),
        code: None,
        error_type: Some("overloaded_error".to_owned()),
        param: None,
    }
    .into())]
}

impl Run {
    fn new(attempts: impl IntoIterator<Item = Attempt>) -> Self {
        Self::on("messages", attempts)
    }

    fn on(api: &str, attempts: impl IntoIterator<Item = Attempt>) -> Self {
        let encoder: Arc<dyn Provider> = if api == "messages" {
            let endpoint = ProviderEndpoint::new(api).with_api_key(Some("k".to_owned()));
            crate::MessagesFactory
                .create(&endpoint, "claude-opus-5-6")
                .expect("builds")
        } else {
            Arc::new(WritesMarked)
        };
        Self::encoded_by(api, encoder, attempts)
    }

    fn encoded_by(
        api: &str,
        encoder: Arc<dyn Provider>,
        attempts: impl IntoIterator<Item = Attempt>,
    ) -> Self {
        let dir = tempfile::tempdir().expect("a temp dir");
        let store = SessionStore::at(dir.path().join("sessions"));
        let open = store
            .create(NewSession {
                cwd: dir.path().display().to_string(),
                model: "claude-opus-5-6".to_owned(),
                provider: "anthropic".to_owned(),
                api: api.to_owned(),
                servo_version: "0.0.0".to_owned(),
            })
            .expect("a session directory");
        let open = Arc::new(open);
        let provider = Arc::new(Signs {
            encoder,
            attempts: Mutex::new(attempts.into_iter().collect()),
            bodies: Mutex::default(),
        });
        let shown = Keeps::default();
        let session = Session::start(
            Self::settings(&dir, &open),
            prompt(&open),
            Arc::clone(&provider) as Arc<dyn Provider>,
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(dir.path()),
            ),
            Emitter::new(open.sink(Arc::new(shown.clone()))),
        );
        Self {
            dir,
            store,
            open,
            provider,
            session,
            shown,
        }
    }

    fn settings(dir: &tempfile::TempDir, open: &Arc<OpenSession>) -> SessionSettings {
        SessionSettings {
            session_id: open.meta().id.clone(),
            model: "claude-opus-5-6".to_owned(),
            provider: "anthropic".to_owned(),
            api: open.meta().api.clone(),
            blobs: Some(Arc::clone(open) as Arc<dyn super::super::BlobStore>),
            ..settings(dir.path())
        }
    }

    /// Close the session and open it again from its log.
    fn resume(&mut self) {
        self.resume_on("anthropic", "claude-opus-5-6");
    }

    /// Close the session and open it again on another model.
    fn resume_on(&mut self, provider: &str, model: &str) {
        let mut settings = Self::settings(&self.dir, &self.open);
        settings.provider = provider.to_owned();
        settings.model = model.to_owned();
        let log = crate::recover::StoredLog::new(self.events());
        self.session = Session::resume(
            settings,
            prompt(&self.open),
            Arc::clone(&self.provider) as Arc<dyn Provider>,
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(self.dir.path()),
            ),
            Emitter::new(self.open.sink(Arc::new(self.shown.clone()))),
            &log,
            ResumeFindings::default(),
        );
    }

    /// Switch every model to the test's encoder on its API, with `dialect`.
    async fn switch_on(&mut self, spec: &str, dialect: servo_agent_plugin_sdk::Dialect) {
        let encoder: Arc<dyn Provider> = self.provider.clone();
        let api = self.session.settings.api.clone();
        self.session.settings.providers = Some(Arc::new(FixedModels {
            encoder,
            api,
            dialect,
        }));
        self.session
            .set_model(spec)
            .await
            .expect("the model resolves");
    }

    async fn say(&mut self, text: &str) -> super::super::Turn {
        self.session
            .send(text, &CancellationToken::new())
            .await
            .expect("the turn runs")
    }

    async fn fails(&mut self, text: &str) {
        self.session
            .send(text, &CancellationToken::new())
            .await
            .expect_err("the turn fails");
    }

    fn events(&self) -> Vec<Event> {
        self.store
            .committed(&self.open.meta().id)
            .expect("the log reads")
    }

    fn replies(&self) -> Vec<MsgId> {
        self.events()
            .into_iter()
            .filter_map(|event| match event.payload {
                EventPayload::ModelResponse { msg_id, .. } => Some(msg_id),
                _ => None,
            })
            .collect()
    }

    /// The signatures each request carried. Every request is also rebuilt from
    /// the log, which has to give the bytes that were sent.
    fn signatures(&self) -> Vec<Vec<String>> {
        for event in self.events() {
            if let EventPayload::ModelRequest {
                thinking_digest, ..
            } = &event.payload
                && thinking_digest.is_some()
            {
                let seq = event.seq().expect("a committed event");
                crate::replay::replay(&self.store, &self.open.meta().id, seq).expect("rebuilds");
            }
        }
        let bodies = self.provider.bodies.lock().unwrap();
        bodies
            .iter()
            .map(|body| {
                body["messages"]
                    .as_array()
                    .expect("messages")
                    .iter()
                    .flat_map(|message| message["content"].as_array().expect("blocks"))
                    .filter_map(|block| block["signature"].as_str().map(str::to_owned))
                    .collect()
            })
            .collect()
    }
}

fn prompt(open: &OpenSession) -> crate::prompt::Prompt {
    let prompt = futures::FutureExt::now_or_never(crate::prompt::render(
        &PromptEnv::new("linux", "x86_64", "."),
        &servo_agent_plugin_sdk::Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    ))
    .expect("a prompt with nothing to wait for renders at once");
    open.write_blob(prompt.text().as_bytes()).expect("stored");
    prompt
}

#[tokio::test]
async fn thinking_goes_back_through_a_tool_loop_the_next_turn_and_a_resume() {
    let mut run = Run::new([
        calls("a"),
        says("b", "done"),
        says("c", "ok"),
        says("d", "ok"),
    ]);
    run.say("go").await;
    run.say("more").await;
    run.resume();
    run.say("again").await;
    assert_eq!(
        run.signatures(),
        [vec![], vec!["a"], vec!["a", "b"], vec!["a", "b", "c"]]
    );
}

#[tokio::test]
async fn a_context_edit_drops_only_the_thinking_after_it() {
    let mut run = Run::new(["a", "b", "c", "d"].map(|name| says(name, name)));
    run.session
        .set_context_policy(Arc::new(servo_agent_plugin_sdk::EditContextPolicy));
    run.say("one").await;
    run.say("two").await;
    let edit = ContextEdit::new(ContextOp::Drop, vec![run.replies()[0].clone()], None);
    run.session
        .emitter()
        .commit(CommittedPayload::ContextEdit { edit });
    run.say("three").await;
    run.say("four").await;
    assert_eq!(
        run.signatures(),
        [vec![], vec!["a"], vec![], vec!["c"]],
        "what followed the dropped reply was made from it"
    );
}

#[tokio::test]
async fn a_rejected_signature_is_answered_by_sending_once_more_without_thinking() {
    let mut run = Run::new([
        says("a", "one"),
        rejects(),
        says("b", "two"),
        says("c", "three"),
        says("d", "four"),
    ]);
    run.say("one").await;
    run.say("two").await;
    run.say("three").await;
    run.resume();
    run.say("four").await;
    assert_eq!(
        run.signatures(),
        [vec![], vec!["a"], vec![], vec!["b"], vec!["b", "c"]]
    );
    let events = run.events();
    let refused = events
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::ModelRequest { req_id, .. } => Some(req_id.clone()),
            _ => None,
        })
        .nth(1);
    let dropped: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::ThinkingDropped { req_id, through } => {
                Some((req_id.clone(), through.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(dropped, [(refused.unwrap(), run.replies()[0].clone())]);
    let retries = events
        .iter()
        .filter(|event| matches!(event.payload, EventPayload::ModelRetry { attempt: 1, .. }))
        .count();
    assert_eq!(retries, 1);
}

#[tokio::test]
async fn attempts_are_counted_on_through_a_rejected_signature() {
    let mut run = Run::new([
        says("a", "one"),
        fails_for_now(),
        rejects(),
        fails_for_now(),
        says("b", "two"),
    ]);
    run.say("one").await;
    run.say("two").await;
    let attempts: Vec<_> = run
        .events()
        .iter()
        .filter_map(|event| match event.payload {
            EventPayload::ModelRetry {
                attempt,
                max_attempts,
                ..
            } => Some((attempt, max_attempts.unwrap())),
            _ => None,
        })
        .collect();
    // The send without thinking gets every attempt again, on top of the two spent.
    let policy = crate::retry::RetryPolicy::default().max_attempts;
    assert_eq!(attempts, [(1, policy), (2, policy + 2), (3, policy + 2)]);
}

/// With no thinking in the request there is nothing to leave out, so sending it
/// again would only be refused again.
#[tokio::test]
async fn a_rejection_of_a_request_without_thinking_ends_the_turn() {
    let mut run = Run::new([rejects()]);
    run.fails("one").await;
    assert_eq!(run.signatures().len(), 1);
    let mut run = Run::new([says("a", "one"), rejects(), rejects()]);
    run.say("one").await;
    run.fails("two").await;
    assert_eq!(run.signatures(), [vec![], vec!["a"], vec![]]);
}

#[tokio::test]
async fn a_reply_the_redaction_changed_never_sends_its_thinking() {
    let mut run = Run::new([
        says("a", "the key is session-secret"),
        says("b", "two"),
        says("c", "three"),
    ]);
    run.session.set_redaction(test_redaction());
    run.say("one").await;
    run.say("two").await;
    run.say("three").await;
    assert_eq!(run.signatures(), [vec![], vec![], vec!["b"]]);
    let log = serde_json::to_string(&run.events()).expect("json");
    assert!(!log.contains(r#""signature":"a""#), "{log}");
}

#[tokio::test]
async fn another_providers_reply_is_sent_without_its_thinking() {
    let mut run = Run::new(["a", "x", "b", "c"].map(|name| says(name, name)));
    run.say("one").await;
    run.session.settings.provider = "work".to_owned();
    run.say("two").await;
    run.session.settings.provider = "anthropic".to_owned();
    run.say("three").await;
    run.say("four").await;
    assert_eq!(
        run.signatures(),
        [vec![], vec![], vec!["a"], vec!["a", "b"]]
    );
}

#[tokio::test]
async fn a_reply_cut_off_before_its_signature_is_sent_without_its_thinking() {
    let cut_off = vec![
        Ok(ModelDelta::Reasoning(
            ReasoningDelta::new("hm").with_block(Some(0)),
        )),
        Err(super::super::Error::Other("cut".to_owned())),
    ];
    let mut run = Run::new([cut_off, says("b", "two"), says("c", "three")]);
    run.fails("one").await;
    run.say("two").await;
    run.say("three").await;
    assert_eq!(run.signatures(), [vec![], vec![], vec!["b"]]);
}

#[tokio::test]
async fn an_api_that_does_not_sign_thinking_records_no_digest() {
    let mut run = Run::new([says("a", "one"), says("b", "two")]);
    run.session.settings.api = "chat_completions".to_owned();
    run.say("one").await;
    run.say("two").await;
    assert_eq!(run.signatures(), [[""; 0], [""; 0]]);
    let digests = run
        .events()
        .iter()
        .filter(|event| {
            matches!(
                event.payload,
                EventPayload::ModelRequest {
                    thinking_digest: Some(_),
                    ..
                }
            )
        })
        .count();
    assert_eq!(digests, 0);
}

/// The limit and the lifetime are recorded beside the request, so it can be built
/// again after the config or the catalog has changed.
#[tokio::test]
async fn a_request_states_its_output_limit_and_its_cache_lifetime_only_with_markers() {
    let mut run = Run::new([says("a", "one"), says("b", "two")]);
    let profile = &mut run.session.settings.reasoning;
    profile.max_output_tokens = Some(64_000);
    profile.cache_ttl = Some(servo_agent_plugin_sdk::CacheTtl::OneHour);
    profile.caching = crate::config::CacheMode::Markers;
    run.say("one").await;
    run.session.settings.reasoning.caching = crate::config::CacheMode::None;
    run.say("two").await;
    assert_eq!(run.signatures().len(), 2);
    let bodies = run.provider.bodies.lock().unwrap();
    assert_eq!(bodies[0]["max_tokens"], 64_000);
    assert_eq!(bodies[0]["cache_control"]["ttl"], "1h");
    assert!(!bodies[1].to_string().contains("ttl"), "{}", bodies[1]);
}

/// What a compaction commits. The summary stands where the thinking's own
/// conversation was, so only what came after it is still valid.
#[tokio::test]
async fn a_compaction_drops_the_thinking_made_from_what_it_replaced() {
    let mut run = Run::new(["a", "b", "c", "d"].map(|name| says(name, name)));
    run.session
        .set_context_policy(Arc::new(servo_agent_plugin_sdk::EditContextPolicy));
    run.say("one").await;
    run.say("two").await;
    let edit = ContextEdit::new(
        ContextOp::Summarize,
        vec![run.replies()[0].clone()],
        Some("it said a".to_owned()),
    );
    run.session
        .emitter()
        .commit(CommittedPayload::ContextEdit { edit });
    run.say("three").await;
    run.say("four").await;
    assert_eq!(run.signatures(), [vec![], vec!["a"], vec![], vec!["c"]]);
}

#[tokio::test]
async fn a_reload_that_changes_the_prompt_drops_all_the_thinking_before_it() {
    let mut run = Run::new(["a", "b", "c"].map(|name| says(name, name)));
    run.say("one").await;
    let changed = reload_prompt("another prompt");
    run.open
        .write_blob(changed.text().as_bytes())
        .expect("stored");
    let provider = Arc::clone(&run.provider);
    let cwd = run.dir.path().to_path_buf();
    run.session
        .set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&cwd, changed.clone());
            fresh.api = "messages".to_owned();
            fresh.provider = Arc::clone(&provider) as Arc<dyn Provider>;
            fresh.context_policy = Arc::new(servo_agent_plugin_sdk::IdentityContextPolicy);
            Ok(fresh)
        })));
    run.session.reload().await.expect("the reload succeeds");
    run.say("two").await;
    run.say("three").await;
    assert_eq!(run.signatures(), [vec![], vec![], vec!["b"]]);
}

/// The hook runs on every request, so what it changes is the same each time and
/// only the replies from before it was there lose their thinking.
#[tokio::test]
async fn a_request_hook_drops_only_the_thinking_made_without_it() {
    let mut run = Run::new(["a", "b", "c"].map(|name| says(name, name)));
    run.say("one").await;
    run.session.settings.hooks = vec![pointed(
        "adds",
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        |event: &mut TestEvent<'_>| {
            let TestEvent::ModelRequest { request } = event else {
                panic!("asked at another point");
            };
            request.system_prompt.push_str(" Be brief.");
            // The session decides this, whatever a hook asks for.
            request.replay_thinking.insert(1);
            Ok(TestOutcome::Continue)
        },
    )];
    run.session.hooks = super::super::chain_for(
        &run.session.settings,
        &run.session.shell,
        run.session.emitter.clone(),
    );
    run.say("two").await;
    run.say("three").await;
    assert_eq!(run.signatures(), [vec![], vec![], vec!["b"]]);
}

#[tokio::test]
async fn a_secret_learned_later_drops_the_thinking_after_the_place_it_was_in() {
    let mut run = Run::new(["a", "b", "c", "d"].map(|name| says(name, name)));
    let redaction = test_redaction();
    run.session.set_redaction(redaction.clone());
    run.say("one").await;
    run.say("the word is swordfish").await;
    redaction.add_seeds(["swordfish"]);
    run.say("three").await;
    run.say("four").await;
    assert_eq!(
        run.signatures(),
        [vec![], vec!["a"], vec!["a"], vec!["a", "c"]]
    );
}

/// The APIs that ask who made a thought, not what came before it.
const BY_PRODUCER: [&str; 3] = ["responses", "generate_content", "interactions"];

#[tokio::test]
async fn thinking_tied_to_its_producer_survives_a_tool_loop_an_edit_and_a_resume() {
    for api in BY_PRODUCER {
        let mut run = Run::on(
            api,
            [
                calls("a"),
                says("b", "b"),
                says("c", "c"),
                says("d", "d"),
                says("e", "e"),
            ],
        );
        run.session
            .set_context_policy(Arc::new(servo_agent_plugin_sdk::EditContextPolicy));
        run.say("one").await;
        run.say("two").await;
        let edit = ContextEdit::new(ContextOp::Drop, vec![run.replies()[1].clone()], None);
        run.session
            .emitter()
            .commit(CommittedPayload::ContextEdit { edit });
        run.say("three").await;
        run.resume();
        run.session
            .set_context_policy(Arc::new(servo_agent_plugin_sdk::EditContextPolicy));
        run.say("four").await;
        assert_eq!(
            run.signatures(),
            [
                vec![],
                vec!["a"],
                vec!["a", "b"],
                vec!["a", "c"],
                vec!["a", "c", "d"]
            ],
            "{api}"
        );
        let digests = run.events().iter().any(|event| {
            matches!(
                event.payload,
                EventPayload::ModelRequest {
                    thinking_digest: Some(_),
                    ..
                }
            )
        });
        assert!(!digests, "{api} needs none");
    }
}

#[tokio::test]
async fn a_switch_of_model_leaves_thinking_out_only_where_the_model_has_to_match() {
    for (api, on_the_other, back) in [
        ("responses", vec![], vec!["a"]),
        ("generate_content", vec![], vec!["a"]),
        ("interactions", vec!["a"], vec!["a", "b"]),
    ] {
        let mut run = Run::on(api, ["a", "b", "c"].map(|name| says(name, name)));
        run.say("one").await;
        run.session.settings.model = "another".to_owned();
        run.say("two").await;
        run.session.settings.model = "claude-opus-5-6".to_owned();
        run.say("three").await;
        assert_eq!(run.signatures(), [vec![], on_the_other, back], "{api}");
    }
}

#[tokio::test]
async fn thinking_never_goes_to_another_provider_entry_or_api() {
    for api in BY_PRODUCER {
        let mut run = Run::on(api, ["a", "b", "c", "d"].map(|name| says(name, name)));
        run.say("one").await;
        run.session.settings.provider = "work".to_owned();
        run.say("two").await;
        run.session.settings.provider = "anthropic".to_owned();
        run.session.settings.api = "chat_completions".to_owned();
        run.say("three").await;
        run.session.settings.api = api.to_owned();
        run.say("four").await;
        assert_eq!(
            run.signatures(),
            [vec![], vec![], vec![], vec!["a"]],
            "{api}"
        );
    }
}

#[tokio::test]
async fn a_secret_learned_later_leaves_out_only_the_reply_that_said_it() {
    for api in BY_PRODUCER {
        let mut run = Run::on(
            api,
            [
                says("a", "the word is swordfish"),
                says("b", "b"),
                says("c", "c"),
            ],
        );
        let redaction = test_redaction();
        run.session.set_redaction(redaction.clone());
        run.say("one").await;
        run.say("two").await;
        redaction.add_seeds(["swordfish"]);
        run.say("three").await;
        assert_eq!(run.signatures(), [vec![], vec!["a"], vec!["b"]], "{api}");
    }
}

#[tokio::test]
async fn a_rejection_drops_the_thinking_of_every_producer_rule_too() {
    for api in BY_PRODUCER {
        let mut run = Run::on(
            api,
            [says("a", "a"), rejects(), says("b", "b"), says("c", "c")],
        );
        run.say("one").await;
        run.say("two").await;
        run.resume();
        run.say("three").await;
        assert_eq!(
            run.signatures(),
            [vec![], vec!["a"], vec![], vec!["b"]],
            "{api}"
        );
    }
}

/// A signature on a reply's text or call vouches for words the redaction changed.
/// A `phase` on `responses` vouches for nothing and has to go back.
#[tokio::test]
async fn a_redacted_reply_keeps_only_provider_data_that_signs_nothing() {
    let data = |name: &str| Some(ProviderOpaque::new(json!({ "signature": name })));
    let reply = |word: &str| {
        vec![
            Ok(thought("thought")),
            Ok(ModelDelta::Text(
                TextDelta::new(format!("it is {word}"))
                    .with_block(Some(1))
                    .with_opaque(data("text")),
            )),
            Ok(ModelDelta::ToolCall {
                index: 2,
                id: Some(CallId::from("call_1")),
                name: Some("bash".to_owned()),
                arguments: Some(r#"{"command":"true"}"#.to_owned()),
                opaque: data("call"),
            }),
            Ok(finish(FinishReason::TOOL_CALLS)),
        ]
    };
    for (api, kept) in [
        ("messages", vec![]),
        ("responses", vec!["text"]),
        ("generate_content", vec![]),
        ("interactions", vec![]),
        ("chat_completions", vec!["thought", "text", "call"]),
    ] {
        for (word, expected) in [
            ("session-secret", kept),
            ("nothing", vec!["thought", "text", "call"]),
        ] {
            let mut run = Run::on(api, [reply(word), says("b", "b")]);
            run.session.set_redaction(test_redaction());
            run.say("one").await;
            let recorded = run
                .events()
                .into_iter()
                .find_map(|event| match event.payload {
                    EventPayload::ModelResponse { blocks, .. } => Some(blocks),
                    _ => None,
                })
                .expect("a reply");
            let signatures: Vec<_> = recorded
                .iter()
                .filter_map(|block| block.opaque()?.value()["signature"].as_str())
                .collect();
            assert_eq!(signatures, expected, "{api} said {word}");
        }
    }
}

/// The real Responses encoder over a tool loop, a secret learned later, a switch of
/// model and back, and a resume. Every request is then rebuilt from the log.
#[tokio::test]
async fn a_responses_session_sends_each_thought_back_before_what_it_led_to() {
    let thinks = |name: &str| {
        let item = json!({"type": "reasoning", "id": name, "encrypted_content": name,
            "summary": [{"type": "summary_text", "text": 2}]});
        Ok(ModelDelta::Reasoning(
            ReasoningDelta::new("hm")
                .with_block(Some(0))
                .with_opaque(Some(ProviderOpaque::new(item))),
        ))
    };
    let tells = |text: &str, phase: &str| {
        Ok(ModelDelta::Text(
            TextDelta::new(text)
                .with_block(Some(1))
                .with_opaque(Some(ProviderOpaque::new(json!({ "phase": phase })))),
        ))
    };
    let answers = |name: &str, text: &str| {
        vec![
            thinks(name),
            tells(text, "final_answer"),
            Ok(finish(FinishReason::STOP)),
        ]
    };
    let endpoint = ProviderEndpoint::new("responses").with_api_key(Some("k".to_owned()));
    let encoder = crate::ResponsesFactory
        .create(&endpoint, "claude-opus-5-6")
        .expect("builds");
    let mut run = Run::encoded_by(
        "responses",
        encoder,
        [
            vec![
                thinks("a"),
                tells("looking", "commentary"),
                Ok(ModelDelta::ToolCall {
                    index: 2,
                    id: Some(CallId::from("call_1")),
                    name: Some("bash".to_owned()),
                    arguments: Some(r#"{"command":"true"}"#.to_owned()),
                    opaque: None,
                }),
                Ok(finish(FinishReason::TOOL_CALLS)),
            ],
            answers("b", "the word is swordfish"),
            answers("c", "c"),
            answers("d", "d"),
            answers("e", "e"),
        ],
    );
    let redaction = test_redaction();
    run.session.set_redaction(redaction.clone());
    run.say("one").await;
    redaction.add_seeds(["swordfish"]);
    run.say("two").await;
    run.session.settings.model = "another".to_owned();
    run.say("three").await;
    run.session.settings.model = "claude-opus-5-6".to_owned();
    run.resume();
    run.session.set_redaction(redaction);
    run.say("four").await;

    let sent: Vec<String> = run
        .provider
        .bodies
        .lock()
        .unwrap()
        .iter()
        .map(|body| {
            let items = body["input"].as_array().expect("items");
            items
                .iter()
                .skip(1)
                .map(|item| match item["type"].as_str().expect("a type") {
                    "reasoning" => format!("<{}>", item["id"].as_str().expect("an id")),
                    "function_call" => "call".to_owned(),
                    "function_call_output" => "output".to_owned(),
                    _ => item["phase"].as_str().unwrap_or("user").to_owned(),
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    let first = "user <a> commentary call output";
    let first_unread = "user commentary call output";
    assert_eq!(
        sent,
        [
            "user".to_owned(),
            first.to_owned(),
            format!("{first} final_answer user"),
            format!("{first_unread} final_answer user final_answer user"),
            format!("{first} final_answer user <c> final_answer user final_answer user"),
        ]
    );
    let requests: Vec<_> = run
        .events()
        .iter()
        .filter(|event| matches!(event.payload, EventPayload::ModelRequest { .. }))
        .filter_map(Event::seq)
        .collect();
    assert_eq!(requests.len(), 5);
    // Not the fourth: this provider writes one model's name, whatever the session says.
    for seq in [requests[0], requests[1], requests[2], requests[4]] {
        crate::replay::replay(&run.store, &run.open.meta().id, seq).expect("rebuilds");
    }
}

/// An endpoint can repeat a thought in the data that goes with it, where the words
/// themselves are redacted and the data is not.
#[tokio::test]
async fn provider_data_with_a_secret_in_it_is_neither_shown_nor_recorded() {
    for api in ["messages", "responses", "generate_content", "interactions"] {
        let mut run = Run::on(
            api,
            [
                says("holds session-secret", "a"),
                says("b", "b"),
                says("c", "c"),
            ],
        );
        run.session.set_redaction(test_redaction());
        run.say("one").await;
        run.say("two").await;
        run.say("three").await;
        assert_eq!(run.signatures(), [vec![], vec![], vec!["b"]], "{api}");
        let shown = serde_json::to_string(&run.shown.events()).expect("events are json");
        assert!(shown.contains(r#""signature":"b""#), "{api}: {shown}");
        assert!(!shown.contains("session-secret"), "{api}: {shown}");
    }
}

/// What a switch leaves out is said once, when it happens, and a switch whose
/// new model still reads every earlier thought says nothing.
#[tokio::test]
async fn a_switch_says_once_what_thinking_it_leaves_out() {
    for (api, target, kept) in [
        ("messages", "anthropic/another", true),
        ("messages", "work/claude-opus-5-6", false),
        ("responses", "anthropic/another", false),
        ("responses", "work/claude-opus-5-6", false),
        ("generate_content", "anthropic/another", false),
        ("generate_content", "work/claude-opus-5-6", false),
        ("interactions", "anthropic/another", true),
        ("interactions", "work/claude-opus-5-6", false),
        ("chat_completions", "anthropic/another", true),
    ] {
        let mut run = Run::on(api, ["a", "b", "c"].map(|name| says(name, name)));
        run.say("one").await;
        run.switch_on(target, servo_agent_plugin_sdk::Dialect::default())
            .await;
        let said = warnings(&run);
        assert_eq!(
            said.len(),
            usize::from(!kept),
            "{api} -> {target}: {said:?}"
        );
        if let [(code, message, hint)] = said.as_slice() {
            assert_eq!(code, "thinking_omitted", "{api} -> {target}");
            assert!(message.contains("earlier thinking"), "{message}");
            assert!(message.contains("not being sent"), "{message}");
            let (provider, model) = target.split_once('/').expect("provider/model");
            assert!(
                message.contains(provider),
                "it names the provider: {message}"
            );
            assert!(message.contains(model), "it names the model: {message}");
            assert!(!hint.is_empty(), "{api} -> {target}");
        }
        run.say("two").await;
        assert_eq!(
            warnings(&run).len(),
            usize::from(!kept),
            "one warning per switch: {api} -> {target}"
        );
    }
}

/// No earlier thought means nothing was left out.
#[tokio::test]
async fn a_switch_without_earlier_thinking_says_nothing() {
    let plain = || {
        vec![
            Ok(ModelDelta::Text(TextDelta::new("plain"))),
            Ok(finish(FinishReason::STOP)),
        ]
    };
    let mut run = Run::on("responses", [plain(), plain()]);
    run.say("one").await;
    run.switch_on(
        "anthropic/another",
        servo_agent_plugin_sdk::Dialect::default(),
    )
    .await;
    assert!(warnings(&run).is_empty());
    run.say("two").await;
    assert!(warnings(&run).is_empty());
}

/// Switching back sends the old model's thinking again, and says so only for
/// what it leaves out.
#[tokio::test]
async fn switching_back_sends_earlier_thinking_again() {
    let mut run = Run::on(
        "responses",
        [
            says("a", "one"),
            says("b", "two"),
            says("c", "three"),
            says("d", "four"),
        ],
    );
    run.say("one").await;
    run.switch_on(
        "anthropic/another",
        servo_agent_plugin_sdk::Dialect::default(),
    )
    .await;
    assert_eq!(warnings(&run).len(), 1);
    run.say("two").await;
    run.switch_on(
        "anthropic/claude-opus-5-6",
        servo_agent_plugin_sdk::Dialect::default(),
    )
    .await;
    assert_eq!(
        warnings(&run).len(),
        2,
        "the other model's thinking is left out now"
    );
    run.say("three").await;
    assert_eq!(run.signatures(), [vec![], vec![], vec!["a"]]);

    let plain = || {
        vec![
            Ok(ModelDelta::Text(TextDelta::new("plain"))),
            Ok(finish(FinishReason::STOP)),
        ]
    };
    let mut quiet = Run::on("responses", [says("a", "one"), plain(), says("c", "three")]);
    quiet.say("one").await;
    quiet
        .switch_on(
            "anthropic/another",
            servo_agent_plugin_sdk::Dialect::default(),
        )
        .await;
    assert_eq!(warnings(&quiet).len(), 1);
    quiet.say("two").await;
    quiet
        .switch_on(
            "anthropic/claude-opus-5-6",
            servo_agent_plugin_sdk::Dialect::default(),
        )
        .await;
    assert_eq!(
        warnings(&quiet).len(),
        1,
        "nothing was made by the other model to leave out"
    );
    quiet.say("three").await;
    assert_eq!(quiet.signatures(), [vec![], vec![], vec!["a"]]);
}

/// What an edit takes out after a switch is not what the switch left out.
#[tokio::test]
async fn an_edit_after_a_switch_that_keeps_thinking_is_not_the_switch_leaving_it_out() {
    for api in ["messages", "interactions", "chat_completions"] {
        let mut run = Run::on(api, ["a", "b", "c"].map(|name| says(name, name)));
        run.session
            .set_context_policy(Arc::new(servo_agent_plugin_sdk::EditContextPolicy));
        run.say("one").await;
        run.say("two").await;
        run.switch_on(
            "anthropic/another",
            servo_agent_plugin_sdk::Dialect::default(),
        )
        .await;
        let edit = ContextEdit::new(ContextOp::Drop, vec![run.replies()[0].clone()], None);
        run.session
            .emitter()
            .commit(CommittedPayload::ContextEdit { edit });
        run.say("three").await;
        assert!(warnings(&run).is_empty(), "{api}: {:?}", warnings(&run));
    }
}

/// A model switch that changes the dialect or a hook changes the prompt is
/// still said once, on the first request that leaves thinking out.
#[tokio::test]
async fn a_hook_that_changes_the_prompt_on_a_switch_says_once_what_it_leaves_out() {
    let mut run = Run::new([says("a", "one"), says("b", "two"), says("c", "three")]);
    run.say("one").await;
    run.session.settings.hooks = vec![pointed(
        "note",
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        |event: &mut TestEvent<'_>| {
            let TestEvent::ModelRequest { request } = event else {
                panic!("asked at another point");
            };
            request.system_prompt.push_str(" A note naming the model.");
            Ok(TestOutcome::Continue)
        },
    )];
    run.session.hooks = super::super::chain_for(
        &run.session.settings,
        &run.session.shell,
        run.session.emitter.clone(),
    );
    run.switch_on(
        "anthropic/another",
        servo_agent_plugin_sdk::Dialect::default(),
    )
    .await;
    assert!(
        warnings(&run).is_empty(),
        "the preview keeps every earlier thought"
    );
    run.say("two").await;
    assert_eq!(warnings(&run).len(), 1);
    assert_eq!(warnings(&run)[0].0, "thinking_omitted");
    run.say("three").await;
    assert_eq!(warnings(&run).len(), 1, "said once for the switch");
}

/// A Chat Completions switch whose new dialect stops echoing says so; one whose
/// dialect still echoes does not.
#[tokio::test]
async fn a_chat_completions_switch_says_when_its_echo_stops() {
    for (echo, warned) in [
        (servo_agent_plugin_sdk::ReasoningEcho::None, true),
        (servo_agent_plugin_sdk::ReasoningEcho::Undeclared, false),
    ] {
        let mut run = Run::on("chat_completions", [says("a", "one"), says("b", "two")]);
        run.say("one").await;
        let dialect = servo_agent_plugin_sdk::Dialect::default().with_reasoning_echo(echo);
        run.switch_on("anthropic/another", dialect).await;
        assert_eq!(warnings(&run).len(), usize::from(warned), "{echo:?}");
        run.say("two").await;
        assert_eq!(warnings(&run).len(), usize::from(warned), "{echo:?}");
    }
}

/// Resuming on another model is a switch too, and says what it leaves out.
#[tokio::test]
async fn resuming_on_another_model_says_once_what_it_leaves_out() {
    let mut run = Run::on(
        "responses",
        [says("a", "one"), says("b", "two"), says("c", "three")],
    );
    run.say("one").await;
    run.resume_on("anthropic", "another");
    assert_eq!(warnings(&run).len(), 1);
    run.say("two").await;
    assert_eq!(warnings(&run).len(), 1);
    let none: Vec<String> = Vec::new();
    assert_eq!(run.signatures(), [none.clone(), none]);
}
