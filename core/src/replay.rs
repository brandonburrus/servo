//! Rebuilding a stored `model.request` from the log it was recorded in.
//!
//! The body bytes are never stored — a session keeps a fingerprint, not a copy —
//! so the only honest way to show what a request was is to encode it again from
//! the inputs the record names and check the bytes against the fingerprint it
//! stored. The inputs are the prompt the blob store holds under
//! `system_prompt_sha256`, the messages (the transcript the record names, with the
//! changes `messages_blob` cites when what was sent differs from it), the tool
//! list `tools_blob` cites, and the `params` the event carries. A record that cites
//! no tool list is from before every request did, and carried the `bash` schema of
//! that time.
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

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{
    BlobRef, CacheTtl, ContentPart, Dialect, Event, EventPayload, Message, ModelRequest, MsgId,
    PromptSection, ReasoningEffort, ReqId, SentRequest, SessionId, Sha256Hex, ToolDefinition,
    TurnId,
};

use crate::changed_messages;
use crate::hash::sha256_hex;
use crate::provider::{EncodeError, FrozenEncoders, frozen_encoders};
use crate::session::thinking::{Recipient, ThinkingMemory};
use crate::store::{self, SessionStore, StoreError};

/// The tools of a request that cites no list. Requests cited one only where it was not
/// the built-in `bash` schema, until that schema changed. This is the last one they
/// left out, so it never changes.
pub(crate) fn uncited_tools() -> Vec<ToolDefinition> {
    serde_json::from_str(include_str!("replay/uncited-tools.json"))
        .expect("the file is a tool list, which a test reads")
}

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
    /// The encoder version that wrote them; replay dispatches to its frozen
    /// encoder rather than the current one.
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
    /// Replay covers only the built-in encoders, and the event names another `api`.
    NoEncoder { seq: u64, api: String },
    /// This build has no frozen encoder for the version that wrote the bytes, so
    /// it cannot recompute the recorded fingerprint.
    UnsupportedEncoderVersion {
        seq: u64,
        api: String,
        recorded: u32,
        supported: &'static [u32],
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
                "servo session ls shows what is stored"
            }
            Self::Store(StoreError::Ambiguous { .. }) => "type more of the id to name one session",
            Self::Store(_) => "check that the session directory is readable",
            Self::NoSuchEvent { .. } => {
                "servo session ls --json and the session's log name its events"
            }
            Self::NotARequest { .. } => "it is the seq of a model.request event",
            Self::NoEncoder { .. } => {
                "a request a plugin's provider encoded cannot be rebuilt or verified"
            }
            Self::UnsupportedEncoderVersion { .. } => {
                "only a build with a frozen encoder for the recorded version can verify the bytes"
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
                "the inputs the record carries do not reproduce its bytes: the log, the blobs, or the encoder's configured extra_body differ from what the request was sent with, or a newer build wrote an input this one does not know"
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
                write!(f, "the event at seq {seq} is a {kind}, not a model.request")
            }
            Self::NoEncoder { seq, api } => write!(
                f,
                "the request at seq {seq} was encoded by {api}, and replay covers only the encoders servo is built with"
            ),
            Self::UnsupportedEncoderVersion {
                seq,
                api,
                recorded,
                supported,
                current,
            } => {
                let supported = supported
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(
                    f,
                    "the request at seq {seq} was encoded by {api} version {recorded}; this build has frozen encoders for versions {supported} and writes version {current}"
                )
            }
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
    let position = position_of(&events, seq).ok_or_else(|| ReplayError::NoSuchEvent {
        session: session.clone(),
        seq,
    })?;
    let recipe = Recipe::of(&events[position].payload, seq)?;
    // Before anything is read: an encoder this build does not have makes the rest moot.
    recipe.encoders(seq)?;
    let mut request = recipe.rebuild(&dir, &events[..position], seq)?;
    let messages = request.messages.len();
    let (body, recomputed_sha256) = recipe.encode(&events[..position], &mut request, seq)?;
    Ok(Replay {
        seq,
        turn_id: recipe.turn_id.clone(),
        req_id: recipe.req_id.clone(),
        attempt: recipe.attempt,
        provider: recipe.provider.to_owned(),
        api: recipe.api.to_owned(),
        encoder_version: recipe.encoder_version,
        model: recipe.model.to_owned(),
        messages,
        system_prompt_sha256: recipe.system_prompt_sha256.clone(),
        recorded_sha256: recipe.body_sha256.clone(),
        recorded_len: recipe.body_len,
        recomputed_sha256,
        recomputed_len: body.len() as u64,
        body,
    })
}

