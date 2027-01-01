use servo_agent_plugin_sdk::TextDelta;
use servo_agent_plugin_sdk::json::sorted;
use std::collections::BTreeMap;
use std::error::Error as _;
use std::fs;
use std::sync::Arc;

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{
    CallId, CommittedPayload, ContentPart, FinishReason, ModelDelta, Provider, ReqId, TurnId,
    Usage, WireRequest,
};

use super::*;
use crate::events::{DiscardEvents, Emitter};
use crate::fold::tool_result_text;
use crate::provider::{ChatCompletions, SUPPORTED_ENCODER_VERSIONS, encode_body_at};
use crate::retry::RetryPolicy;
use crate::session::{Session, SessionSettings};
use crate::store::{BLOBS_DIR, EVENTS_FILE, NewSession};

const PROMPT: &str = "You are servo.";
const MODEL: &str = "scenario";

/// The encoder a session would have used, with no endpoint behind it.
fn encoder() -> ChatCompletions {
    let endpoint = crate::Endpoint {
        api: crate::DEFAULT_API.to_owned(),
        base_url: "http://127.0.0.1:1/v1".to_owned(),
        key: crate::KeySource::Env("SERVO_TEST_KEY".to_owned()),
        extra_body: Map::new(),
        headers: BTreeMap::new(),
    };
    ChatCompletions::with_key(&endpoint, MODEL, "sk-test").expect("the client builds offline")
}

/// Everything a `model.request` record says, with the fields a test leaves
/// alone filled in the way the loop fills them in.
struct Recipe {
    prompt: String,
    messages: Vec<Message>,
    tools: Vec<ToolDefinition>,
    cited: Vec<String>,
    params: Map<String, Value>,
    reasoning_effort: Option<servo_agent_plugin_sdk::ReasoningEffort>,
    cache_markers: bool,
    dialect: servo_agent_plugin_sdk::Dialect,
    sha: Option<Sha256Hex>,
    len: Option<u64>,
    api: String,
    encoder_version: u32,
    prompt_hash: Option<Sha256Hex>,
    /// Store the sent messages in a blob and cite it, the way the loop records
    /// a list a `ModelRequest` hook rewrote.
    messages_blob: bool,
    /// The blob instead, when it holds only what differs.
    changes: Option<Vec<u8>>,
    /// Store the sent tools in a blob and cite it.
    tools_blob: bool,
}

impl Recipe {
    fn new(prompt: &str, messages: Vec<Message>, cited: &[&str]) -> Self {
        Self {
            prompt: prompt.to_owned(),
            messages,
            tools: uncited_tools(),
            cited: cited.iter().map(|id| (*id).to_owned()).collect(),
            params: Map::new(),
            reasoning_effort: None,
            cache_markers: false,
            dialect: servo_agent_plugin_sdk::Dialect::default(),
            sha: None,
            len: None,
            api: crate::DEFAULT_API.to_owned(),
            encoder_version: encoder().encoder_version(),
            prompt_hash: None,
            messages_blob: false,
            changes: None,
            tools_blob: false,
        }
    }
}

/// A session with a prompt blob and `session.created`, and the emitter that
/// keeps its log open, so the lock is held while a replay reads it.
struct Seeded {
    _home: tempfile::TempDir,
    store: SessionStore,
    id: SessionId,
    emitter: Emitter,
}

impl Seeded {
    fn new() -> Self {
        let home = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::at(home.path().join("sessions"));
        let open = Arc::new(
            store
                .create(NewSession {
                    cwd: "/work".to_owned(),
                    model: MODEL.to_owned(),
                    provider: "test".to_owned(),
                    api: crate::DEFAULT_API.to_owned(),
                    servo_version: "0.0.0".to_owned(),
                })
                .expect("create"),
        );
        let id = open.meta().id.clone();
        let prompt_hash = sha256_hex(PROMPT.as_bytes());
        let emitter = Emitter::new(open.sink(Arc::new(DiscardEvents)));
        emitter.commit(CommittedPayload::SessionCreated {
            system_prompt_layout: None,
            schema_version: 1,
            session_id: id.clone(),
            parent_id: None,
            depth: 0,
            cwd: "/work".to_owned(),
            model: MODEL.to_owned(),
            provider: "test".to_owned(),
            api: crate::DEFAULT_API.to_owned(),
            executor: "none".to_owned(),
            servo_version: "0.0.0".to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: prompt_hash.clone(),
            system_prompt_blob: BlobRef::new(format!("sha256:{prompt_hash}")),
            reasoning_effort: None,
            forked_from: None,
            automation: None,
            purpose: None,
            handed_off_from: None,
            source: None,
            chat: false,
        });
        open.write_blob(PROMPT.as_bytes()).expect("the prompt");
        Self {
            _home: home,
            store,
            id,
            emitter,
        }
    }

    fn dir(&self) -> PathBuf {
        self.store.dir(&self.id).expect("a session path")
    }

    fn say(&self, msg_id: &str, text: &str) {
        self.say_parts(
            msg_id,
            vec![ContentPart::Text {
                text: text.to_owned(),
            }],
        );
    }

    fn say_parts(&self, msg_id: &str, content: Vec<ContentPart>) {
        self.emitter.commit(CommittedPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from(msg_id),
            content,
            steered: false,
            queue_id: None,
        });
    }

    fn answer(&self, msg_id: &str, text: &str) {
        self.emitter.commit(CommittedPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from(msg_id),
            blocks: {
                let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
                if let Some(reasoning) = None::<String>
                    && !reasoning.is_empty()
                {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                        reasoning, None,
                    ));
                }
                let text = text.to_owned();
                if !text.is_empty() {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
                }
                blocks.extend(
                    (Vec::<servo_agent_plugin_sdk::ToolCall>::new())
                        .into_iter()
                        .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
                );
                blocks
            },
            thought_ms: None,
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 1,
            reply_blob: Some(BlobRef::new("sha256:raw")),
            reply_sha256: None,
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        });
    }

    fn result(&self, call_id: &str) {
        self.emitter.commit(CommittedPayload::ToolFinished {
            call_id: CallId::from(call_id),
            shell_reset: false,
            shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
            cwd: None,
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(1, "a.txt".to_owned())
                .with_exit_code(Some(0))
                .with_signal(None)
                .with_timed_out(false)
                .with_interrupted(false)
                .with_output_path(None)
                .with_output_bytes(5)
                .with_output_lines(1)
                .with_binary(false),
            parts: Vec::new(),
            annotations: Vec::new(),
        });
    }

    /// Store bytes under their own hash, the way a hook-rewritten prompt or a
    /// blob a test tampers with gets there.
    fn put_blob(&self, bytes: &[u8]) -> Sha256Hex {
        let hash = sha256_hex(bytes);
        let dir = self.dir().join(BLOBS_DIR);
        fs::create_dir_all(&dir).expect("the blob directory");
        fs::write(dir.join(hash.as_str()), bytes).expect("write the blob");
        hash
    }

    /// The blob a rewritten list is stored in, serialized the way the loop
    /// serializes it.
    fn put_list<T: serde::Serialize>(&self, list: &T) -> BlobRef {
        let bytes = serde_json::to_vec(list).expect("the list serializes");
        BlobRef::new(format!("sha256:{}", self.put_blob(&bytes)))
    }

    /// Record one request the way the loop does: encode the request, hash the
    /// bytes, commit the recipe, and return the `seq` it landed at.
    fn record(&self, recipe: Recipe) -> u64 {
        // The bytes a session would have held for the attachments it cites.
        let mut media = servo_agent_plugin_sdk::Media::default();
        for message in &recipe.messages {
            let (Message::User { content, .. } | Message::Outside { content, .. }) = message else {
                continue;
            };
            for part in content {
                if let ContentPart::Image { blob, .. } | ContentPart::Document { blob, .. } = part
                    && let Ok(bytes) = store::read_blob_in(&self.dir(), blob)
                {
                    media.insert(blob.clone(), bytes);
                }
            }
        }
        let mut request = ModelRequest::new(
            recipe.prompt.clone(),
            recipe.messages.clone(),
            recipe.tools.clone(),
            recipe.params.clone(),
            recipe.reasoning_effort.clone(),
            recipe.cache_markers,
            media,
        );
        request.dialect = recipe.dialect;
        let wire = encode_body_at(recipe.encoder_version, MODEL, &Map::new(), &request)
            .unwrap_or_else(|error| {
                let error = match error {
                    EncodeError::UnsupportedVersion(version) => {
                        format!("unsupported encoder version {version}")
                    }
                    EncodeError::Encode(error) => error.to_string(),
                };
                panic!("the recorded request encodes: {error}");
            });
        let messages_blob = recipe
            .messages_blob
            .then(|| self.put_list(&recipe.messages))
            .or_else(|| {
                let changes = recipe.changes.as_ref()?;
                Some(BlobRef::new(format!("sha256:{}", self.put_blob(changes))))
            });
        let tools_blob = recipe.tools_blob.then(|| self.put_list(&recipe.tools));
        let seq = self.emitter.next_seq();
        self.record_at(seq, recipe, messages_blob, tools_blob, &wire.body);
        seq
    }

    /// Commit the record itself, so a test can name the blobs it cites and
    /// the fingerprint it claims.
    fn record_at(
        &self,
        seq: u64,
        recipe: Recipe,
        messages_blob: Option<BlobRef>,
        tools_blob: Option<BlobRef>,
        body: &[u8],
    ) {
        self.emitter.commit(CommittedPayload::ModelRequest {
            shared_prompt: None,
            cache_ttl: None,
            cache_key: None,
            max_output_tokens: None,
            thinking_digest: None,
            turn_id: TurnId::from("turn_1"),
            req_id: ReqId::from(format!("req_{seq}")),
            attempt: 1,
            provider: "test".to_owned(),
            api: recipe.api,
            encoder_version: recipe.encoder_version,
            model: MODEL.to_owned(),
            message_ids: recipe.cited.into_iter().map(MsgId::from).collect(),
            message_count: 0,
            message_ids_hash: 0,
            context_policy: None,
            context_edits: 0,
            messages_blob,
            tools_blob,
            params: recipe.params,
            reasoning_effort: recipe.reasoning_effort,
            system_prompt_sha256: recipe
                .prompt_hash
                .unwrap_or_else(|| sha256_hex(recipe.prompt.as_bytes())),
            body_sha256: recipe.sha.unwrap_or_else(|| sha256_hex(body)),
            body_len: recipe.len.unwrap_or(body.len() as u64),
            cache_markers: recipe.cache_markers,
            dialect: recipe.dialect,
        });
    }

    /// A `model.request` that cites the blobs a test chose, with fingerprints
    /// that claim nothing: the shape a refusal that happens before any byte is
    /// compared needs.
    fn record_citing(
        &self,
        recipe: Recipe,
        messages_blob: Option<BlobRef>,
        tools_blob: Option<BlobRef>,
    ) -> u64 {
        let seq = self.emitter.next_seq();
        self.record_at(seq, recipe, messages_blob, tools_blob, b"");
        seq
    }

    fn replay(&self, seq: u64) -> Result<Replay, ReplayError> {
        replay(&self.store, &self.id, seq)
    }

    /// The log file as it stands, for the tests that watch the reader leave it
    /// alone.
    fn log_bytes(&self) -> Vec<u8> {
        fs::read(self.dir().join(EVENTS_FILE)).expect("the log")
    }
}

