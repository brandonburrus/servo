//! The log is the conversation, and every built-in API only writes it down. One
//! session goes through all of them, each with its real encoder, and what each was
//! sent has to come out of the log again, byte for byte.

use std::collections::VecDeque;

use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::{
    Attachment, ContextEdit, ContextOp, EventPayload, Plugin as _, PluginConfig, ProviderEndpoint,
    ProviderFactory, ProviderOpaque, ReasoningEffort, Registry,
};

use super::*;
use crate::config::{CacheMode, ReasoningProfile};
use crate::session::{ModelChoice, ResolvedProvider};
use crate::{NewSession, OpenSession, SessionStore};

/// The smallest picture there is: a signature is all that says it is one.
const PICTURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Fields that would have a server continue a conversation it kept.
const KEPT_ELSEWHERE: [&str; 5] = [
    "previous_response_id",
    "previous_interaction_id",
    "conversation",
    "cachedContent",
    "cached_content",
];

/// Every provider API this build registers, so a new one is held to this too.
fn built_in() -> Vec<Arc<dyn ProviderFactory>> {
    let mut registry = Registry::new("core");
    let config = PluginConfig::new(Map::new());
    futures::FutureExt::now_or_never(crate::CorePlugin.register(&mut registry, &config))
        .expect("nothing to wait for")
        .expect("registers");
    let contributions = registry.into_contributions();
    let factories = contributions.providers().iter();
    factories.map(|factory| factory.item_arc()).collect()
}

fn apis() -> Vec<String> {
    built_in()
        .iter()
        .map(|factory| factory.api().to_owned())
        .collect()
}

/// What `api` sends beside a thought, `length` bytes long, and beside a call.
fn signed(api: &str, name: &str, length: usize) -> (Option<Value>, Option<Value>) {
    match api {
        "chat_completions" => (None, None),
        "messages" => (Some(json!({"type": "thinking", "signature": name})), None),
        "responses" => (
            Some(json!({
                "type": "reasoning",
                "id": format!("rs_{name}"),
                "summary": [{"type": "summary_text", "text": length}],
                "encrypted_content": name,
            })),
            None,
        ),
        "generate_content" => (None, Some(json!({"thoughtSignature": name}))),
        "interactions" => (
            Some(json!({"type": "thought", "signature": name})),
            Some(json!({"type": "function_call", "signature": format!("{name}-call")})),
        ),
        other => panic!("say here how {other} signs a thought and a call"),
    }
}

fn finish(reason: &str) -> ModelDelta {
    ModelDelta::Finish {
        finish_reason: FinishReason::new(reason),
        usage: Usage::default(),
    }
}

/// The two replies of a turn on `api`: a thought and a call, then an answer.
fn turn(api: &str, name: &str) -> [Vec<ModelDelta>; 2] {
    let thought = format!("thinking about {name}");
    let (beside_thought, beside_call) = signed(api, name, thought.len());
    [
        vec![
            ModelDelta::Reasoning(
                ReasoningDelta::new(thought)
                    .with_block(Some(0))
                    .with_opaque(beside_thought.map(ProviderOpaque::new)),
            ),
            ModelDelta::ToolCall {
                index: 1,
                id: Some(CallId::from(format!("call_{name}"))),
                name: Some("bash".to_owned()),
                arguments: Some(r#"{"description":"Say it ran","command":"echo ran"}"#.to_owned()),
                opaque: beside_call.map(ProviderOpaque::new),
            },
            finish(FinishReason::TOOL_CALLS),
        ],
        vec![
            ModelDelta::Text(TextDelta::new(format!("done with {name}"))),
            finish(FinishReason::STOP),
        ],
    ]
}

/// What the test tells every provider to answer, and what they were sent.
#[derive(Default)]
struct Script {
    replies: Mutex<VecDeque<Vec<ModelDelta>>>,
    sent: Mutex<Vec<(String, Vec<u8>)>>,
}

/// A built-in provider that is answered from the script.
struct Scripted {
    api: String,
    provider: Arc<dyn Provider>,
    /// The same model behind another key, which must make no difference.
    twin: Arc<dyn Provider>,
    script: Arc<Script>,
}

#[async_trait]
impl Provider for Scripted {
    fn id(&self) -> &str {
        self.provider.id()
    }

    fn encoder_version(&self) -> u32 {
        self.provider.encoder_version()
    }

    fn encode(&self, req: &ModelRequest) -> super::super::Result<WireRequest> {
        let wire = self.provider.encode(req)?;
        for again in [&self.provider, &self.twin] {
            let same = again.encode(req)?.body == wire.body;
            assert!(same, "{} wrote one request in two ways", self.api);
        }
        Ok(wire)
    }

    async fn send(
        &self,
        wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::super::Result<BoxStream<'static, super::super::Result<ModelDelta>>> {
        let sent = (self.api.clone(), wire.body);
        self.script.sent.lock().unwrap().push(sent);
        let reply = self.script.replies.lock().unwrap().pop_front();
        let reply = reply.expect("the test scripted this request");
        Ok(Box::pin(futures::stream::iter(reply.into_iter().map(Ok))))
    }
}

/// Resolves `<api>/<model>` to that API's provider.
struct EveryApi(Arc<Script>);

impl std::fmt::Debug for EveryApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EveryApi")
    }
}

