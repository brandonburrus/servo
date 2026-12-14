//! Rebuilding a stored `model.request` from the log it was recorded in.
//!
//! The body bytes are never stored — a session keeps a fingerprint, not a copy —
//! so the only honest way to show what a request was is to encode it again from
//! the inputs the record names and check the bytes against the fingerprint it
//! stored. The inputs are the prompt the blob store holds under
//! `system_prompt_sha256`, the messages the transcript holds under `message_ids`,
//! the `bash` tool schema, and the `params` the event carries.
//!
//! Everything here reads without the writer's lock. A session someone is running
//! right now is exactly the one worth inspecting, and the log is append-only with
//! one committed record per line, so what a reader sees is what was committed: a
//! torn tail is left alone rather than repaired ([`SessionStore::committed`]).
//!
//! A replay either reproduces the recorded bytes or it is an error. There is no
//! "best effort" body: presenting bytes that were not verified as the request that
//! was sent is the one answer that would be worse than no answer.

use std::fmt;
use std::io;
use std::path::PathBuf;

use serde_json::Map;
use servo_agent_sdk::{
    BlobRef, Event, EventPayload, Message, ModelRequest, MsgId, ReqId, SessionId, Sha256Hex,
    ToolDefinition, TurnId,
};

use crate::fold::fold;
use crate::hash::sha256_hex;
use crate::provider::{ENCODER_VERSION, encode_body};
use crate::store::{self, SessionStore, StoreError};

/// One request, re-encoded and checked against the fingerprint the log kept.
///
/// Only [`replay`] builds one, and only when the bytes it encoded hash and count
/// to exactly what the event recorded: every `Replay` that exists is verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replay {
    /// The `seq` of the `model.request` event this came from.
    pub seq: u64,
    pub turn_id: TurnId,
    pub req_id: ReqId,
    pub attempt: u32,
    /// The configured endpoint name the session sent through.
    pub provider: String,
    /// The encoder implementation that wrote the bytes.
    pub api: String,
    /// The encoder version that wrote them, which this build shares.
    pub encoder_version: u32,
    /// The wire model id.
    pub model: String,
    /// How many transcript messages the request carried.
    pub messages: usize,
    /// The blob the system prompt was read from.
    pub system_prompt_sha256: Sha256Hex,
    /// The fingerprint the event recorded.
    pub recorded_sha256: Sha256Hex,
    pub recorded_len: u64,
    /// The fingerprint of the bytes this build just encoded.
    pub recomputed_sha256: Sha256Hex,
    pub recomputed_len: u64,
    /// The wire body, byte for byte as the encoder produced it.
    pub body: Vec<u8>,
}

impl Replay {
    /// Whether the re-encoded bytes are the recorded ones.
    ///
    /// Always true for a `Replay` that came from [`replay`]; it is a method so a
    /// caller reading the report states the check instead of assuming it.
    #[must_use]
    pub fn verified(&self) -> bool {
        self.recorded_sha256 == self.recomputed_sha256 && self.recorded_len == self.recomputed_len
    }