fn user(text: &str) -> Message {
    Message::user(text)
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

/// An image whose bytes are in the session's blob directory, as a message
/// that cites it would find them.
fn stored_image(seeded: &Seeded, bytes: &[u8]) -> ContentPart {
    let hash = seeded.put_blob(bytes);
    ContentPart::Image {
        media_type: "image/png".to_owned(),
        blob: BlobRef::new(format!("sha256:{hash}")),
        name: Some("shot.png".to_owned()),
    }
}

fn with_text(mut parts: Vec<ContentPart>, text: &str) -> Vec<ContentPart> {
    parts.push(ContentPart::Text {
        text: text.to_owned(),
    });
    parts
}

/// The commonest case: one user message, one recorded request. The bytes the
/// replay encodes are the bytes the encoder produced, hash and length both.
#[test]
fn a_recorded_request_replays_to_the_bytes_that_were_sent() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "list the tree");
    let messages = vec![user("list the tree")];
    let seq = seeded.record(Recipe::new(PROMPT, messages.clone(), &["msg_1"]));

    let replayed = seeded.replay(seq).expect("the record replays");
    assert!(replayed.verified());
    assert_eq!(replayed.seq, seq);
    assert_eq!(replayed.model, MODEL);
    assert_eq!(replayed.provider, "test");
    assert_eq!(replayed.api, crate::DEFAULT_API);
    assert_eq!(replayed.encoder_version, encoder().encoder_version());
    assert_eq!(replayed.messages, 1);
    assert_eq!(replayed.recorded_sha256, replayed.recomputed_sha256);
    assert_eq!(replayed.recorded_len, replayed.recomputed_len);
    assert_eq!(replayed.recomputed_sha256, sha256_hex(&replayed.body));
    assert_eq!(replayed.system_prompt_sha256, sha256_hex(PROMPT.as_bytes()));

    let expected = encoder()
        .encode(&ModelRequest::new(
            PROMPT.to_owned(),
            messages,
            uncited_tools(),
            Map::new(),
            None,
            false,
            servo_agent_plugin_sdk::Media::default(),
        ))
        .expect("encodes");
    assert_eq!(replayed.body, expected.body);
    let body: Value = serde_json::from_slice(&replayed.body).expect("the body is json");
    assert_eq!(body["model"], MODEL);
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], PROMPT);
    assert_eq!(body["messages"][1]["content"], "list the tree");
    assert_eq!(body["tools"][0]["function"]["name"], "bash");
    assert!(replayed.body_text().contains("\"stream\":true"));
}

#[test]
fn a_recorded_reasoning_effort_replays_into_the_reencoded_body() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "list the tree");
    let effort = servo_agent_plugin_sdk::ReasoningEffort::parse("high").unwrap();
    let seq = seeded.record(Recipe {
        reasoning_effort: Some(effort),
        ..Recipe::new(PROMPT, vec![user("list the tree")], &["msg_1"])
    });

    let replayed = seeded.replay(seq).expect("the record replays");
    assert!(replayed.verified());
    assert_eq!(replayed.encoder_version, 9);
    let body: Value = serde_json::from_slice(&replayed.body).expect("the body is json");
    assert_eq!(body["reasoning_effort"], "high");
}

/// The dialect is recorded with the request and read back into the one the
/// replay rebuilds, so a request written in a non-default dialect still
/// verifies, and the bytes it verifies are the ones the dialect makes.
#[test]
fn a_request_recorded_with_a_dialect_replays_and_verifies() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "list the tree");
    let seq = seeded.record(Recipe {
        dialect: servo_agent_plugin_sdk::Dialect::default()
            .with_system_role(servo_agent_plugin_sdk::SystemRole::Developer),
        ..Recipe::new(PROMPT, vec![user("list the tree")], &["msg_1"])
    });

    let recorded = seeded.store.committed(&seeded.id).expect("the log reads");
    let dialect = recorded
        .iter()
        .find_map(|event| match &event.payload {
            EventPayload::ModelRequest { dialect, .. } => Some(*dialect),
            _ => None,
        })
        .expect("a request was recorded");
    assert_eq!(
        dialect.system_role,
        servo_agent_plugin_sdk::SystemRole::Developer
    );
    let replayed = seeded.replay(seq).expect("the record replays");
    assert!(replayed.verified());
    let body: Value = serde_json::from_slice(&replayed.body).expect("the body is json");
    assert_eq!(body["messages"][0]["role"], "developer");
}

/// The log holds no URL, so the form of a structured answer that the URL decided
/// has to come from the record. The older form is the one a record leaves out.
#[test]
fn both_forms_of_a_structured_answer_replay_from_the_record() {
    let format = serde_json::json!({"response_format": {
        "type": "json_schema",
        "json_schema": {"name": "a", "schema": {"type": "object"}}
    }});
    for (newer, field) in [(false, "responseJsonSchema"), (true, "responseFormat")] {
        let seeded = Seeded::new();
        seeded.say("msg_1", "list the tree");
        let recipe = Recipe {
            api: "generate_content".to_owned(),
            encoder_version: 1,
            params: format.as_object().cloned().expect("an object"),
            dialect: servo_agent_plugin_sdk::Dialect::default().with_google_response_format(newer),
            ..Recipe::new(PROMPT, vec![user("list the tree")], &["msg_1"])
        };
        let mut request = ModelRequest::new(
            recipe.prompt.clone(),
            recipe.messages.clone(),
            recipe.tools.clone(),
            recipe.params.clone(),
            None,
            false,
            servo_agent_plugin_sdk::Media::default(),
        );
        request.dialect = recipe.dialect;
        let encoders = crate::provider::frozen_encoders("generate_content").expect("built in");
        let wire = (encoders.encode_at)(1, MODEL, &Map::new(), &request)
            .unwrap_or_else(|_| panic!("the request encodes"));
        let seq = seeded.emitter.next_seq();
        seeded.record_at(seq, recipe, None, None, &wire.body);

        let log = String::from_utf8(seeded.log_bytes()).expect("text");
        assert_eq!(log.contains("google_response_format"), newer);
        let replayed = seeded.replay(seq).expect("the record replays");
        assert!(replayed.verified());
        let body: Value = serde_json::from_slice(&replayed.body).expect("the body is json");
        assert!(!body["generationConfig"][field].is_null(), "{body}");
    }
}

/// The echo shape is part of the dialect too: a reply's stored
/// `reasoning_details` go back verbatim under `reasoning_details` and the text
/// does not, and the replay rebuilds that from the record alone.
#[test]
fn a_request_recorded_with_a_details_echo_replays_and_verifies() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "list the tree");
    let first = seeded.record(Recipe::new(PROMPT, vec![user("list the tree")], &["msg_1"]));
    let details = vec![
        serde_json::json!({"type": "reasoning.text", "index": 0, "text": "counting", "signature": "sig"}),
    ];
    seeded
        .emitter
        .commit(servo_agent_plugin_sdk::CommittedPayload::ModelResponse {
            blocks: vec![
                servo_agent_plugin_sdk::AssistantBlock::reasoning("counting".to_owned(), None),
                servo_agent_plugin_sdk::AssistantBlock::text("three".to_owned()),
            ],
            reply_blob: Some(BlobRef::new("sha256:raw")),
            reply_sha256: None,
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_2"),
            thought_ms: None,
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 1,
            interrupted: false,
            reasoning_details: Some(details.clone()),
            served: None,
            reasoning_field: None,
        });
    seeded.say("msg_3", "and then?");
    let transcript = vec![
        user("list the tree"),
        Message::Assistant {
            blocks: vec![
                servo_agent_plugin_sdk::AssistantBlock::reasoning("counting".to_owned(), None),
                servo_agent_plugin_sdk::AssistantBlock::text("three".to_owned()),
            ],
            reasoning_details: Some(details.clone()),
            reasoning_field: None,
            name: None,
        },
        user("and then?"),
    ];
    let second = seeded.record(Recipe {
        dialect: servo_agent_plugin_sdk::Dialect::default()
            .with_system_role(servo_agent_plugin_sdk::SystemRole::Developer)
            .with_reasoning_echo(servo_agent_plugin_sdk::ReasoningEcho::ReasoningDetails)
            .with_strict_tools(true),
        ..Recipe::new(PROMPT, transcript, &["msg_1", "msg_2", "msg_3"])
    });

    let replayed = seeded.replay(second).expect("the record replays");
    assert!(replayed.verified());
    let body: Value = serde_json::from_slice(&replayed.body).expect("the body is json");
    assert_eq!(body["messages"][0]["role"], "developer");
    assert_eq!(
        body["messages"][2]["reasoning_details"],
        Value::Array(details)
    );
    assert!(body["messages"][2].get("reasoning_content").is_none());
    assert_eq!(body["tools"][0]["function"]["strict"], true);
    // The first request, recorded in the default dialect, still replays as it was.
    let first = seeded.replay(first).expect("the first record replays");
    assert!(first.verified());
    assert!(first.body_text().contains("\"role\":\"system\""));
}