impl crate::session::Providers for EveryApi {
    fn resolve(&self, spec: &str) -> servo_agent_plugin_sdk::Result<ResolvedProvider> {
        let (api, model) = spec.split_once('/').expect("an API and a model");
        let factory = built_in()
            .into_iter()
            .find(|factory| factory.api() == api)
            .expect("built in");
        let behind = |key: &str| {
            let endpoint = ProviderEndpoint::new(api).with_api_key(Some(key.to_owned()));
            factory.create(&endpoint, model)
        };
        let caching = if crate::provider::takes_cache_markers(api) {
            CacheMode::Markers
        } else {
            CacheMode::Prefix
        };
        Ok((
            Arc::new(Scripted {
                api: api.to_owned(),
                provider: behind("one-key")?,
                twin: behind("another-key")?,
                script: Arc::clone(&self.0),
            }),
            ModelChoice {
                provider: api.to_owned(),
                model: model.to_owned(),
                api: api.to_owned(),
            },
            ReasoningProfile {
                caching,
                cache_key: true,
                max_output_tokens: Some(4096),
                default: Some(ReasoningEffort::parse("high").expect("a level")),
                ..Default::default()
            },
        ))
    }
}

struct Run {
    dir: tempfile::TempDir,
    store: SessionStore,
    open: Arc<OpenSession>,
    script: Arc<Script>,
    session: Session,
}