    /// The body as text, lossily: the encoder writes JSON, so this is what a
    /// person reads, and [`Replay::verified`] is what says it is exact.
    #[must_use]
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Why a stored request could not be replayed as recorded.
///
/// Every one of these is a refusal: none of them hands back a body, because a
/// body that failed any of these checks is not the request the session sent.
#[derive(Debug)]
pub enum ReplayError {
    /// The session could not be read at all.
    Store(StoreError),
    /// The session has no event at that `seq`.
    NoSuchEvent { session: SessionId, seq: u64 },
    /// The event at that `seq` is something else, and there is no body to rebuild.
    NotARequest { seq: u64, kind: String },
    /// No encoder in this build implements the `api` the event names.
    NoEncoder { seq: u64, api: String },
    /// The encoder that wrote the bytes has since changed what it writes, so this
    /// build's bytes are not comparable with the recorded fingerprint.
    EncoderVersion {
        seq: u64,
        api: String,
        recorded: u32,
        current: u32,
    },
    /// The blob the request's prompt was stored in is not in the session.
    MissingBlob {
        seq: u64,
        blob: BlobRef,
        path: PathBuf,
    },
    /// The blob is there but does not hash to the name it is stored under.
    WrongBlob { seq: u64, blob: BlobRef },
    /// The stored prompt is not text, so there is nothing the encoder could have
    /// been handed.
    PromptNotText { seq: u64, blob: BlobRef },
    /// The log no longer holds the messages the request cites, or holds a
    /// different set than the cite names.
    Transcript {
        seq: u64,
        /// What the cite and the log disagree about.
        reason: String,
    },
    /// The encoder refused the rebuilt request.
    Unencodable { seq: u64, reason: String },
    /// The bytes this build encoded are not the bytes the session sent.
    Mismatch {
        seq: u64,
        recorded_sha256: Sha256Hex,
        recorded_len: u64,
        recomputed_sha256: Sha256Hex,
        recomputed_len: u64,
    },
}

impl ReplayError {
    /// What to do about it, as the one hint line the command line prints.
    #[must_use]
    pub fn hint(&self) -> &'static str {
        match self {
            Self::Store(StoreError::NotFound(_) | StoreError::InvalidId(_)) => {
                "`servo session ls` shows what is stored"
            }
            Self::Store(StoreError::Ambiguous { .. }) => "type more of the id to name one session",
            Self::Store(_) => "check that the session directory is readable",
            Self::NoSuchEvent { .. } => {
                "`servo session ls --json` and the session's log name its events"
            }
            Self::NotARequest { .. } => "it is the `seq` of a `model.request` event",
            Self::NoEncoder { .. } => {
                "this build encodes with the apis it lists; replay needs the one that wrote the bytes"
            }
            Self::EncoderVersion { .. } => {
                "the bytes changed with the encoder; only a build that writes the recorded version can verify them"
            }
            Self::MissingBlob { .. } => {
                "the prompt the request recorded was never stored, or the blobs were removed; the request cannot be rebuilt"
            }
            Self::WrongBlob { .. } => {
                "the blob was changed under its own name; the stored prompt is not the one that was sent"
            }
            Self::PromptNotText { .. } => {
                "the blob the request cites is not the prompt it recorded"
            }
            Self::Transcript { .. } => {
                "the log no longer holds the transcript this request was built from"
            }
            Self::Unencodable { .. } => "the recorded inputs cannot be encoded by this build",
            Self::Mismatch { .. } => {
                "the inputs the record carries do not reproduce its bytes: the log, the blobs, or the encoder's configured `extra_body` differ from what the request was sent with"
            }
        }
    }
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => write!(f, "{error}"),
            Self::NoSuchEvent { session, seq } => {
                write!(f, "session {session} has no event {seq}")
            }
            Self::NotARequest { seq, kind } => {
                write!(
                    f,
                    "the event at seq {seq} is a `{kind}`, not a `model.request`"
                )
            }
            Self::NoEncoder { seq, api } => write!(
                f,
                "the request at seq {seq} was encoded by `{api}`, which no encoder in this build implements"
            ),
            Self::EncoderVersion {
                seq,
                api,
                recorded,
                current,
            } => write!(
                f,
                "the request at seq {seq} was encoded by `{api}` version {recorded}, and this build encodes version {current}"
            ),
            Self::MissingBlob { seq, blob, path } => write!(
                f,
                "the system prompt for the request at seq {seq} is missing: no blob {blob} at {}",
                path.display()
            ),
            Self::WrongBlob { seq, blob } => write!(
                f,
                "the blob {blob} the request at seq {seq} cites does not hash to its own name"
            ),
            Self::PromptNotText { seq, blob } => write!(
                f,
                "the blob {blob} the request at seq {seq} cites is not a system prompt"
            ),
            Self::Transcript { seq, reason } => write!(
                f,
                "the request at seq {seq} cannot be rebuilt from the log: {reason}"
            ),
            Self::Unencodable { seq, reason } => {
                write!(f, "the request at seq {seq} could not be encoded: {reason}")
            }
            Self::Mismatch {
                seq,
                recorded_sha256,
                recorded_len,
                recomputed_sha256,
                recomputed_len,
            } => write!(
                f,
                "the replayed body does not match the record at seq {seq}: recorded sha256:{recorded_sha256} ({recorded_len} B), replayed sha256:{recomputed_sha256} ({recomputed_len} B)"
            ),
        }
    }
}

impl std::error::Error for ReplayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            _ => None,
        }
    }
}