/// A replay rebuilds the transcript from the log, so it has to bring back the
/// mark that kept a `reasoning` thought out of the request it re-encodes.
#[test]
fn a_request_that_held_back_a_reasoning_thought_replays_and_verifies() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "list the tree");
    seeded
        .emitter
        .commit(servo_agent_plugin_sdk::CommittedPayload::ModelResponse {
            blocks: vec![
                servo_agent_plugin_sdk::AssistantBlock::reasoning("counting".to_owned(), None),
                servo_agent_plugin_sdk::AssistantBlock::text("three".to_owned()),
            ],
            reply_blob: Some(BlobRef::new("sha256:raw")),
            reply_sha256: None,
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_2"),
            reasoning_field: Some(servo_agent_plugin_sdk::ReasoningField::Reasoning),
            reasoning_details: None,
            served: None,
            thought_ms: None,
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 1,
            interrupted: false,
        });
    seeded.say("msg_3", "and then?");
    let transcript = vec![
        user("list the tree"),
        Message::Assistant {
            blocks: vec![
                servo_agent_plugin_sdk::AssistantBlock::reasoning("counting".to_owned(), None),
                servo_agent_plugin_sdk::AssistantBlock::text("three".to_owned()),
            ],
            reasoning_details: None,
            reasoning_field: Some(servo_agent_plugin_sdk::ReasoningField::Reasoning),
            name: None,
        },
        user("and then?"),
    ];
    let seq = seeded.record(Recipe::new(
        PROMPT,
        transcript,
        &["msg_1", "msg_2", "msg_3"],
    ));

    let replayed = seeded.replay(seq).expect("the record replays");

    assert!(replayed.verified());
    assert!(
        !replayed.body_text().contains("counting"),
        "{}",
        replayed.body_text()
    );
}

/// The knobs a model's profile sends ride `params`, which the record keeps, so
/// a request with a seed and a non-default dialect verifies without the config
/// or the catalog that produced them.
#[test]
fn a_request_recorded_with_request_knobs_and_a_dialect_replays_and_verifies() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "list the tree");
    let knobs = serde_json::json!({"seed": 7, "tool_choice": "required"});
    let seq = seeded.record(Recipe {
        params: knobs.as_object().cloned().expect("an object"),
        dialect: servo_agent_plugin_sdk::Dialect::default()
            .with_system_role(servo_agent_plugin_sdk::SystemRole::Developer)
            .with_reasoning_echo(servo_agent_plugin_sdk::ReasoningEcho::ReasoningDetails)
            .with_strict_tools(true),
        ..Recipe::new(PROMPT, vec![user("list the tree")], &["msg_1"])
    });

    let recorded = seeded.store.committed(&seeded.id).expect("the log reads");
    let (params, dialect) = recorded
        .iter()
        .find_map(|event| match &event.payload {
            EventPayload::ModelRequest {
                params, dialect, ..
            } => Some((params.clone(), *dialect)),
            _ => None,
        })
        .expect("a request was recorded");
    assert_eq!(Value::Object(params), knobs);
    assert!(dialect.strict_tools && !dialect.is_default());
    assert!(seeded.replay(seq).expect("the record replays").verified());
}

#[test]
fn a_request_recorded_with_markers_replays_with_them() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "list the tree");
    let seq = seeded.record(Recipe {
        cache_markers: true,
        ..Recipe::new(PROMPT, vec![user("list the tree")], &["msg_1"])
    });

    let replayed = seeded.replay(seq).expect("the record replays");
    assert!(replayed.verified());
    let body: Value = serde_json::from_slice(&replayed.body).expect("the body is json");
    assert_eq!(
        body["messages"][1]["content"][0]["cache_control"]["type"],
        "ephemeral"
    );
}

/// The flag is what makes the bytes reproducible: a record whose fingerprint
/// is of a marked body but which does not say so cannot be rebuilt, and the
/// replay refuses it instead of returning bytes that were never sent.
#[test]
fn a_marked_body_recorded_without_the_flag_does_not_replay() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "list the tree");
    let messages = vec![user("list the tree")];
    let sent = encoder()
        .encode(&ModelRequest::new(
            PROMPT.to_owned(),
            messages.clone(),
            uncited_tools(),
            Map::new(),
            None,
            true,
            servo_agent_plugin_sdk::Media::default(),
        ))
        .expect("encodes");
    let seq = seeded.record(Recipe {
        sha: Some(sha256_hex(&sent.body)),
        len: Some(sent.body.len() as u64),
        ..Recipe::new(PROMPT, messages, &["msg_1"])
    });

    let error = seeded.replay(seq).expect_err("the bytes cannot be rebuilt");
    assert!(matches!(error, ReplayError::Mismatch { .. }), "{error:?}");
}

/// The prompt is read from the blob the record cites, not from
/// `session.created` or the current config: a `model.request` hook rewrote
/// the prompt, the loop stored the rewritten text, and the hash names that
/// blob.
#[test]
fn a_prompt_a_hook_rewrote_replays_from_the_blob_its_record_cites() {
    let seeded = Seeded::new();
    let rewritten = "You are servo. Be brief.";
    seeded.put_blob(rewritten.as_bytes());
    seeded.say("msg_1", "hi");
    let seq = seeded.record(Recipe::new(rewritten, vec![user("hi")], &["msg_1"]));

    let replayed = seeded.replay(seq).expect("the record replays");
    assert_eq!(
        replayed.system_prompt_sha256,
        sha256_hex(rewritten.as_bytes())
    );
    let body: Value = serde_json::from_slice(&replayed.body).expect("json");
    assert_eq!(body["messages"][0]["content"], rewritten);
    assert_ne!(body["messages"][0]["content"], PROMPT);
}

/// The second round of a turn: the transcript the request cited now holds the
/// user message, the reply, and the tool result the reply asked for.
#[test]
fn a_second_round_replays_from_the_transcript_it_cited() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "list the tree");
    let first = seeded.record(Recipe::new(PROMPT, vec![user("list the tree")], &["msg_1"]));
    seeded.answer("msg_2", "checking");
    seeded.result("call_1");

    let transcript = vec![
        user("list the tree"),
        Message::Assistant {
            blocks: vec![servo_agent_plugin_sdk::AssistantBlock::text("checking")],
            reasoning_details: None,
            reasoning_field: None,
            name: None,
        },
        // The folded result is the header plus the output, not the raw
        // output: a replay that skipped the header would send a different
        // message than the session did.
        Message::Tool {
            tool_call_id: CallId::from("call_1"),
            content: vec![ContentPart::Text {
                text: tool_result_text(Some(0), None, false, false, 1, "a.txt"),
            }],
            is_error: false,
            annotations: Vec::new(),
        },
    ];
    let second = seeded.record(Recipe::new(PROMPT, transcript, &["msg_1", "msg_2"]));

    let replayed = seeded.replay(second).expect("the second round replays");
    assert_eq!(replayed.messages, 3);
    let body: Value = serde_json::from_slice(&replayed.body).expect("json");
    let roles: Vec<&str> = body["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .map(|message| message["role"].as_str().unwrap_or("?"))
        .collect();
    assert_eq!(roles, ["system", "user", "assistant", "tool"]);

    // The first round stays replayable too: the log is append-only, so an
    // earlier request is still answered by the prefix it was built from.
    assert!(seeded.replay(first).is_ok());
}

/// A person who reads a request is told which of its messages the one before it had, and
/// has the body when it is the one that was sent.
#[test]
fn a_request_to_read_says_what_is_new_in_it_and_has_the_body_it_was_sent_with() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "list the tree");
    let first = seeded.record(Recipe::new(PROMPT, vec![user("list the tree")], &["msg_1"]));
    let prompt = sha256_hex(PROMPT.as_bytes());
    let base = servo_agent_plugin_sdk::PromptSection::new("core.base", 0, PROMPT.len());
    let layout = servo_agent_plugin_sdk::PromptLayout::new("/work", vec![base.clone()], Vec::new());
    seeded.emitter.commit(CommittedPayload::PromptRenewed {
        system_prompt_blob: BlobRef::new(format!("sha256:{prompt}")),
        system_prompt_sha256: prompt,
        system_prompt_layout: layout,
    });
    seeded.say("msg_2", "and this");
    let messages = vec![user("list the tree"), user("and this")];
    let second = seeded.record(Recipe::new(PROMPT, messages, &["msg_1", "msg_2"]));

    let dir = seeded
        .store
        .dir(&seeded.id)
        .expect("the session's directory");
    let events = seeded.store.committed(&seeded.id).expect("the log");
    let read = |seq| sent(&dir, &events, seq).expect("the request is read");
    let (one, two) = (read(first), read(second));
    assert_eq!((one.earlier, one.messages.len()), (0, 1));
    assert_eq!((two.earlier, two.messages.len()), (1, 2));
    assert_eq!(two.system_prompt, PROMPT);
    assert!(one.sections.is_empty(), "the log did not say then");
    assert_eq!(two.sections, [base]);
    assert_eq!(two.tools, uncited_tools());
    assert_eq!((two.attempt, two.rewritten), (1, false));
    assert_eq!(two.unverified, None);
    let replayed = seeded.replay(second).expect("it replays");
    assert_eq!(
        two.body.as_deref().map(str::as_bytes),
        Some(&*replayed.body)
    );
}