impl Run {
    fn on(api: &str) -> Self {
        let dir = tempfile::tempdir().expect("a temp dir");
        let store = SessionStore::at(dir.path().join("sessions"));
        let model = format!("{api}-model");
        let open = Arc::new(
            store
                .create(NewSession {
                    cwd: dir.path().display().to_string(),
                    model: model.clone(),
                    provider: api.to_owned(),
                    api: api.to_owned(),
                    servo_version: "0.0.0".to_owned(),
                })
                .expect("a session directory"),
        );
        let prompt = futures::FutureExt::now_or_never(crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        ))
        .expect("a prompt with nothing to wait for renders at once");
        open.write_blob(prompt.text().as_bytes()).expect("stored");
        let script = Arc::new(Script::default());
        let providers = Arc::new(EveryApi(Arc::clone(&script)));
        let (provider, _, reasoning) =
            crate::session::Providers::resolve(&*providers, &format!("{api}/{model}"))
                .expect("resolves");
        let mut session = Session::start(
            SessionSettings {
                session_id: open.meta().id.clone(),
                model,
                provider: api.to_owned(),
                api: api.to_owned(),
                blobs: Some(Arc::clone(&open) as Arc<dyn super::super::BlobStore>),
                providers: Some(providers),
                reasoning_effort: reasoning.default.clone(),
                reasoning,
                ..settings(dir.path())
            },
            prompt,
            provider,
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(dir.path()),
            ),
            Emitter::new(open.sink(Arc::new(DiscardEvents))),
        );
        session.set_context_policy(Arc::new(servo_agent_plugin_sdk::EditContextPolicy));
        Self {
            dir,
            store,
            open,
            script,
            session,
        }
    }

    /// One turn on `api`, named `name`, with a picture.
    async fn turn(&mut self, api: &str, name: &str) {
        self.session
            .set_model(&format!("{api}/{api}-model"))
            .await
            .expect("the model resolves");
        self.script.replies.lock().unwrap().extend(turn(api, name));
        self.session
            .send_with(
                &format!("please do {name}"),
                vec![Attachment::new(&format!("{name}.png"), PICTURE.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect("the turn runs");
    }

    fn events(&self) -> Vec<Event> {
        self.store
            .committed(&self.open.meta().id)
            .expect("the log reads")
    }

    /// The log as it is on disk, where the first message puts it.
    fn log(&self) -> Vec<u8> {
        let dir = self.store.dir(&self.open.meta().id).expect("a session");
        std::fs::read(dir.join(crate::store::EVENTS_FILE)).unwrap_or_default()
    }
}

/// Copy the files of one session, and nothing else, to another store.
fn copied(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a directory");
    for entry in std::fs::read_dir(from).expect("a directory") {
        let entry = entry.expect("an entry");
        let to = to.join(entry.file_name());
        if entry.file_type().expect("a type").is_dir() {
            copied(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).expect("copied");
        }
    }
}

/// Twice around, so each API also gets its own thinking back from a conversation
/// that the others continued, and with an edit between, which each has to follow.
#[tokio::test]
async fn one_log_holds_what_every_api_was_sent() {
    let apis = apis();
    let mut run = Run::on(&apis[0]);
    let mut asked = Vec::new();
    for lap in ["first", "second"] {
        for api in &apis {
            let before = run.log();
            let name = format!("{lap}-{api}");
            run.turn(api, &name).await;
            asked.push(format!("please do {name}"));
            assert!(run.log().starts_with(&before), "{api} changed the log");

            let sent = run.script.sent.lock().unwrap();
            for (to, body) in sent.iter().rev().take(2) {
                assert_eq!(to, api);
                let text = String::from_utf8_lossy(body);
                for asked in &asked {
                    assert!(text.contains(asked), "{api} was not sent {asked:?}");
                }
                let body: Value = serde_json::from_slice(body).expect("json");
                for field in KEPT_ELSEWHERE {
                    assert!(body.get(field).is_none(), "{api} was sent {field}");
                }
            }
        }
        let answer = run.events().into_iter().find_map(|event| {
            let EventPayload::ModelResponse {
                msg_id,
                finish_reason,
                ..
            } = event.payload
            else {
                return None;
            };
            (finish_reason.as_str() == FinishReason::STOP).then_some(msg_id)
        });
        let edit = ContextEdit::new(ContextOp::Drop, vec![answer.expect("an answer")], None);
        run.session
            .emitter()
            .commit(CommittedPayload::ContextEdit { edit });
    }

    let id = run.open.meta().id.clone();
    let elsewhere = tempfile::tempdir().expect("a temp dir");
    let store = SessionStore::at(elsewhere.path().join("sessions"));
    copied(
        &run.store.dir(&id).expect("a session"),
        &store.dir(&id).expect("a place"),
    );
    let sent = std::mem::take(&mut *run.script.sent.lock().unwrap());
    let requests: Vec<_> = store
        .committed(&id)
        .expect("the log reads")
        .into_iter()
        .filter(|event| matches!(event.payload, EventPayload::ModelRequest { .. }))
        .filter_map(|event| event.seq())
        .collect();
    assert_eq!(requests.len(), sent.len());
    assert_eq!(sent.len(), apis.len() * 4);
    for (seq, (api, body)) in requests.into_iter().zip(&sent) {
        let rebuilt = crate::replay::replay(&store, &id, seq)
            .unwrap_or_else(|error| panic!("{api}: {error}"));
        assert_eq!(&rebuilt.api, api);
        assert!(rebuilt.body == *body, "{api}: the bytes at {seq} differ");
    }

    // The second time around, each API gets its own signature again and no other's.
    for (api, body) in sent.iter().skip(apis.len() * 2).step_by(2) {
        let text = String::from_utf8_lossy(body);
        for other in &apis {
            let signature = match other.as_str() {
                "chat_completions" => continue,
                "messages" | "interactions" => format!(r#""signature":"first-{other}""#),
                "responses" => format!(r#""encrypted_content":"first-{other}""#),
                "generate_content" => format!(r#""thoughtSignature":"first-{other}""#),
                other => panic!("say here what {other} calls its signature"),
            };
            // An edit before a thought on `messages` leaves the thought out.
            let expected = other == api && api != "messages";
            assert_eq!(text.contains(&signature), expected, "{other} to {api}");
        }
    }
}

/// The conversation the log holds, without what only its provider can read.
fn conversation(run: &Run) -> Value {
    fn strip(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                fields.remove("opaque");
                fields.values_mut().for_each(strip);
            }
            Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let snapshot = crate::fold(run.events());
    let mut messages = json!(snapshot.messages);
    strip(&mut messages);
    messages
}

#[tokio::test]
async fn the_same_conversation_is_recorded_the_same_on_every_api() {
    let mut recorded = Vec::new();
    for api in apis() {
        let mut run = Run::on(&api);
        run.turn(&api, "one").await;
        run.turn(&api, "two").await;
        let here = run.dir.path().display().to_string();
        let text = conversation(&run).to_string().replace(&here, "/work");
        recorded.push((api, text));
    }
    let (first, expected) = &recorded[0];
    assert!(expected.contains("done with two"), "{expected}");
    for (api, text) in &recorded[1..] {
        assert_eq!(text, expected, "{api} against {first}");
    }
}