/// The request at `seq` of `events`, the log of the session in `dir`, for a person to
/// read: what it was made of, and its body when that can be verified.
///
/// Unlike [`replay`] it answers when the body cannot be: a provider that a plugin brings
/// writes bytes this build cannot write again, and what the session gave it is known all
/// the same. What it was made of is then said to be unverified, and why.
///
/// # Errors
///
/// When what the request was made of is gone.
pub(crate) fn sent(
    dir: &std::path::Path,
    events: &[Event],
    seq: u64,
) -> Result<SentRequest, ReplayError> {
    let missing = || ReplayError::Transcript {
        seq,
        reason: "the log holds no such record".to_owned(),
    };
    let position = position_of(events, seq).ok_or_else(missing)?;
    let recipe = Recipe::of(&events[position].payload, seq)?;
    let mut request = recipe.rebuild(dir, &events[..position], seq)?;
    let mut sent = SentRequest::new(seq, recipe.provider, recipe.model);
    sent.api = recipe.api.to_owned();
    sent.attempt = recipe.attempt;
    sent.settings = recipe.settings();
    sent.rewritten = recipe.messages_blob.is_some();
    sent.system_prompt.clone_from(&request.system_prompt);
    sent.sections = sections(&events[..position], recipe.system_prompt_sha256);
    sent.tools.clone_from(&request.tools);
    sent.messages.clone_from(&request.messages);
    (sent.earlier, sent.again) = shared(dir, events, position, &recipe, &sent.messages);
    match recipe.encode(&events[..position], &mut request, seq) {
        Ok((body, _)) => sent.body = Some(String::from_utf8_lossy(&body).into_owned()),
        Err(error) => sent.unverified = Some(error.to_string()),
    }
    Ok(sent)
}

/// Where each contribution stands in the prompt `sha256`, as `events` last said.
fn sections(events: &[Event], sha256: &Sha256Hex) -> Vec<PromptSection> {
    let layout = events.iter().rev().find_map(|event| match &event.payload {
        EventPayload::SessionCreated {
            system_prompt_sha256: of,
            system_prompt_layout: Some(layout),
            ..
        }
        | EventPayload::SessionResumed {
            system_prompt_sha256: of,
            system_prompt_layout: Some(layout),
            ..
        }
        | EventPayload::SessionReloaded {
            system_prompt_sha256: of,
            system_prompt_layout: Some(layout),
            ..
        }
        | EventPayload::PromptRenewed {
            system_prompt_sha256: of,
            system_prompt_layout: layout,
            ..
        } if of == sha256 => Some(layout),
        _ => None,
    });
    layout.map_or_else(Vec::new, |layout| layout.sections.clone())
}

/// How many of `messages`, from the first, the request before the one at `position` had
/// too, and which of the rest it had. A try at the same request is not the one before it.
fn shared(
    dir: &std::path::Path,
    events: &[Event],
    position: usize,
    recipe: &Recipe<'_>,
    messages: &[Message],
) -> (usize, Vec<usize>) {
    let before = events[..position]
        .iter()
        .enumerate()
        .rev()
        .find_map(|(at, event)| {
            let seq = event.seq()?;
            let before = Recipe::of(&event.payload, seq).ok()?;
            (before.req_id != recipe.req_id).then_some((at, seq, before))
        });
    let Some((at, seq, before)) = before else {
        return (0, Vec::new());
    };
    let Ok(before) = before.messages(dir, &events[..at], seq) else {
        return (0, Vec::new());
    };
    let earlier = before
        .iter()
        .zip(messages)
        .take_while(|(before, now)| before == now)
        .count();
    // An edit takes messages out and puts summaries in. What is left keeps its order.
    let mut left = &before[earlier..];
    let mut again = Vec::new();
    for (at, message) in messages.iter().enumerate().skip(earlier) {
        if let Some(found) = left.iter().position(|before| before == message) {
            again.push(at);
            left = &left[found + 1..];
        }
    }
    (earlier, again)
}