/// What moved because something before it was replaced is told from what is new.
#[test]
fn a_request_after_an_edit_says_what_it_sends_again() {
    let seeded = Seeded::new();
    for (id, text) in [("msg_1", "one"), ("msg_2", "two"), ("msg_3", "three")] {
        seeded.say(id, text);
    }
    let messages = vec![user("one"), user("two"), user("three")];
    seeded.record(Recipe::new(PROMPT, messages, &["msg_1", "msg_2", "msg_3"]));
    seeded.say("msg_4", "four");
    let summary = user("[summary of earlier context]\nshort");
    let messages = vec![user("one"), summary, user("three"), user("four")];
    let second = seeded.record(Recipe {
        messages_blob: true,
        ..Recipe::new(PROMPT, messages, &["msg_1", "msg_3", "msg_4"])
    });

    let dir = seeded
        .store
        .dir(&seeded.id)
        .expect("the session's directory");
    let events = seeded.store.committed(&seeded.id).expect("the log");
    let sent = sent(&dir, &events, second).expect("the request is read");
    assert_eq!(sent.messages.len(), 4);
    assert_eq!((sent.earlier, sent.again), (1, vec![2]));
}

/// A request whose body cannot be verified is read all the same, and says why there is no
/// body, because what it was made of is still what the person came to see.
#[test]
fn a_request_whose_body_differs_is_read_without_one() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "list the tree");
    let mut recipe = Recipe::new(PROMPT, vec![user("list the tree")], &["msg_1"]);
    recipe.sha = Some(sha256_hex(b"another body"));
    let seq = seeded.record(recipe);
    let dir = seeded
        .store
        .dir(&seeded.id)
        .expect("the session's directory");
    let events = seeded.store.committed(&seeded.id).expect("the log");
    let sent = sent(&dir, &events, seq).expect("the request is read");
    assert_eq!(sent.messages.len(), 1);
    assert_eq!(sent.body, None);
    assert!(sent.unverified.is_some());
}

/// `params` is part of the recipe, and it is what the encoder reads: a run
/// with `--no-stream` sent `stream: false` and no `stream_options`, and the
/// replay sends the same.
#[test]
fn the_params_the_record_carries_are_what_is_encoded() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let mut params = Map::new();
    params.insert("stream".to_owned(), Value::Bool(false));
    params.insert("temperature".to_owned(), Value::from(0.0));
    let seq = seeded.record(Recipe {
        params,
        ..Recipe::new(PROMPT, vec![user("hi")], &["msg_1"])
    });

    let replayed = seeded.replay(seq).expect("the record replays");
    let body: Value = serde_json::from_slice(&replayed.body).expect("json");
    assert_eq!(body["stream"], false);
    assert!(body.get("stream_options").is_none());
    assert_eq!(body["temperature"], 0.0);
}

/// S58: another process owns the session, and the inspection still answers.
/// The writer holds the lock for its whole run, so a reader that needed it
/// would be refused for exactly as long as the session was interesting.
#[test]
fn a_request_replays_while_the_writer_still_holds_the_session() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let seq = seeded.record(Recipe::new(PROMPT, vec![user("hi")], &["msg_1"]));

    // The lock is held: a resume of the same session is refused.
    assert!(
        matches!(
            seeded.store.open(&seeded.id),
            Err(StoreError::SessionLocked { .. })
        ),
        "the writer holds the lock"
    );
    // And the inspection reads the committed request without it.
    let replayed = seeded.replay(seq).expect("a locked session still replays");
    assert!(replayed.verified());
}

/// A torn tail is what a writer in the middle of an append leaves behind. A
/// reader leaves it alone — repairing it would be a write to a session it does
/// not own — and the request before it still replays.
#[test]
fn a_request_replays_from_behind_a_torn_tail_it_leaves_alone() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let seq = seeded.record(Recipe::new(PROMPT, vec![user("hi")], &["msg_1"]));

    let path = seeded.dir().join(EVENTS_FILE);
    let mut log = seeded.log_bytes();
    let cut = log.len();
    log.extend_from_slice(br#"{"seq":9,"type":"model.req"#);
    fs::write(&path, &log).expect("write the torn tail");

    let replayed = seeded
        .replay(seq)
        .expect("the committed request still replays");
    assert!(replayed.verified());
    assert_eq!(
        fs::read(&path).expect("the log"),
        log,
        "the reader left the torn tail exactly where it found it"
    );
    assert_eq!(cut, log.len() - b"{\"seq\":9,\"type\":\"model.req".len());
}

/// A missing prompt blob is refused naming the blob, rather than encoding
/// with nothing and calling the result the recorded request.
#[test]
fn a_missing_prompt_blob_is_refused_naming_the_blob() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let seq = seeded.record(Recipe::new(PROMPT, vec![user("hi")], &["msg_1"]));
    let hash = sha256_hex(PROMPT.as_bytes());
    let blob = seeded.dir().join(BLOBS_DIR).join(hash.as_str());
    fs::remove_file(&blob).expect("the prompt blob is there to lose");

    let error = seeded.replay(seq).expect_err("a missing blob is refused");
    assert!(
        matches!(
            &error,
            ReplayError::MissingBlob { seq: reported, field, .. }
                if *reported == seq && *field == "system prompt"
        ),
        "{error:?}"
    );
    let text = error.to_string();
    assert!(text.contains("missing"), "{text}");
    assert!(text.contains(&format!("sha256:{hash}")), "{text}");
    assert!(!error.hint().is_empty(), "{error}");
}

/// A blob that no longer hashes to its own name is not the prompt the request
/// recorded: the store names blobs by their content, so this is alteration.
#[test]
fn a_blob_that_does_not_hash_to_its_name_is_refused() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let seq = seeded.record(Recipe::new(PROMPT, vec![user("hi")], &["msg_1"]));
    let hash = sha256_hex(PROMPT.as_bytes());
    let blob = seeded.dir().join(BLOBS_DIR).join(hash.as_str());
    fs::write(&blob, b"You are servo. Be brief.").expect("alter the blob");

    let error = seeded.replay(seq).expect_err("an altered blob is refused");
    assert!(
        matches!(&error, ReplayError::WrongBlob { field, .. } if *field == "system prompt"),
        "{error:?}"
    );
    assert!(error.to_string().contains("does not hash"), "{error}");
}

/// A blob that is not text cannot be a system prompt, whatever it hashes to.
#[test]
fn a_prompt_blob_that_is_not_text_is_refused() {
    let seeded = Seeded::new();
    let bytes = [0xff, 0xfe, 0x00];
    let hash = seeded.put_blob(&bytes);
    seeded.say("msg_1", "hi");
    let seq = seeded.record(Recipe {
        prompt: PROMPT.to_owned(),
        prompt_hash: Some(hash.clone()),
        ..Recipe::new(PROMPT, vec![user("hi")], &["msg_1"])
    });

    let error = seeded.replay(seq).expect_err("a binary prompt is refused");
    assert!(
        matches!(&error, ReplayError::UnreadableBlob { field, .. } if *field == "system prompt"),
        "{error:?}"
    );
    assert!(error.to_string().contains(&hash.to_string()), "{error}");
    assert!(error.to_string().contains("not UTF-8"), "{error}");
}

/// A `ModelRequest` hook can replace the message list the round was built
/// from, and `message_ids` still names the transcript behind it: the record
/// cites the list that was sent, and the replay sends that rather than
/// rebuilding the transcript the ids name.
#[test]
fn a_hook_rewritten_message_list_replays_from_the_blob_its_record_cites() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let sent = vec![
        user("hi"),
        user("a hook added this message after the transcript was read"),
    ];
    let seq = seeded.record(Recipe {
        messages_blob: true,
        ..Recipe::new(PROMPT, sent.clone(), &["msg_1"])
    });

    let replayed = seeded.replay(seq).expect("the record replays");
    assert!(replayed.verified());
    assert_eq!(replayed.messages, 2, "the sent list is what was counted");
    let body: Value = serde_json::from_slice(&replayed.body).expect("json");
    let contents: Vec<&str> = body["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert_eq!(
        contents,
        [
            PROMPT,
            "hi",
            "a hook added this message after the transcript was read"
        ]
    );
}

/// What a session writes now: only the message that a secret was taken out of, however
/// long the conversation is.
#[test]
fn a_request_that_cites_only_its_changes_replays() {
    let seeded = Seeded::new();
    let mut ids = Vec::new();
    let mut logged = Vec::new();
    for n in 0..50 {
        ids.push(format!("msg_{n}"));
        logged.push(format!("message {n}"));
        seeded.say(&ids[n], &logged[n]);
    }
    let logged: Vec<Message> = logged.iter().map(|text| user(text)).collect();
    let mut sent = logged.clone();
    sent[20] = user("message ***");
    let bytes = changed_messages::to_bytes(&logged, &sent).expect("serializes");
    assert!(bytes.len() < 200, "{}", String::from_utf8_lossy(&bytes));

    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let seq = seeded.record(Recipe {
        changes: Some(bytes),
        ..Recipe::new(PROMPT, sent, &ids)
    });
    let replayed = seeded.replay(seq).expect("the record replays");
    assert!(replayed.verified());

    let past_the_end = br#"{"changes":[{"at":51,"removed":0,"messages":[]}]}"#;
    let seq = seeded.record(Recipe {
        changes: Some(past_the_end.to_vec()),
        ..Recipe::new(PROMPT, logged, &ids)
    });
    let error = seeded.replay(seq).expect_err("it does not fit the log");
    assert!(error.to_string().contains("do not fit"), "{error}");
}

