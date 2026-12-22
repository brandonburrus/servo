//! Rebuilding a stored `model.request` from the log it was recorded in.
//!
//! The body bytes are never stored — a session keeps a fingerprint, not a copy —
//! so the only honest way to show what a request was is to encode it again from
//! the inputs the record names and check the bytes against the fingerprint it
//! stored. The inputs are the prompt the blob store holds under
//! `system_prompt_sha256`, the messages — the list `messages_blob` cites when a
//! hook rewrote one, and otherwise the transcript `message_ids` names — the tool
//! list `tools_blob` cites or else the built-in `bash` schema, and the `params`
//! the event carries.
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
    BlobRef, ContentPart, Event, EventPayload, Message, ModelRequest, MsgId, ReqId, SessionId,
    Sha256Hex, ToolDefinition, TurnId,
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
    /// Replay covers only the built-in encoder, and the event names another `api`.
    NoEncoder { seq: u64, api: String },
    /// The encoder that wrote the bytes has since changed what it writes, so this
    /// build's bytes are not comparable with the recorded fingerprint.
    EncoderVersion {
        seq: u64,
        api: String,
        recorded: u32,
        current: u32,
    },
    /// A blob the request cites is not a content address, so it names no file
    /// the store may read: a record that holds one is called what it is rather
    /// than looking like a missing blob.
    InvalidBlob {
        seq: u64,
        field: &'static str,
        blob: BlobRef,
    },
    /// A blob the request cites is not in the session.
    MissingBlob {
        seq: u64,
        /// Which recorded input the blob holds: the `system prompt`, `messages`,
        /// or `tools`.
        field: &'static str,
        blob: BlobRef,
        path: PathBuf,
    },
    /// The blob is there but does not hash to the name it is stored under.
    WrongBlob {
        seq: u64,
        field: &'static str,
        blob: BlobRef,
    },
    /// The blob holds bytes its field cannot be read from: a prompt that is not
    /// text, or a list that is not the JSON the record wrote.
    UnreadableBlob {
        seq: u64,
        field: &'static str,
        blob: BlobRef,
        reason: String,
    },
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
                "a request a plugin's provider encoded cannot be rebuilt or verified"
            }
            Self::EncoderVersion { .. } => {
                "the bytes changed with the encoder; only a build that writes the recorded version can verify them"
            }
            Self::InvalidBlob { .. } => "a blob is named by the sha256 of its own bytes",
            Self::MissingBlob { .. } => {
                "the input the request recorded was never stored, or the blobs were removed; the request cannot be rebuilt"
            }
            Self::WrongBlob { .. } => {
                "the blob was changed under its own name; it is not the bytes the request was sent with"
            }
            Self::UnreadableBlob { .. } => {
                "the blob the request cites does not hold what its field recorded"
            }
            Self::Transcript { .. } => {
                "the log no longer holds the transcript this request was built from"
            }
            Self::Unencodable { .. } => "the recorded inputs cannot be encoded by this build",
            Self::Mismatch { .. } => {
                "the inputs the record carries do not reproduce its bytes: the log, the blobs, or the encoder's configured `extra_body` differ from what the request was sent with, or a newer build wrote an input this one does not know"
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
                "the request at seq {seq} was encoded by `{api}`, and replay covers only the built-in `chat_completions` encoder"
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
            Self::InvalidBlob { seq, field, blob } => write!(
                f,
                "the {field} for the request at seq {seq} is recorded as {blob}, which is not a content address"
            ),
            Self::MissingBlob {
                seq,
                field,
                blob,
                path,
            } => write!(
                f,
                "the {field} for the request at seq {seq} is missing: no blob {blob} at {}",
                path.display()
            ),
            Self::WrongBlob { seq, field, blob } => write!(
                f,
                "the {field} for the request at seq {seq} cites {blob}, which does not hash to its own name"
            ),
            Self::UnreadableBlob {
                seq,
                field,
                blob,
                reason,
            } => write!(
                f,
                "the {field} for the request at seq {seq} cannot be read from {blob}: {reason}"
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
/// encoder this build cannot reproduce, a blob the record cites that is missing,
/// altered, or unreadable, a transcript the log no longer holds, or bytes that do
/// not match the recorded fingerprint. None of them returns a body.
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
        messages_blob,
        tools_blob,
        params,
        reasoning_effort,
        cache_markers,
        dialect,
        system_prompt_sha256,
        body_sha256,
        body_len,
        ..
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
    let prompt_bytes = blob_bytes(&dir, &prompt_blob, seq, "system prompt")?;
    let system_prompt =
        String::from_utf8(prompt_bytes).map_err(|error| ReplayError::UnreadableBlob {
            seq,
            field: "system prompt",
            blob: prompt_blob,
            reason: format!("the bytes are not UTF-8: {error}"),
        })?;

    // What a `ModelRequest` hook left in the request is stored beside it: the
    // transcript the ids cite is what the round was built from, not what was sent
    // if a hook rewrote it, and a tool list a hook emptied or replaced is not the
    // built-in schema. Absent, the record carries no rewrite to replay.
    let messages = match messages_blob {
        Some(blob) => blob_json(&dir, blob, seq, "messages")?,
        None => transcript(&events[..position], message_ids, seq)?,
    };
    let tools = match tools_blob {
        Some(blob) => blob_json(&dir, blob, seq, "tools")?,
        None => ToolDefinition::bash(),
    };
    // The files a person attached are cited by hash and read the same way the
    // prompt is: a blob that is gone, or that no longer hashes to its name, is not
    // what the model was sent. A list that left an attachment out cites none.
    let media = attachments_of(&dir, &messages, seq)?;
    let request = ModelRequest {
        system_prompt,
        messages,
        tools,
        params: params.clone(),
        reasoning_effort: reasoning_effort.clone(),
        cache_markers: *cache_markers,
        media,
        dialect: *dialect,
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

/// The bytes a blob the record cites holds.
///
/// The reference is a content address, so the name is also the check: bytes that
/// do not hash to the name they were stored under are not what the record says
/// was sent, whatever they say. [`store::read_blob_in`] refuses a reference that
/// is not an address before it touches the filesystem.
fn blob_bytes(
    dir: &std::path::Path,
    blob: &BlobRef,
    seq: u64,
    field: &'static str,
) -> Result<Vec<u8>, ReplayError> {
    let bytes = match store::read_blob_in(dir, blob) {
        Ok(bytes) => bytes,
        Err(StoreError::Io { path, source }) if source.kind() == io::ErrorKind::NotFound => {
            return Err(ReplayError::MissingBlob {
                seq,
                field,
                blob: blob.clone(),
                path,
            });
        }
        Err(StoreError::InvalidBlob(rejected)) => {
            return Err(ReplayError::InvalidBlob {
                seq,
                field,
                blob: rejected,
            });
        }
        Err(error) => return Err(ReplayError::Store(error)),
    };
    if BlobRef::new(format!("sha256:{}", sha256_hex(&bytes))) != *blob {
        return Err(ReplayError::WrongBlob {
            seq,
            field,
            blob: blob.clone(),
        });
    }
    Ok(bytes)
}

/// The bytes behind every attachment `messages` cite, read and checked.
fn attachments_of(
    dir: &std::path::Path,
    messages: &[Message],
    seq: u64,
) -> Result<servo_agent_sdk::Media, ReplayError> {
    let mut media = servo_agent_sdk::Media::default();
    for message in messages {
        let Message::User { content, .. } = message else {
            continue;
        };
        for part in content {
            let (ContentPart::Image { blob, .. }
            | ContentPart::Document { blob, .. }
            | ContentPart::Audio { blob, .. }) = part
            else {
                continue;
            };
            if media.get(blob).is_none() {
                media.insert(blob.clone(), blob_bytes(dir, blob, seq, "attachment")?);
            }
        }
    }
    Ok(media)
}

/// One of the lists a rewritten request is stored in: the JSON array of the
/// canonical `Message` or `ToolDefinition` values the record wrote.
fn blob_json<T: serde::de::DeserializeOwned>(
    dir: &std::path::Path,
    blob: &BlobRef,
    seq: u64,
    field: &'static str,
) -> Result<T, ReplayError> {
    let bytes = blob_bytes(dir, blob, seq, field)?;
    serde_json::from_slice(&bytes).map_err(|error| ReplayError::UnreadableBlob {
        seq,
        field,
        blob: blob.clone(),
        reason: format!("not the recorded list: {error}"),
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
    use servo_agent_sdk::{
        CallId, ContentPart, FinishReason, ModelDelta, Provider, ReqId, TurnId, Usage, WireRequest,
    };

    use super::*;
    use crate::events::{DiscardEvents, Emitter};
    use crate::fold::tool_result_text;
    use crate::provider::ChatCompletions;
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
        reasoning_effort: Option<servo_agent_sdk::ReasoningEffort>,
        cache_markers: bool,
        dialect: servo_agent_sdk::Dialect,
        sha: Option<Sha256Hex>,
        len: Option<u64>,
        api: String,
        encoder_version: u32,
        prompt_hash: Option<Sha256Hex>,
        /// Store the sent messages in a blob and cite it, the way the loop records
        /// a list a `ModelRequest` hook rewrote.
        messages_blob: bool,
        /// Store the sent tools in a blob and cite it.
        tools_blob: bool,
    }

    impl Recipe {
        fn new(prompt: &str, messages: Vec<Message>, cited: &[&str]) -> Self {
            Self {
                prompt: prompt.to_owned(),
                messages,
                tools: ToolDefinition::bash(),
                cited: cited.iter().map(|id| (*id).to_owned()).collect(),
                params: Map::new(),
                reasoning_effort: None,
                cache_markers: false,
                dialect: servo_agent_sdk::Dialect::default(),
                sha: None,
                len: None,
                api: crate::DEFAULT_API.to_owned(),
                encoder_version: encoder().encoder_version(),
                prompt_hash: None,
                messages_blob: false,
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
                reasoning_effort: None,
                forked_from: None,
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
                steered: false,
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
                reasoning_details: None,
                served: None,
                reasoning_field: None,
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
            let mut media = servo_agent_sdk::Media::default();
            for message in &recipe.messages {
                let Message::User { content, .. } = message else {
                    continue;
                };
                for part in content {
                    if let ContentPart::Image { blob, .. } | ContentPart::Document { blob, .. } =
                        part
                        && let Ok(bytes) = store::read_blob_in(&self.dir(), blob)
                    {
                        media.insert(blob.clone(), bytes);
                    }
                }
            }
            let request = ModelRequest {
                system_prompt: recipe.prompt.clone(),
                messages: recipe.messages.clone(),
                tools: recipe.tools.clone(),
                params: recipe.params.clone(),
                reasoning_effort: recipe.reasoning_effort.clone(),
                cache_markers: recipe.cache_markers,
                dialect: recipe.dialect,
                media,
            };
            let wire = encoder().encode(&request).expect("the request encodes");
            let messages_blob = recipe
                .messages_blob
                .then(|| self.put_list(&recipe.messages));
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
            self.emitter.commit(EventPayload::ModelRequest {
                turn_id: TurnId::from("turn_1"),
                req_id: ReqId::from(format!("req_{seq}")),
                attempt: 1,
                provider: "test".to_owned(),
                api: recipe.api,
                encoder_version: recipe.encoder_version,
                model: MODEL.to_owned(),
                message_ids: recipe.cited.into_iter().map(MsgId::from).collect(),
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
            .encode(&ModelRequest {
                system_prompt: PROMPT.to_owned(),
                messages,
                tools: ToolDefinition::bash(),
                params: Map::new(),
                reasoning_effort: None,
                cache_markers: false,
                media: servo_agent_sdk::Media::default(),
                dialect: Default::default(),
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

    #[test]
    fn a_recorded_reasoning_effort_replays_into_the_reencoded_body() {
        let seeded = Seeded::new();
        seeded.say("msg_1", "list the tree");
        let effort = servo_agent_sdk::ReasoningEffort::parse("high").unwrap();
        let seq = seeded.record(Recipe {
            reasoning_effort: Some(effort),
            ..Recipe::new(PROMPT, vec![user("list the tree")], &["msg_1"])
        });

        let replayed = seeded.replay(seq).expect("the record replays");
        assert!(replayed.verified());
        assert_eq!(replayed.encoder_version, 4);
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
            dialect: servo_agent_sdk::Dialect {
                system_role: servo_agent_sdk::SystemRole::Developer,
                ..Default::default()
            },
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
        assert_eq!(dialect.system_role, servo_agent_sdk::SystemRole::Developer);
        let replayed = seeded.replay(seq).expect("the record replays");
        assert!(replayed.verified());
        let body: Value = serde_json::from_slice(&replayed.body).expect("the body is json");
        assert_eq!(body["messages"][0]["role"], "developer");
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
        seeded.emitter.commit(EventPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_2"),
            text: "three".to_owned(),
            reasoning: Some("counting".to_owned()),
            thought_ms: None,
            tool_calls: Vec::new(),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 1,
            raw_blob: BlobRef::new("sha256:raw"),
            interrupted: false,
            reasoning_details: Some(details.clone()),
            served: None,
            reasoning_field: None,
        });
        seeded.say("msg_3", "and then?");
        let transcript = vec![
            user("list the tree"),
            Message::Assistant {
                content: "three".to_owned(),
                tool_calls: Vec::new(),
                reasoning: Some("counting".to_owned()),
                name: None,
                reasoning_details: Some(details.clone()),
                reasoning_field: None,
            },
            user("and then?"),
        ];
        let second = seeded.record(Recipe {
            dialect: servo_agent_sdk::Dialect {
                system_role: servo_agent_sdk::SystemRole::Developer,
                reasoning_echo: servo_agent_sdk::ReasoningEcho::ReasoningDetails,
                strict_tools: true,
            },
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
        seeded.emitter.commit(EventPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_2"),
            text: "three".to_owned(),
            reasoning: Some("counting".to_owned()),
            reasoning_field: Some(servo_agent_sdk::ReasoningField::Reasoning),
            reasoning_details: None,
            served: None,
            thought_ms: None,
            tool_calls: Vec::new(),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 1,
            raw_blob: BlobRef::new("sha256:raw"),
            interrupted: false,
        });
        seeded.say("msg_3", "and then?");
        let transcript = vec![
            user("list the tree"),
            Message::Assistant {
                content: "three".to_owned(),
                tool_calls: Vec::new(),
                reasoning: Some("counting".to_owned()),
                reasoning_field: Some(servo_agent_sdk::ReasoningField::Reasoning),
                reasoning_details: None,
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
            dialect: servo_agent_sdk::Dialect {
                system_role: servo_agent_sdk::SystemRole::Developer,
                reasoning_echo: servo_agent_sdk::ReasoningEcho::ReasoningDetails,
                strict_tools: true,
            },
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
            .encode(&ModelRequest {
                system_prompt: PROMPT.to_owned(),
                messages: messages.clone(),
                tools: ToolDefinition::bash(),
                params: Map::new(),
                reasoning_effort: None,
                cache_markers: true,
                media: servo_agent_sdk::Media::default(),
                dialect: Default::default(),
            })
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
                content: "checking".to_owned(),
                tool_calls: Vec::new(),
                reasoning: None,
                name: None,
                reasoning_details: None,
                reasoning_field: None,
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

    /// Replay has no bytes to reproduce for any `api` but the built-in one.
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
        // A plugin's provider may well have sent it, so the refusal must not
        // claim the build cannot encode that api.
        assert!(
            error
                .to_string()
                .contains("replay covers only the built-in `chat_completions` encoder"),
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
            .encode(&ModelRequest {
                system_prompt: PROMPT.to_owned(),
                messages: messages.clone(),
                tools: ToolDefinition::bash(),
                params: Map::new(),
                reasoning_effort: None,
                cache_markers: false,
                media: servo_agent_sdk::Media::default(),
                dialect: Default::default(),
            })
            .expect("encodes");
        let mut sent: Value = serde_json::from_slice(&without.body).expect("json");
        sent["n"] = serde_json::json!(2);
        let sent = serde_json::to_vec(&sent).expect("serializes");
        let recipe = Recipe {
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
                api: "chat_completions".to_owned(),
                recorded: 1,
                current: 3,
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

        fn encode(&self, request: &ModelRequest) -> servo_agent_sdk::Result<WireRequest> {
            self.encoder.encode(request)
        }

        fn encoder_version(&self) -> u32 {
            self.encoder.encoder_version()
        }

        async fn send(
            &self,
            _wire: WireRequest,
            _cancel: tokio_util::sync::CancellationToken,
        ) -> servo_agent_sdk::Result<
            futures::stream::BoxStream<'static, servo_agent_sdk::Result<ModelDelta>>,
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
    impl servo_agent_sdk::Hook for SteersOnce {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::ModelRequest
        }

        async fn call(
            &self,
            _event: &mut servo_agent_sdk::HookEvent<'_>,
            _ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            if !self.left.swap(true, std::sync::atomic::Ordering::SeqCst)
                && let Some(steering) = self.inbox.get()
            {
                steering
                    .offer("use the v2 api".to_owned())
                    .expect("the turn is running, so its inbox is open");
            }
            Ok(servo_agent_sdk::HookOutcome::Continue)
        }
    }

    /// A `ModelRequest` hook that rewrites what the request carries beyond the
    /// prompt: one extra message, and a tool list with nothing in it.
    struct Rewrites;

    #[async_trait::async_trait]
    impl servo_agent_sdk::Hook for Rewrites {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::ModelRequest
        }

        async fn call(
            &self,
            event: &mut servo_agent_sdk::HookEvent<'_>,
            _ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            if let servo_agent_sdk::HookEvent::ModelRequest { request } = event {
                request.messages.push(Message::user("a hook's addition"));
                request.tools.clear();
            }
            Ok(servo_agent_sdk::HookOutcome::Continue)
        }
    }

    /// A real `Session` over a real store, encoding with the built-in encoder:
    /// the loop that writes the record and the replay that checks it, in one
    /// process with no fake in between.
    fn driven(
        dir: &std::path::Path,
        hooks: Vec<servo_agent_sdk::RegisteredHook>,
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
        let prompt = crate::render(
            &servo_agent_sdk::PromptEnv::new(
                "macos",
                "aarch64",
                dir.display().to_string(),
                "2026-12-09",
            ),
            &servo_agent_sdk::Contributions::default(),
            &[],
            crate::SYSTEM_PROMPT_WARN_LIMIT,
        );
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
                EventPayload::ModelRequest { .. } => event.seq,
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
            },
            ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                usage: Usage::default(),
            },
        ]
    }

    fn prose(text: &str) -> Vec<ModelDelta> {
        vec![
            ModelDelta::Text {
                text: text.to_owned(),
            },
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
            serde_json::json!({"command": "printf hi", "description": "Print a greeting"})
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
        let hooks = vec![servo_agent_sdk::RegisteredHook::new(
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
                EventPayload::ToolFinished { output_inline, .. } => Some(output_inline.clone()),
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
        let replayed = replay(&store, &open.meta().id, second)
            .expect("the request after a shell error replays");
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
        let hooks = vec![servo_agent_sdk::RegisteredHook::new(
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
                } => Some((event.seq?, messages_blob.is_some(), tools_blob.is_some())),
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
}