fn position_of(events: &[Event], seq: u64) -> Option<usize> {
    events.iter().position(|event| event.seq() == Some(seq))
}

/// What a `model.request` records of how its body was made.
struct Recipe<'a> {
    turn_id: &'a TurnId,
    req_id: &'a ReqId,
    attempt: u32,
    provider: &'a str,
    api: &'a str,
    encoder_version: u32,
    model: &'a str,
    message_ids: &'a [MsgId],
    message_count: u64,
    message_ids_hash: u64,
    context_policy: Option<&'a str>,
    context_edits: u64,
    messages_blob: Option<&'a BlobRef>,
    tools_blob: Option<&'a BlobRef>,
    params: &'a Map<String, Value>,
    reasoning_effort: Option<&'a ReasoningEffort>,
    cache_markers: bool,
    max_output_tokens: Option<u64>,
    cache_ttl: Option<CacheTtl>,
    shared_prompt: Option<u64>,
    cache_key: Option<&'a String>,
    dialect: Dialect,
    system_prompt_sha256: &'a Sha256Hex,
    body_sha256: &'a Sha256Hex,
    body_len: u64,
}

impl<'a> Recipe<'a> {
    fn of(payload: &'a EventPayload, seq: u64) -> Result<Self, ReplayError> {
        let EventPayload::ModelRequest {
            turn_id,
            req_id,
            attempt,
            provider,
            api,
            encoder_version,
            model,
            message_ids,
            message_count,
            message_ids_hash,
            context_policy,
            context_edits,
            messages_blob,
            tools_blob,
            params,
            reasoning_effort,
            cache_markers,
            max_output_tokens,
            cache_ttl,
            shared_prompt,
            cache_key,
            dialect,
            system_prompt_sha256,
            body_sha256,
            body_len,
            ..
        } = payload
        else {
            return Err(ReplayError::NotARequest {
                seq,
                kind: payload.event_type().to_owned(),
            });
        };
        Ok(Self {
            turn_id,
            req_id,
            attempt: *attempt,
            provider,
            api,
            encoder_version: *encoder_version,
            model,
            message_ids,
            message_count: *message_count,
            message_ids_hash: *message_ids_hash,
            context_policy: context_policy.as_deref(),
            context_edits: *context_edits,
            messages_blob: messages_blob.as_ref(),
            tools_blob: tools_blob.as_ref(),
            params,
            reasoning_effort: reasoning_effort.as_ref(),
            cache_markers: *cache_markers,
            max_output_tokens: *max_output_tokens,
            cache_ttl: *cache_ttl,
            shared_prompt: *shared_prompt,
            cache_key: cache_key.as_ref(),
            dialect: *dialect,
            system_prompt_sha256,
            body_sha256,
            body_len: *body_len,
        })
    }

    /// The encoders for the API it names, when one of them wrote it.
    fn encoders(&self, seq: u64) -> Result<FrozenEncoders, ReplayError> {
        let encoders = frozen_encoders(self.api).ok_or_else(|| ReplayError::NoEncoder {
            seq,
            api: self.api.to_owned(),
        })?;
        match encoders.supported.contains(&self.encoder_version) {
            true => Ok(encoders),
            false => Err(self.unsupported(&encoders, self.encoder_version, seq)),
        }
    }

    fn unsupported(&self, encoders: &FrozenEncoders, recorded: u32, seq: u64) -> ReplayError {
        ReplayError::UnsupportedEncoderVersion {
            seq,
            api: self.api.to_owned(),
            recorded,
            supported: encoders.supported,
            current: encoders.current,
        }
    }