/// The same for the tool list: a hook that empties it sends a body with no
/// `tools` key at all, and the record has to say so — an empty list is as far
/// from the built-in schema as a rewritten one.
#[test]
fn a_hook_rewritten_tool_list_replays_from_the_blob_its_record_cites() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let seq = seeded.record(Recipe {
        tools: Vec::new(),
        tools_blob: true,
        ..Recipe::new(PROMPT, vec![user("hi")], &["msg_1"])
    });

    let replayed = seeded.replay(seq).expect("the record replays");
    assert!(replayed.verified());
    let body: Value = serde_json::from_slice(&replayed.body).expect("json");
    assert!(
        body.get("tools").is_none(),
        "the emptied tool list is what was sent: {body}"
    );
}

/// The blobs a rewritten request cites fail the way the prompt blob does: each
/// refusal names the input it belongs to, so a person knows which one to look
/// for.
#[test]
fn a_rewritten_list_whose_blob_is_gone_is_refused_naming_the_list() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let sent = vec![user("hi"), user("rewritten")];
    let seq = seeded.record(Recipe {
        messages_blob: true,
        ..Recipe::new(PROMPT, sent.clone(), &["msg_1"])
    });
    let bytes = serde_json::to_vec(&sent).expect("serializes");
    let blob = seeded
        .dir()
        .join(BLOBS_DIR)
        .join(sha256_hex(&bytes).as_str());
    fs::remove_file(&blob).expect("the blob is there to lose");

    let error = seeded
        .replay(seq)
        .expect_err("a missing list blob is refused");
    assert!(
        matches!(&error, ReplayError::MissingBlob { field, .. } if *field == "messages"),
        "{error:?}"
    );
    assert!(error.to_string().contains("the messages"), "{error}");
}

/// A list blob altered under its own name is not the list that was sent.
#[test]
fn a_rewritten_list_whose_blob_was_altered_is_refused() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let tools = Vec::new();
    let seq = seeded.record(Recipe {
        tools: tools.clone(),
        tools_blob: true,
        ..Recipe::new(PROMPT, vec![user("hi")], &["msg_1"])
    });
    let bytes = serde_json::to_vec(&tools).expect("serializes");
    let blob = seeded
        .dir()
        .join(BLOBS_DIR)
        .join(sha256_hex(&bytes).as_str());
    fs::write(
        &blob,
        serde_json::to_vec(&ToolDefinition::bash()).expect("serializes"),
    )
    .expect("alter the blob");

    let error = seeded
        .replay(seq)
        .expect_err("an altered list blob is refused");
    assert!(
        matches!(&error, ReplayError::WrongBlob { field, .. } if *field == "tools"),
        "{error:?}"
    );
    assert!(error.to_string().contains("does not hash"), "{error}");
}

/// A blob that hashes to its own name but holds something other than the list
/// it stands for is refused as unreadable rather than replayed as whatever the
/// JSON decoded to.
#[test]
fn a_rewritten_list_blob_that_holds_another_shape_is_refused() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let blob = seeded.put_list(&serde_json::json!({"not": "a list"}));
    let seq = seeded.record_citing(
        Recipe::new(PROMPT, Vec::new(), &["msg_1"]),
        Some(blob),
        None,
    );

    let error = seeded
        .replay(seq)
        .expect_err("a blob that is not the list is refused");
    assert!(
        matches!(&error, ReplayError::UnreadableBlob { field, .. } if *field == "messages"),
        "{error:?}"
    );
    assert!(
        error.to_string().contains("not the recorded list"),
        "{error}"
    );
}

/// A reference that is not a content address is refused before anything is
/// opened: a hand-edited record must not be able to point the reader at a path
/// outside `blobs/`, where reading could hang or exhaust memory.
#[test]
fn a_reference_that_is_not_a_content_address_is_refused_before_it_is_read() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");

    // The prompt's digest is a plain string in the record, so this is the one
    // a log can carry.
    for hostile in ["/dev/zero", "../../etc/passwd", "../blobs/x"] {
        let seq = seeded.record(Recipe {
            prompt_hash: Some(Sha256Hex::new(hostile)),
            ..Recipe::new(PROMPT, vec![user("hi")], &["msg_1"])
        });
        let error = seeded
            .replay(seq)
            .expect_err("a path-shaped digest is refused");
        assert!(
            matches!(&error, ReplayError::InvalidBlob { field, blob, .. }
                    if *field == "system prompt" && blob.as_str().contains(hostile)),
            "{error:?}"
        );
        assert!(
            error.to_string().contains("not a content address"),
            "{error}"
        );
        assert!(error.to_string().contains("the system prompt"), "{error}");
    }

    // And a rewritten list's reference is refused the same way.
    let seq = seeded.record_citing(
        Recipe::new(PROMPT, Vec::new(), &["msg_1"]),
        Some(BlobRef::new("sha256:/dev/zero")),
        None,
    );
    let error = seeded
        .replay(seq)
        .expect_err("a path-shaped list reference is refused");
    assert!(
        matches!(&error, ReplayError::InvalidBlob { field, .. } if *field == "messages"),
        "{error:?}"
    );
}

/// Every encoder version this build still publishes a frozen encoder for
/// replays a request it wrote, byte for byte, without dispatching through
/// today's encoder.
#[test]
fn every_frozen_encoder_version_replays_its_own_request() {
    for &version in SUPPORTED_ENCODER_VERSIONS {
        let seeded = Seeded::new();
        seeded.say("msg_1", "hi");
        let seq = seeded.record(Recipe {
            encoder_version: version,
            ..Recipe::new(PROMPT, vec![user("hi")], &["msg_1"])
        });

        let replayed = seeded
            .replay(seq)
            .unwrap_or_else(|error| panic!("version {version}: {error}"));
        assert_eq!(replayed.encoder_version, version);
        assert!(replayed.verified());
        let body: Value = serde_json::from_slice(&replayed.body).expect("json");
        assert_eq!(body["stream"], true, "{body}");
        assert_eq!(body["stream_options"]["include_usage"], true, "{body}");
    }
}

/// Versions 1, 2, and 5 were in no release, so a record that names one is answered as one
/// that names any other version this build does not have.
#[test]
fn a_version_no_release_wrote_is_refused_as_unknown() {
    for version in [1, 2, 5] {
        let seeded = Seeded::new();
        seeded.say("msg_1", "hi");
        let seq = seeded.record_citing(
            Recipe {
                encoder_version: version,
                ..Recipe::new(PROMPT, vec![user("hi")], &["msg_1"])
            },
            None,
            None,
        );
        let error = seeded.replay(seq).expect_err("no encoder");
        assert!(
            matches!(
                &error,
                ReplayError::UnsupportedEncoderVersion { recorded, .. } if *recorded == version
            ),
            "version {version}: {error:?}"
        );
    }
}

/// An encoder version this build has no frozen encoder for is refused loudly,
/// naming the recorded version, the versions it can replay, and the current one.
#[test]
fn an_unsupported_encoder_version_is_refused_naming_the_supported_versions() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let unsupported = encoder().encoder_version() + 1;
    let seq = seeded.record_citing(
        Recipe {
            encoder_version: unsupported,
            ..Recipe::new(PROMPT, vec![user("hi")], &["msg_1"])
        },
        None,
        None,
    );

    let error = seeded
        .replay(seq)
        .expect_err("an unsupported encoder version is refused");
    assert!(
        matches!(
            &error,
            ReplayError::UnsupportedEncoderVersion { recorded, current, .. }
                if *recorded == unsupported && *current == encoder().encoder_version()
        ),
        "{error:?}"
    );
    let text = error.to_string();
    assert!(text.contains(&format!("version {unsupported}")), "{text}");
    assert!(
        text.contains(&format!("version {}", encoder().encoder_version())),
        "{text}"
    );
    let supported = SUPPORTED_ENCODER_VERSIONS
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    assert!(
        text.contains(&format!("frozen encoders for versions {supported}")),
        "{text}"
    );
}

/// Replay has no bytes to reproduce for any `api` but the built-in one.
#[test]
fn a_request_an_encoder_this_build_lacks_is_refused() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let seq = seeded.record(Recipe {
        api: "a_plugins_api".to_owned(),
        ..Recipe::new(PROMPT, vec![user("hi")], &["msg_1"])
    });

    let error = seeded
        .replay(seq)
        .expect_err("an unknown encoder is refused");
    assert!(
        matches!(&error, ReplayError::NoEncoder { api, .. } if api == "a_plugins_api"),
        "{error:?}"
    );
    assert!(error.to_string().contains("a_plugins_api"), "{error}");
    // A plugin's provider may well have sent it, so the refusal must not
    // claim the build cannot encode that api.
    assert!(
        error
            .to_string()
            .contains("replay covers only the encoders servo is built with"),
        "{error}"
    );
}

/// A `seq` that names some other event: there is no body to rebuild, and the
/// refusal says what was there instead.
#[test]
fn a_seq_that_names_another_kind_of_event_is_refused() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");

    let error = seeded
        .replay(2)
        .expect_err("a user message is not a request");
    assert!(
        matches!(&error, ReplayError::NotARequest { seq, kind } if *seq == 2 && kind == "user.message"),
        "{error:?}"
    );
    assert!(error.to_string().contains("user.message"), "{error}");
    assert!(error.to_string().contains("not a model.request"), "{error}");
}