impl From<StoreError> for ReplayError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// Rebuild the `model.request` at `seq` and check it against the recorded bytes.
///
/// Reads the session without taking its writer lock: a committed request in a
/// session another process is running is still a committed record, and inspecting
/// one must not need the writer to stop.
///
/// # Errors
///
/// Any [`ReplayError`]: a `seq` that names no event or another kind of event, an
/// encoder this build cannot reproduce, a prompt blob that is missing or altered,
/// a transcript the log no longer holds, or bytes that do not match the recorded
/// fingerprint. None of them returns a body.
pub fn replay(store: &SessionStore, session: &SessionId, seq: u64) -> Result<Replay, ReplayError> {
    let dir = store.dir(session)?;
    let events = store.committed(session)?;
    let position = events
        .iter()
        .position(|event| event.seq == Some(seq))
        .ok_or_else(|| ReplayError::NoSuchEvent {
            session: session.clone(),
            seq,
        })?;
    let event = &events[position];
    let EventPayload::ModelRequest {
        turn_id,
        req_id,
        attempt,
        provider,
        api,
        encoder_version,
        model,
        message_ids,
        params,
        system_prompt_sha256,
        body_sha256,
        body_len,
    } = &event.payload
    else {
        return Err(ReplayError::NotARequest {
            seq,
            kind: kind_of(&event.payload),
        });
    };

    if !crate::AVAILABLE_APIS.contains(&api.as_str()) {
        return Err(ReplayError::NoEncoder {
            seq,
            api: api.clone(),
        });
    }
    if *encoder_version != ENCODER_VERSION {
        return Err(ReplayError::EncoderVersion {
            seq,
            api: api.clone(),
            recorded: *encoder_version,
            current: ENCODER_VERSION,
        });
    }

    // The prompt is content-addressed, so the hash names the bytes it was stored
    // under: a blob that is not there, or that no longer hashes to its name, is a
    // prompt the model did not read.
    let prompt_blob = BlobRef::new(format!("sha256:{system_prompt_sha256}"));
    let prompt_bytes = match store::read_blob_in(&dir, &prompt_blob) {
        Ok(bytes) => bytes,
        Err(StoreError::Io { path, source }) if source.kind() == io::ErrorKind::NotFound => {
            return Err(ReplayError::MissingBlob {
                seq,
                blob: prompt_blob,
                path,
            });
        }
        Err(error) => return Err(ReplayError::Store(error)),
    };
    if sha256_hex(&prompt_bytes) != *system_prompt_sha256 {
        return Err(ReplayError::WrongBlob {
            seq,
            blob: prompt_blob,
        });
    }
    let system_prompt =
        String::from_utf8(prompt_bytes).map_err(|_| ReplayError::PromptNotText {
            seq,
            blob: prompt_blob,
        })?;

    let messages = transcript(&events[..position], message_ids, seq)?;
    let request = ModelRequest {
        system_prompt,
        messages,
        tools: ToolDefinition::bash(),
        params: params.clone(),
    };
    // The one input the recipe does not carry: the endpoint's `extra_body` is
    // merged by the encoder, and the record names the request's own `params` only.
    // An endpoint that set one encodes to bytes this cannot reproduce, which the
    // fingerprint catches rather than passing off as the recorded body.
    let wire =
        encode_body(model, &Map::new(), &request).map_err(|error| ReplayError::Unencodable {
            seq,
            reason: error.to_string(),
        })?;
    let recomputed_sha256 = sha256_hex(&wire.body);
    let recomputed_len = wire.body.len() as u64;
    if recomputed_sha256 != *body_sha256 || recomputed_len != *body_len {
        return Err(ReplayError::Mismatch {
            seq,
            recorded_sha256: body_sha256.clone(),
            recorded_len: *body_len,
            recomputed_sha256,
            recomputed_len,
        });
    }

    Ok(Replay {
        seq,
        turn_id: turn_id.clone(),
        req_id: req_id.clone(),
        attempt: *attempt,
        provider: provider.clone(),
        api: api.clone(),
        encoder_version: *encoder_version,
        model: model.clone(),
        messages: request.messages.len(),
        system_prompt_sha256: system_prompt_sha256.clone(),
        recorded_sha256: body_sha256.clone(),
        recorded_len: *body_len,
        recomputed_sha256,
        recomputed_len,
        body: wire.body,
    })
}

/// The transcript a request was built from, rebuilt from the log before it.
///
/// `cited` is the `message_ids` the request recorded, which names every message
/// the session had logged at the time and none it had not. The fold of the events
/// ahead of the request therefore has to name exactly those ids, in that order:
/// anything else means the log is no longer the log that request was built from,
/// and a body built from it would be a guess.
fn transcript(events: &[Event], cited: &[MsgId], seq: u64) -> Result<Vec<Message>, ReplayError> {
    let snapshot = fold(events.iter().cloned());
    let logged: Vec<&MsgId> = snapshot.ids.iter().flatten().collect();
    let reconciled = logged.len() == cited.len()
        && logged
            .iter()
            .zip(cited)
            .all(|(logged, cited)| **logged == *cited);
    if !reconciled {
        return Err(ReplayError::Transcript {
            seq,
            reason: format!(
                "the request cites {} message(s), and the log holds {} with ids before it",
                cited.len(),
                logged.len()
            ),
        });
    }
    Ok(snapshot.messages)
}