    /// What was asked for beside the text, by the names the log uses.
    fn settings(&self) -> Vec<(String, Value)> {
        let mut settings: Vec<(String, Value)> = Vec::new();
        let mut set = |name: &str, value: Option<Value>| {
            settings.extend(value.map(|value| (name.to_owned(), value)));
        };
        set(
            "reasoning_effort",
            self.reasoning_effort
                .and_then(|effort| serde_json::to_value(effort).ok()),
        );
        set("max_output_tokens", self.max_output_tokens.map(Into::into));
        set("cache_markers", self.cache_markers.then_some(true.into()));
        set(
            "cache_ttl",
            self.cache_ttl
                .and_then(|ttl| serde_json::to_value(ttl).ok()),
        );
        set(
            "context_edits",
            (self.context_edits > 0).then(|| self.context_edits.into()),
        );
        settings.extend(
            self.params
                .iter()
                .map(|(name, value)| (name.clone(), value.clone())),
        );
        settings
    }

    /// The messages it carried, from `events`, the log ahead of it.
    fn messages(
        &self,
        dir: &std::path::Path,
        events: &[Event],
        seq: u64,
    ) -> Result<Vec<Message>, ReplayError> {
        // What a `ModelRequest` hook left in the request is stored beside it: the
        // transcript the ids cite is what the round was built from, not what was sent
        // if a hook rewrote it, and a tool list a hook emptied or replaced is not the
        // built-in schema. Absent, the record carries no rewrite to replay.
        let logged = || {
            transcript(
                events,
                self.message_ids,
                self.message_count,
                self.message_ids_hash,
                self.context_policy,
                self.context_edits,
                seq,
            )
        };
        let Some(blob) = self.messages_blob else {
            return logged();
        };
        let field = "messages";
        let bytes = blob_bytes(dir, blob, seq, field)?;
        changed_messages::from_bytes(&bytes, logged, |reason| ReplayError::UnreadableBlob {
            seq,
            field,
            blob: blob.clone(),
            reason,
        })
    }

    /// The request as the session gave it to its provider, from what the record cites.
    fn rebuild(
        &self,
        dir: &std::path::Path,
        events: &[Event],
        seq: u64,
    ) -> Result<ModelRequest, ReplayError> {
        // The prompt is content-addressed, so the hash names the bytes it was stored
        // under: a blob that is not there, or that no longer hashes to its name, is a
        // prompt the model did not read.
        let blob = BlobRef::new(format!("sha256:{}", self.system_prompt_sha256));
        let system_prompt = blob_text(dir, &blob, seq, "system prompt")?;
        let messages = self.messages(dir, events, seq)?;
        let tools = match self.tools_blob {
            Some(blob) => blob_json(dir, blob, seq, "tools")?,
            None => uncited_tools(),
        };
        // The files a person attached are cited by hash and read the same way the
        // prompt is: a blob that is gone, or that no longer hashes to its name, is not
        // what the model was sent. A list that left an attachment out cites none.
        let media = attachments_of(dir, &messages, seq)?;
        let mut request = ModelRequest::new(
            system_prompt,
            messages,
            tools,
            self.params.clone(),
            self.reasoning_effort.cloned(),
            self.cache_markers,
            media,
        );
        request.dialect = self.dialect;
        request.max_output_tokens = self.max_output_tokens;
        request.cache_ttl = self.cache_ttl;
        request.shared_prompt = self.shared_prompt;
        request.cache_key = self.cache_key.cloned();
        Ok(request)
    }