/// A `seq` the log does not have is refused, rather than read as the last
/// event or as nothing.
#[test]
fn a_seq_the_log_does_not_have_is_refused() {
    let seeded = Seeded::new();

    let error = seeded.replay(404).expect_err("there is no event 404");
    assert!(
        matches!(&error, ReplayError::NoSuchEvent { seq, .. } if *seq == 404),
        "{error:?}"
    );
    assert!(error.to_string().contains("has no event 404"), "{error}");
}

/// Bytes that differ from the recorded fingerprint are refused, naming both
/// fingerprints and both lengths: an unverified body is never presented.
#[test]
fn a_body_whose_hash_disagrees_with_the_record_is_refused() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let recorded = Sha256Hex::new("0".repeat(64));
    let seq = seeded.record(Recipe {
        sha: Some(recorded.clone()),
        ..Recipe::new(PROMPT, vec![user("hi")], &["msg_1"])
    });

    let error = seeded
        .replay(seq)
        .expect_err("a mismatched hash is refused");
    let ReplayError::Mismatch {
        recorded_sha256,
        recomputed_sha256,
        ..
    } = &error
    else {
        panic!("expected Mismatch, got {error:?}");
    };
    assert_eq!(recorded_sha256, &recorded);
    assert_ne!(recomputed_sha256, &recorded);
    let text = error.to_string();
    assert!(text.contains(&format!("sha256:{recorded}")), "{text}");
    assert!(
        text.contains(&format!("sha256:{recomputed_sha256}")),
        "{text}"
    );
}

/// A body of the right hash but the wrong length is a record that disagrees
/// with itself, and both halves are checked.
#[test]
fn a_body_whose_length_disagrees_with_the_record_is_refused() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let seq = seeded.record(Recipe {
        len: Some(1),
        ..Recipe::new(PROMPT, vec![user("hi")], &["msg_1"])
    });

    let error = seeded
        .replay(seq)
        .expect_err("a mismatched length is refused");
    let ReplayError::Mismatch {
        recorded_len,
        recomputed_len,
        ..
    } = &error
    else {
        panic!("expected Mismatch, got {error:?}");
    };
    assert_eq!(*recorded_len, 1);
    assert_ne!(recorded_len, recomputed_len);
    assert!(error.to_string().contains("(1 B)"), "{error}");
}

/// A request that cites a message the log does not hold cannot be rebuilt:
/// the transcript would be a different conversation from the one sent.
#[test]
fn a_cite_the_log_does_not_hold_is_refused() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "hi");
    let seq = seeded.record(Recipe::new(PROMPT, vec![user("hi")], &["msg_1", "msg_9"]));

    let error = seeded.replay(seq).expect_err("a dangling cite is refused");
    assert!(matches!(error, ReplayError::Transcript { .. }), "{error:?}");
    let text = error.to_string();
    assert!(text.contains("cites 2 message(s)"), "{text}");
    assert!(text.contains("holds 1"), "{text}");
}

/// The encoder can still refuse what the record describes — a document that is
/// not a PDF, in a transcript this build cannot send — and that refusal names
/// the seq rather than passing the error off as a mismatch.
/// The refusals protect a request about to be sent. A record is history: an
/// older build sent `n: 2`, and what it sent can still be re-encoded.
#[test]
fn a_record_of_a_request_this_build_would_refuse_to_send_still_verifies() {
    let seeded = Seeded::new();
    seeded.say("msg_1", "list the tree");
    let messages = vec![user("list the tree")];
    let without = encoder()
        .encode(&servo_agent_plugin_sdk::ModelRequest::new(
            PROMPT.to_owned(),
            messages.clone(),
            uncited_tools(),
            Map::new(),
            None,
            false,
            servo_agent_plugin_sdk::Media::default(),
        ))
        .expect("encodes");
    let mut sent: Value = serde_json::from_slice(&without.body).expect("json");
    sent["n"] = serde_json::json!(2);
    let sent = serde_json::to_vec(&sorted(sent)).expect("serializes");
    // Version 4 is what recorded it: the later encoders never sent `n` above 1.
    let recipe = Recipe {
        encoder_version: 4,
        params: Map::from_iter([("n".to_owned(), serde_json::json!(2))]),
        ..Recipe::new(PROMPT, messages, &["msg_1"])
    };
    let seq = seeded.emitter.next_seq();
    seeded.record_at(seq, recipe, None, None, &sent);

    let replayed = seeded.replay(seq).expect("the record replays");
    assert!(replayed.verified());
    assert_eq!(replayed.body, sent);
}

#[test]
fn a_request_this_build_cannot_encode_is_refused_as_such() {
    let seeded = Seeded::new();
    let hash = seeded.put_blob(b"plain words");
    seeded.say_parts(
        "msg_1",
        vec![ContentPart::Document {
            media_type: "text/plain".to_owned(),
            blob: BlobRef::new(format!("sha256:{hash}")),
            name: "notes.txt".to_owned(),
        }],
    );
    // The record is written without encoding first: the point is what happens
    // when the rebuild cannot produce bytes at all.
    let seq = seeded.record_citing(Recipe::new(PROMPT, Vec::new(), &["msg_1"]), None, None);

    let error = seeded
        .replay(seq)
        .expect_err("a text document is not encodable");
    assert!(
        matches!(&error, ReplayError::Unencodable { seq: reported, .. } if *reported == seq),
        "{error:?}"
    );
    assert!(
        error.to_string().contains("could not be encoded"),
        "{error}"
    );
}

/// The attachment is read back by hash and sent as it was, so the replay of a
/// request that carried one reproduces the bytes that went out.
#[test]
fn a_request_that_carried_an_image_replays_to_the_bytes_that_were_sent() {
    let seeded = Seeded::new();
    let content = with_text(vec![stored_image(&seeded, PNG)], "what is this?");
    seeded.say_parts("msg_1", content.clone());
    let seq = seeded.record(Recipe::new(
        PROMPT,
        vec![Message::User {
            content,
            name: None,
        }],
        &["msg_1"],
    ));

    let replayed = seeded.replay(seq).expect("the record replays");
    assert!(replayed.verified());
    let body: Value = serde_json::from_slice(&replayed.body).expect("the body is json");
    let url = body["messages"][1]["content"][0]["image_url"]["url"]
        .as_str()
        .expect("an image part");
    assert!(url.starts_with("data:image/png;base64,"), "{url}");
    assert_eq!(body["messages"][1]["content"][1]["text"], "what is this?");
}

#[test]
fn a_request_with_an_image_from_elsewhere_replays_to_the_bytes_that_were_sent() {
    let seeded = Seeded::new();
    let content = with_text(vec![stored_image(&seeded, PNG)], "what is this?");
    let from = "acme/app#7".to_owned();
    seeded.emitter.commit(CommittedPayload::OutsideMessage {
        msg_id: "msg_1".into(),
        content: content.clone(),
        from: from.clone(),
        steered: false,
        queue_id: None,
    });
    let sent = vec![Message::outside(from, content)];
    let seq = seeded.record(Recipe::new(PROMPT, sent, &["msg_1"]));
    let replayed = seeded.replay(seq).expect("the record replays");
    assert!(replayed.verified());
}

#[test]
fn an_attachment_blob_that_is_gone_is_a_missing_blob() {
    let seeded = Seeded::new();
    let part = stored_image(&seeded, PNG);
    let content = with_text(vec![part.clone()], "look");
    seeded.say_parts("msg_1", content.clone());
    let seq = seeded.record(Recipe::new(
        PROMPT,
        vec![Message::User {
            content,
            name: None,
        }],
        &["msg_1"],
    ));
    let ContentPart::Image { blob, .. } = &part else {
        unreachable!("an image was built")
    };
    let name = blob.as_str().strip_prefix("sha256:").expect("an address");
    fs::remove_file(seeded.dir().join(BLOBS_DIR).join(name)).expect("remove the attachment");

    let error = seeded.replay(seq).expect_err("the bytes are gone");
    assert!(
        matches!(
            &error,
            ReplayError::MissingBlob {
                field: "attachment",
                ..
            }
        ),
        "{error:?}"
    );
}

#[test]
fn an_attachment_blob_changed_since_is_refused_not_sent() {
    let seeded = Seeded::new();
    let part = stored_image(&seeded, PNG);
    let content = with_text(vec![part.clone()], "look");
    seeded.say_parts("msg_1", content.clone());
    let seq = seeded.record(Recipe::new(
        PROMPT,
        vec![Message::User {
            content,
            name: None,
        }],
        &["msg_1"],
    ));
    let ContentPart::Image { blob, .. } = &part else {
        unreachable!("an image was built")
    };
    let name = blob.as_str().strip_prefix("sha256:").expect("an address");
    fs::write(seeded.dir().join(BLOBS_DIR).join(name), b"not the picture").expect("alter it");

    let error = seeded.replay(seq).expect_err("the bytes are not the image");
    assert!(
        matches!(
            &error,
            ReplayError::WrongBlob {
                field: "attachment",
                ..
            }
        ),
        "{error:?}"
    );
}

/// A hook that rewrote the list leaves it in a blob, attachments cited by the
/// same references, and the replay reads their bytes the same way.
#[test]
fn a_rewritten_list_that_cites_an_attachment_still_replays() {
    let seeded = Seeded::new();
    let content = with_text(vec![stored_image(&seeded, PNG)], "look");
    seeded.say_parts("msg_1", content.clone());
    let mut recipe = Recipe::new(
        PROMPT,
        vec![Message::User {
            content,
            name: None,
        }],
        &["msg_1"],
    );
    recipe.messages_blob = true;
    let seq = seeded.record(recipe);

    assert!(seeded.replay(seq).expect("the record replays").verified());
}