/// The `type` a payload carries on the log line, so a refusal can name what it
/// found instead.
fn kind_of(payload: &EventPayload) -> String {
    serde_json::to_value(payload)
        .ok()
        .and_then(|value| {
            value
                .get("type")
                .and_then(|kind| kind.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "unknown".to_owned())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::error::Error as _;
    use std::fs;
    use std::sync::Arc;

    use serde_json::{Map, Value};
    use servo_agent_sdk::{CallId, ContentPart, FinishReason, Provider, ReqId, TurnId, Usage};

    use super::*;
    use crate::events::{DiscardEvents, Emitter};
    use crate::fold::tool_result_text;
    use crate::provider::ChatCompletions;
    use crate::store::{BLOBS_DIR, EVENTS_FILE, NewSession};

    const PROMPT: &str = "You are servo.";
    const MODEL: &str = "scenario";

    /// The encoder a session would have used, with no endpoint behind it.
    fn encoder() -> ChatCompletions {
        let endpoint = crate::Endpoint {
            api: crate::DEFAULT_API.to_owned(),
            base_url: "http://127.0.0.1:1/v1".to_owned(),
            api_key_env: "SERVO_TEST_KEY".to_owned(),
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
        cited: Vec<String>,
        params: Map<String, Value>,
        sha: Option<Sha256Hex>,
        len: Option<u64>,
        api: String,
        encoder_version: u32,
        prompt_hash: Option<Sha256Hex>,
    }

    impl Recipe {
        fn new(prompt: &str, messages: Vec<Message>, cited: &[&str]) -> Self {
            Self {
                prompt: prompt.to_owned(),
                messages,
                cited: cited.iter().map(|id| (*id).to_owned()).collect(),
                params: Map::new(),
                sha: None,
                len: None,
                api: crate::DEFAULT_API.to_owned(),
                encoder_version: encoder().encoder_version(),
                prompt_hash: None,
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
            emitter.commit(EventPayload::SessionCreated {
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
            self.emitter.commit(EventPayload::UserMessage {
                msg_id: MsgId::from(msg_id),
                content,
            });
        }

        fn answer(&self, msg_id: &str, text: &str) {
            self.emitter.commit(EventPayload::ModelResponse {
                req_id: ReqId::from("req_1"),
                msg_id: MsgId::from(msg_id),
                text: text.to_owned(),
                reasoning: None,
                thought_ms: None,
                tool_calls: Vec::new(),
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::default(),
                latency_ms: 1,
                raw_blob: BlobRef::new("sha256:raw"),
                interrupted: false,
            });
        }

        fn result(&self, call_id: &str) {
            self.emitter.commit(EventPayload::ToolFinished {
                call_id: CallId::from(call_id),
                exit_code: Some(0),
                signal: None,
                timed_out: false,
                interrupted: false,
                shell_reset: false,
                cwd: None,
                duration_ms: 1,
                output_inline: "a.txt".to_owned(),
                output_path: None,
                output_bytes: 5,
                output_lines: 1,
                binary: false,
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

        /// Record one request the way the loop does: encode the request, hash the
        /// bytes, commit the recipe, and return the `seq` it landed at.
        fn record(&self, recipe: Recipe) -> u64 {
            let request = ModelRequest {
                system_prompt: recipe.prompt.clone(),
                messages: recipe.messages,
                tools: ToolDefinition::bash(),
                params: recipe.params.clone(),
            };
            let wire = encoder().encode(&request).expect("the request encodes");
            let seq = self.emitter.next_seq();
            self.emitter.commit(EventPayload::ModelRequest {
                turn_id: TurnId::from("turn_1"),
                req_id: ReqId::from(format!("req_{seq}")),
                attempt: 1,
                provider: "test".to_owned(),
                api: recipe.api,
                encoder_version: recipe.encoder_version,
                model: MODEL.to_owned(),
                message_ids: recipe.cited.into_iter().map(MsgId::from).collect(),
                params: recipe.params,
                system_prompt_sha256: recipe
                    .prompt_hash
                    .unwrap_or_else(|| sha256_hex(recipe.prompt.as_bytes())),
                body_sha256: recipe.sha.unwrap_or_else(|| sha256_hex(&wire.body)),
                body_len: recipe.len.unwrap_or(wire.body.len() as u64),
            });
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
            .encode(&ModelRequest {
                system_prompt: PROMPT.to_owned(),
                messages,
                tools: ToolDefinition::bash(),
                params: Map::new(),
            })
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
                content: "checking".to_owned(),
                tool_calls: Vec::new(),
                reasoning: None,
            },
            // The folded result is the header plus the output, not the raw
            // output: a replay that skipped the header would send a different
            // message than the session did.
            Message::Tool {
                tool_call_id: CallId::from("call_1"),
                content: tool_result_text(Some(0), None, false, false, 1, "a.txt"),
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
            matches!(&error, ReplayError::MissingBlob { seq: reported, .. } if *reported == seq),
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
        assert!(matches!(error, ReplayError::WrongBlob { .. }), "{error:?}");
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
            matches!(&error, ReplayError::PromptNotText { .. }),
            "{error:?}"
        );
        assert!(error.to_string().contains(&hash.to_string()), "{error}");
    }

    /// The encoder that wrote the bytes has since changed what it writes, so this
    /// build's output is not comparable with the recorded fingerprint.
    #[test]
    fn a_request_an_older_encoder_wrote_is_refused_naming_both_versions() {
        let seeded = Seeded::new();
        seeded.say("msg_1", "hi");
        let older = encoder().encoder_version() - 1;
        let seq = seeded.record(Recipe {
            encoder_version: older,
            ..Recipe::new(PROMPT, vec![user("hi")], &["msg_1"])
        });

        let error = seeded.replay(seq).expect_err("an older encoder is refused");
        assert!(
            matches!(
                &error,
                ReplayError::EncoderVersion { recorded, current, .. }
                    if *recorded == older && *current == encoder().encoder_version()
            ),
            "{error:?}"
        );
        let text = error.to_string();
        assert!(text.contains(&format!("version {older}")), "{text}");
        assert!(
            text.contains(&format!("version {}", encoder().encoder_version())),
            "{text}"
        );
    }

    /// An `api` no encoder in this build implements has no bytes to reproduce.
    #[test]
    fn a_request_an_encoder_this_build_lacks_is_refused() {
        let seeded = Seeded::new();
        seeded.say("msg_1", "hi");
        let seq = seeded.record(Recipe {
            api: "responses".to_owned(),
            ..Recipe::new(PROMPT, vec![user("hi")], &["msg_1"])
        });

        let error = seeded
            .replay(seq)
            .expect_err("an unknown encoder is refused");
        assert!(
            matches!(&error, ReplayError::NoEncoder { api, .. } if api == "responses"),
            "{error:?}"
        );
        assert!(error.to_string().contains("`responses`"), "{error}");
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
        assert!(error.to_string().contains("`user.message`"), "{error}");
        assert!(
            error.to_string().contains("not a `model.request`"),
            "{error}"
        );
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

    /// The encoder can still refuse what the record describes — an image part in
    /// a transcript this build cannot send — and that refusal names the seq rather
    /// than passing the error off as a mismatch.
    #[test]
    fn a_request_this_build_cannot_encode_is_refused_as_such() {
        let seeded = Seeded::new();
        seeded.say_parts(
            "msg_1",
            vec![ContentPart::Image {
                media_type: "image/png".to_owned(),
                blob: "sha256:img".to_owned(),
            }],
        );
        // The record is written without encoding first: the point is what happens
        // when the rebuild cannot produce bytes at all.
        let seq = seeded.emitter.next_seq();
        seeded.emitter.commit(EventPayload::ModelRequest {
            turn_id: TurnId::from("turn_1"),
            req_id: ReqId::from("req_2"),
            attempt: 1,
            provider: "test".to_owned(),
            api: crate::DEFAULT_API.to_owned(),
            encoder_version: encoder().encoder_version(),
            model: MODEL.to_owned(),
            message_ids: vec![MsgId::from("msg_1")],
            params: Map::new(),
            system_prompt_sha256: sha256_hex(PROMPT.as_bytes()),
            body_sha256: Sha256Hex::new("0".repeat(64)),
            body_len: 0,
        });

        let error = seeded.replay(seq).expect_err("an image is not encodable");
        assert!(
            matches!(&error, ReplayError::Unencodable { seq: reported, .. } if *reported == seq),
            "{error:?}"
        );
        assert!(
            error.to_string().contains("could not be encoded"),
            "{error}"
        );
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
        assert_eq!(invalid.hint(), "`servo session ls` shows what is stored");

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
            ReplayError::EncoderVersion {
                seq: 5,
                api: "chat-completions".to_owned(),
                recorded: 1,
                current: 3,
            },
            ReplayError::MissingBlob {
                seq: 6,
                blob: blob.clone(),
                path: PathBuf::from("/store/blobs/blob"),
            },
            ReplayError::WrongBlob {
                seq: 7,
                blob: blob.clone(),
            },
            ReplayError::PromptNotText { seq: 8, blob },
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
}