    /// The body of `request` and its hash, when they are the recorded ones.
    fn encode(
        &self,
        events: &[Event],
        request: &mut ModelRequest,
        seq: u64,
    ) -> Result<(Vec<u8>, Sha256Hex), ReplayError> {
        let encoders = self.encoders(seq)?;
        let to = Recipient {
            api: self.api,
            provider: self.provider,
            model: self.model,
            encoder_version: self.encoder_version,
        };
        ThinkingMemory::from_events(events)
            .mark(request, &to)
            .map_err(|error| ReplayError::Unencodable {
                seq,
                reason: error.to_string(),
            })?;
        // The one input the recipe does not carry: the endpoint's `extra_body` is
        // merged by the encoder, and the record names the request's own `params` only.
        // An endpoint that set one encodes to bytes this cannot reproduce, which the
        // fingerprint catches rather than passing off as the recorded body.
        let wire = (encoders.encode_at)(self.encoder_version, self.model, &Map::new(), request)
            .map_err(|error| match error {
                EncodeError::UnsupportedVersion(version) => {
                    self.unsupported(&encoders, version, seq)
                }
                EncodeError::Encode(error) => ReplayError::Unencodable {
                    seq,
                    reason: error.to_string(),
                },
            })?;
        let recomputed_sha256 = sha256_hex(&wire.body);
        let recomputed_len = wire.body.len() as u64;
        if recomputed_sha256 != *self.body_sha256 || recomputed_len != self.body_len {
            return Err(ReplayError::Mismatch {
                seq,
                recorded_sha256: self.body_sha256.clone(),
                recorded_len: self.body_len,
                recomputed_sha256,
                recomputed_len,
            });
        }
        Ok((wire.body, recomputed_sha256))
    }
}

/// The text a blob holds, such as a system prompt.
pub(crate) fn blob_text(
    dir: &std::path::Path,
    blob: &BlobRef,
    seq: u64,
    field: &'static str,
) -> Result<String, ReplayError> {
    let bytes = blob_bytes(dir, blob, seq, field)?;
    String::from_utf8(bytes).map_err(|error| ReplayError::UnreadableBlob {
        seq,
        field,
        blob: blob.clone(),
        reason: format!("the bytes are not UTF-8: {error}"),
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
) -> Result<servo_agent_plugin_sdk::Media, ReplayError> {
    let mut media = servo_agent_plugin_sdk::Media::default();
    for message in messages {
        let (Message::User { content, .. }
        | Message::Outside { content, .. }
        | Message::Tool { content, .. }) = message
        else {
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
pub(crate) fn blob_json<T: serde::de::DeserializeOwned>(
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
/// New records carry the identified message count and a rolling hash of their
/// ids; older records carry the full `message_ids` list. Either way the fold of
/// the events ahead of the request has to name exactly those messages, in that
/// order: anything else means the log is no longer the log that request was
/// built from, and a body built from it would be a guess.
///
/// Once reconciled, a built-in context policy's view is recomputed from the
/// folded snapshot rather than read from a blob: the record names the policy
/// and how many context edits the log held, so replay reproduces the view.
#[allow(clippy::too_many_arguments)]
fn transcript(
    events: &[Event],
    cited: &[MsgId],
    count: u64,
    hash: u64,
    context_policy: Option<&str>,
    context_edits: u64,
    seq: u64,
) -> Result<Vec<Message>, ReplayError> {
    let transcript = servo_agent_plugin_sdk::Transcript::from_events_ref(events);
    let logged: Vec<&MsgId> = transcript.logged_ids().collect();
    let reconciled = if cited.is_empty() {
        logged.len() as u64 == count
            && servo_agent_plugin_sdk::message_ids_hash(logged.iter().copied()) == hash
    } else {
        logged.len() == cited.len()
            && logged
                .iter()
                .zip(cited)
                .all(|(logged, cited)| **logged == *cited)
    };
    if !reconciled {
        return Err(ReplayError::Transcript {
            seq,
            reason: if cited.is_empty() {
                format!(
                    "the request cites {count} message(s) with hash {hash:#x}, and the log holds {} with ids before it",
                    logged.len()
                )
            } else {
                format!(
                    "the request cites {} message(s), and the log holds {} with ids before it",
                    cited.len(),
                    logged.len()
                )
            },
        });
    }
    let snapshot = transcript.into_snapshot();
    if context_policy.is_some() && snapshot.edits.len() as u64 != context_edits {
        return Err(ReplayError::Transcript {
            seq,
            reason: format!(
                "the request records {context_edits} context edit(s), and the log holds {} before it",
                snapshot.edits.len()
            ),
        });
    }
    Ok(changed_messages::logged_view(snapshot, context_policy))
}

#[cfg(test)]
mod tests;