/// A request that left an attachment out cites a note in its place, so the
/// bytes are not needed and the log still verifies without them.
#[test]
fn a_request_that_left_an_attachment_out_replays_without_its_bytes() {
    let seeded = Seeded::new();
    seeded.say_parts(
        "msg_1",
        with_text(
            vec![ContentPart::Image {
                media_type: "image/png".to_owned(),
                blob: BlobRef::new(format!("sha256:{}", sha256_hex(PNG))),
                name: Some("shot.png".to_owned()),
            }],
            "look",
        ),
    );
    let mut recipe = Recipe::new(
        PROMPT,
        vec![Message::User {
            content: with_text(
                vec![ContentPart::Text {
                    text: "[image shot.png omitted: model scenario does not accept images]"
                        .to_owned(),
                }],
                "look",
            ),
            name: None,
        }],
        &["msg_1"],
    );
    recipe.messages_blob = true;
    let seq = seeded.record(recipe);

    assert!(seeded.replay(seq).expect("the record replays").verified());
}

/// The store's own failures come through as themselves: a refusal the person
/// can act on, not an inspection error.
#[test]
fn a_session_the_store_cannot_read_is_its_own_refusal() {
    let seeded = Seeded::new();
    let invalid = replay(&seeded.store, &SessionId::from("../elsewhere"), 1)
        .expect_err("an id that is not a name is refused");
    assert!(
        matches!(invalid, ReplayError::Store(StoreError::InvalidId(_))),
        "{invalid:?}"
    );
    assert_eq!(invalid.hint(), "servo session ls shows what is stored");

    // A complete line that does not parse is corruption, not a torn tail, and
    // it is reported without touching the log.
    let path = seeded.dir().join(EVENTS_FILE);
    let mut log = seeded.log_bytes();
    log.extend_from_slice(b"{ not a record }\n");
    fs::write(&path, &log).expect("corrupt the log");
    let corrupt = seeded.replay(1).expect_err("a corrupt log is refused");
    assert!(
        matches!(corrupt, ReplayError::Store(StoreError::Corrupt { .. })),
        "{corrupt:?}"
    );
    assert_eq!(fs::read(&path).expect("the log"), log);
}

/// Every refusal says what went wrong in one line and what to do about it in
/// another, so the command line has the two-line shape the spec fixes.
#[test]
fn every_refusal_names_itself_and_its_fix() {
    let session = SessionId::from("sess_1");
    let hash = Sha256Hex::new("0".repeat(64));
    let blob = BlobRef::new("sha256:blob");
    let refusals = [
        ReplayError::Store(StoreError::NotFound(session.clone())),
        ReplayError::Store(StoreError::Ambiguous {
            prefix: "01".to_owned(),
            matches: vec![session.clone(), SessionId::from("sess_2")],
        }),
        ReplayError::Store(StoreError::Io {
            path: PathBuf::from("/store/events.jsonl"),
            source: std::io::Error::other("denied"),
        }),
        ReplayError::NoSuchEvent { session, seq: 9 },
        ReplayError::NotARequest {
            seq: 3,
            kind: "turn.started".to_owned(),
        },
        ReplayError::NoEncoder {
            seq: 4,
            api: "responses".to_owned(),
        },
        ReplayError::UnsupportedEncoderVersion {
            seq: 5,
            api: "chat_completions".to_owned(),
            recorded: 9,
            supported: SUPPORTED_ENCODER_VERSIONS,
            current: 4,
        },
        ReplayError::InvalidBlob {
            seq: 5,
            field: "messages",
            blob: blob.clone(),
        },
        ReplayError::MissingBlob {
            seq: 6,
            field: "system prompt",
            blob: blob.clone(),
            path: PathBuf::from("/store/blobs/blob"),
        },
        ReplayError::WrongBlob {
            seq: 7,
            field: "tools",
            blob: blob.clone(),
        },
        ReplayError::UnreadableBlob {
            seq: 8,
            field: "messages",
            blob,
            reason: "not the recorded list".to_owned(),
        },
        ReplayError::Transcript {
            seq: 9,
            reason: "the cite and the log disagree".to_owned(),
        },
        ReplayError::Unencodable {
            seq: 10,
            reason: "no".to_owned(),
        },
        ReplayError::Mismatch {
            seq: 11,
            recorded_sha256: hash.clone(),
            recorded_len: 1,
            recomputed_sha256: hash,
            recomputed_len: 2,
        },
    ];
    for refusal in refusals {
        let text = refusal.to_string();
        assert!(!text.is_empty(), "{refusal:?}");
        assert!(!text.contains("error:"), "{text}");
        let hint = refusal.hint();
        assert!(!hint.is_empty(), "{refusal:?}");
        assert!(
            !hint.ends_with('.'),
            "a hint is a fix, not a sentence: {hint}"
        );
    }
    assert!(
        ReplayError::Store(StoreError::Io {
            path: PathBuf::from("/x"),
            source: std::io::Error::other("denied"),
        })
        .source()
        .is_some()
    );
}

/// A provider that encodes with the built-in encoder and answers from a
/// script: a real session's request, on the wire, with no endpoint behind it.
struct Scripted {
    encoder: ChatCompletions,
    script: std::sync::Mutex<std::collections::VecDeque<Vec<ModelDelta>>>,
}

impl Scripted {
    fn new(script: Vec<Vec<ModelDelta>>) -> Arc<Self> {
        Arc::new(Self {
            encoder: encoder(),
            script: std::sync::Mutex::new(script.into_iter().collect()),
        })
    }
}

#[async_trait::async_trait]
impl Provider for Scripted {
    fn id(&self) -> &str {
        crate::DEFAULT_API
    }

    fn encode(&self, request: &ModelRequest) -> servo_agent_plugin_sdk::Result<WireRequest> {
        self.encoder.encode(request)
    }

    fn encoder_version(&self) -> u32 {
        self.encoder.encoder_version()
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> servo_agent_plugin_sdk::Result<
        futures::stream::BoxStream<'static, servo_agent_plugin_sdk::Result<ModelDelta>>,
    > {
        let deltas = self
            .script
            .lock()
            .expect("the script is only locked here")
            .pop_front()
            .expect("the script ran out of replies");
        Ok(Box::pin(futures::stream::iter(deltas.into_iter().map(Ok))))
    }
}

/// A `ModelRequest` hook that does what the task driving a session does when a
/// frontend steers: on the first request it leaves one input in the inbox.
struct SteersOnce {
    inbox: Arc<std::sync::OnceLock<crate::steer::Steering>>,
    left: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::ModelRequestHook for SteersOnce {
    async fn call(
        &self,
        _: servo_agent_plugin_sdk::ModelRequestInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::ModelRequestAnswer> {
        if !self.left.swap(true, std::sync::atomic::Ordering::SeqCst)
            && let Some(steering) = self.inbox.get()
        {
            steering
                .offer(
                    crate::steer::Accepted::plain(servo_agent_plugin_sdk::Input::new(
                        "use the v2 api",
                    )),
                    |_, _| Ok(()),
                )
                .expect("the turn is running, so its inbox is open");
        }
        Ok(servo_agent_plugin_sdk::ModelRequestAnswer::unchanged())
    }
}

/// A `ModelRequest` hook that rewrites what the request carries beyond the
/// prompt: one extra message, and a tool list with nothing in it.
struct Rewrites;

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::ModelRequestHook for Rewrites {
    async fn call(
        &self,
        input: servo_agent_plugin_sdk::ModelRequestInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::ModelRequestAnswer> {
        let mut request = input.request;
        request.messages.push(Message::user("a hook's addition"));
        request.tools.clear();
        Ok(servo_agent_plugin_sdk::ModelRequestAnswer::changed(request))
    }
}

/// A real `Session` over a real store, encoding with the built-in encoder:
/// the loop that writes the record and the replay that checks it, in one
/// process with no fake in between.
fn driven(
    dir: &std::path::Path,
    hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
    replies: Vec<Vec<ModelDelta>>,
) -> (SessionStore, Arc<crate::OpenSession>, Session) {
    let store = SessionStore::at(dir.join("sessions"));
    let open = Arc::new(
        store
            .create(NewSession {
                cwd: dir.display().to_string(),
                model: MODEL.to_owned(),
                provider: "test".to_owned(),
                api: crate::DEFAULT_API.to_owned(),
                servo_version: "0.0.0".to_owned(),
            })
            .expect("a session directory"),
    );
    let id = open.meta().id.clone();
    let settings = SessionSettings {
        session_id: id,
        parent_id: None,
        depth: 0,
        automation: None,
        purpose: None,
        handed_off_from: None,
        source: None,
        cwd: dir.display().to_string(),
        model: MODEL.to_owned(),
        provider: "test".to_owned(),
        api: crate::DEFAULT_API.to_owned(),
        executor: "none".to_owned(),
        servo_version: "0.0.0".to_owned(),
        plugins: Vec::new(),
        params: Map::new(),
        retry: RetryPolicy::immediate(),
        blobs: Some(open.clone()),
        dispatcher: None,
        providers: None,
        hooks,
        hook_timeouts: BTreeMap::new(),
        session_dir: None,
        reasoning: crate::config::ReasoningProfile::default(),
        reasoning_effort: None,
    };
    let prompt = futures::FutureExt::now_or_never(crate::render(
        &servo_agent_plugin_sdk::PromptEnv::new("macos", "aarch64", dir.display().to_string()),
        &servo_agent_plugin_sdk::Contributions::default(),
        &[],
        crate::SYSTEM_PROMPT_WARN_LIMIT,
    ))
    .expect("a prompt with nothing to wait for renders at once");
    // The frontend stores the prompt the session will send before its first
    // event, so the hash the log records always resolves.
    open.write_blob(prompt.text().as_bytes())
        .expect("the prompt blob");
    let session = Session::start(
        settings,
        prompt,
        Scripted::new(replies),
        crate::Shell::new(
            Arc::new(crate::LocalExecutor::new()),
            crate::ShellSettings::new(dir),
        ),
        crate::Emitter::new(open.sink(Arc::new(DiscardEvents))),
    );
    (store, open, session)
}

/// The `seq` of every `model.request` in the session's committed log.
fn request_seqs(store: &SessionStore, open: &crate::OpenSession) -> Vec<u64> {
    store
        .committed(&open.meta().id)
        .expect("the committed log")
        .iter()
        .filter_map(|event| match event.payload {
            EventPayload::ModelRequest { .. } => event.seq(),
            _ => None,
        })
        .collect()
}

fn tool_call(call_id: &str, arguments: &str) -> Vec<ModelDelta> {
    vec![
        ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::from(call_id)),
            name: Some("bash".to_owned()),
            arguments: Some(arguments.to_owned()),
            opaque: None,
        },
        ModelDelta::Finish {
            finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
            usage: Usage::default(),
        },
    ]
}

fn prose(text: &str) -> Vec<ModelDelta> {
    vec![
        ModelDelta::Text(TextDelta::new(text.to_owned())),
        ModelDelta::Finish {
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
        },
    ]
}

/// The loop writes the record and the replay reads it back: a real session
/// with a tool round, both requests replayed byte-for-byte through the real
/// encoder.
#[tokio::test]
async fn a_sessions_request_replays_to_the_bytes_the_encoder_sent() {
    let dir = tempfile::tempdir().expect("temp dir");
    let arguments =
        serde_json::json!({"command": "printf hi", "description": "Print a greeting"}).to_string();
    let (store, open, mut session) = driven(
        dir.path(),
        Vec::new(),
        vec![tool_call("call_1", &arguments), prose("done")],
    );
    session
        .send("run it", &tokio_util::sync::CancellationToken::new())
        .await
        .expect("a turn");

    let seqs = request_seqs(&store, &open);
    assert_eq!(seqs.len(), 2, "a tool round is two requests: {seqs:?}");
    for seq in seqs {
        let replayed = replay(&store, &open.meta().id, seq)
            .unwrap_or_else(|error| panic!("seq {seq} replays: {error}"));
        assert!(replayed.verified(), "seq {seq} matched its record");
    }
}

/// A request built after words were steered into the turn cites the steered
/// message like any other, so it replays to the bytes that were sent: the flag
/// says how the message arrived and changes nothing the encoder reads.
#[tokio::test]
async fn a_request_citing_a_steered_message_replays_to_the_bytes_that_were_sent() {
    let dir = tempfile::tempdir().expect("temp dir");
    let inbox = Arc::new(std::sync::OnceLock::new());
    let hooks = vec![servo_agent_plugin_sdk::RegisteredHook::model_request(
        "steerer",
        Arc::new(SteersOnce {
            inbox: Arc::clone(&inbox),
            left: std::sync::atomic::AtomicBool::new(false),
        }),
    )];
    let (store, open, mut session) =
        driven(dir.path(), hooks, vec![prose("first"), prose("second")]);
    inbox
        .set(session.steering())
        .expect("the inbox is seated once");
    session
        .send("hello", &tokio_util::sync::CancellationToken::new())
        .await
        .expect("a turn");

    let events = store.committed(&open.meta().id).expect("the log");
    assert!(
        events.iter().any(|event| matches!(
            event.payload,
            EventPayload::UserMessage { steered: true, .. }
        )),
        "the turn read the steered words"
    );
    let seqs = request_seqs(&store, &open);
    assert_eq!(seqs.len(), 2, "one round before the words, one after");
    for seq in seqs {
        let replayed = replay(&store, &open.meta().id, seq)
            .unwrap_or_else(|error| panic!("seq {seq} replays: {error}"));
        assert!(replayed.verified(), "seq {seq} matched its record");
    }
    let second = replay(&store, &open.meta().id, request_seqs(&store, &open)[1])
        .expect("the second request replays");
    let body: Value = serde_json::from_slice(&second.body).expect("json");
    let last = body["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .expect("a last message");
    assert_eq!(last["role"], "user");
    assert_eq!(last["content"], "use the v2 api");
}

/// A shell error carries the path it refused, and that path can hold a control
/// character: the transcript the model reads is stripped, and the replay has
/// to build the same text from the log or an intact request looks tampered
/// with. Here the call names a directory containing a carriage return.
#[tokio::test]
async fn a_shell_error_in_a_path_replays_as_the_live_transcript_sent_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let missing = format!("no\rsuch-directory-{}", std::process::id());
    let arguments = serde_json::json!({
        "command": "true",
        "description": "Run in a directory that does not exist",
        "dir": missing,
    })
    .to_string();
    let (store, open, mut session) = driven(
        dir.path(),
        Vec::new(),
        vec![tool_call("call_1", &arguments), prose("done")],
    );
    session
        .send("run it", &tokio_util::sync::CancellationToken::new())
        .await
        .expect("a turn");

    // The log keeps the note the shell made; the model's copy has the
    // carriage return stripped, which is what a fold of the log builds.
    let events = store.committed(&open.meta().id).expect("the log");
    let note = events
        .iter()
        .find_map(|event| match &event.payload {
            EventPayload::ToolFinished {
                outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
                ..
            } => Some(output_inline.clone()),
            _ => None,
        })
        .expect("a recorded result");
    assert!(
        note.contains(&missing),
        "the shell's error names the path it refused, carriage return and all: {note:?}"
    );

    // The request after the result carries the model's copy of that note. If
    // the live transcript and the fold disagreed about it, the replayed bytes
    // would not hash to the recorded fingerprint.
    let seqs = request_seqs(&store, &open);
    let second = *seqs.last().expect("a second request");
    let replayed =
        replay(&store, &open.meta().id, second).expect("the request after a shell error replays");
    assert!(replayed.verified());
    let body: Value = serde_json::from_slice(&replayed.body).expect("json");
    let result = body["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .rev()
        .find_map(|message| message["content"].as_str())
        .expect("the tool result the model read");
    let stripped = missing.replace('\r', "");
    assert!(
        result.contains(&stripped),
        "the path reaches the model without the carriage return: {result:?}"
    );
    assert!(
        !result.contains('\r'),
        "no carriage return reaches the wire: {result:?}"
    );
}

/// A `ModelRequest` hook that rewrites the message list and the tool list is
/// recorded and replayed as sent: the record cites the post-hook lists, and
/// the replay sends them instead of the transcript and the built-in schema.
#[tokio::test]
async fn a_hook_that_rewrites_messages_and_tools_replays_as_sent() {
    let dir = tempfile::tempdir().expect("temp dir");
    let hooks = vec![servo_agent_plugin_sdk::RegisteredHook::model_request(
        "guard",
        Arc::new(Rewrites),
    )];
    let (store, open, mut session) =
        driven(dir.path(), hooks, vec![prose("done"), prose("done again")]);
    session
        .send("first", &tokio_util::sync::CancellationToken::new())
        .await
        .expect("a turn");
    session
        .send("second", &tokio_util::sync::CancellationToken::new())
        .await
        .expect("a second turn");

    let events = store.committed(&open.meta().id).expect("the log");
    let requests: Vec<(u64, bool, bool)> = events
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::ModelRequest {
                messages_blob,
                tools_blob,
                ..
            } => Some((event.seq()?, messages_blob.is_some(), tools_blob.is_some())),
            _ => None,
        })
        .collect();
    assert_eq!(requests.len(), 2, "one request per turn: {requests:?}");
    for (seq, has_messages, has_tools) in &requests {
        assert!(*has_messages, "seq {seq} cites the messages the hook sent");
        assert!(*has_tools, "seq {seq} cites the emptied tool list");
    }

    for (seq, _, _) in requests {
        let replayed =
            replay(&store, &open.meta().id, seq).expect("a hook-rewritten request replays");
        assert!(replayed.verified());
        let body: Value = serde_json::from_slice(&replayed.body).expect("json");
        assert!(
            body.get("tools").is_none(),
            "the hook's empty tool list is what was sent"
        );
        let texts: Vec<&str> = body["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .filter_map(|message| message["content"].as_str())
            .collect();
        assert!(
            texts.contains(&"a hook's addition"),
            "the hook's message is in the body: {texts:?}"
        );
    }
}

/// A replay reports the check it made instead of leaving it to the reader to
/// assume, so a record whose fingerprints disagree cannot read as verified.
#[test]
fn a_replay_states_whether_its_bytes_match_the_record() {
    let mut replayed = Replay {
        seq: 7,
        turn_id: TurnId::from("turn_1"),
        req_id: ReqId::from("req_7"),
        attempt: 1,
        provider: "test".to_owned(),
        api: crate::DEFAULT_API.to_owned(),
        encoder_version: encoder().encoder_version(),
        model: MODEL.to_owned(),
        messages: 1,
        system_prompt_sha256: sha256_hex(PROMPT.as_bytes()),
        recorded_sha256: Sha256Hex::new("a".repeat(64)),
        recorded_len: 2,
        recomputed_sha256: Sha256Hex::new("a".repeat(64)),
        recomputed_len: 2,
        body: b"{}".to_vec(),
    };
    assert!(replayed.verified());
    assert_eq!(replayed.body_text(), "{}");
    replayed.recomputed_len = 3;
    assert!(
        !replayed.verified(),
        "a length that disagrees is not verified"
    );
}

/// A request recorded before every request cited its tools carried the `bash` schema of
/// that time, down to the byte.
#[test]
fn a_request_that_cites_no_tools_replays_with_the_schema_it_was_sent_with() {
    let tools = serde_json::to_vec(&uncited_tools()).expect("serializes");
    assert_eq!(
        sha256_hex(&tools).as_str(),
        "08f590455bfca0611c6f862aebbf40419dfc10a9d7b15cc9ee71c62bb2aaca35"
    );
    assert_ne!(uncited_tools(), ToolDefinition::bash());
}
