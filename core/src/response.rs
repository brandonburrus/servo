//! Reading a stored `model.response` from the log it was recorded in.

use std::fmt;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use servo_agent_sdk::{
    BlobRef, EventPayload, FinishReason, MsgId, ReasoningField, ReqId, SessionId, ToolCall, Usage,
};

use crate::hash::sha256_hex;
use crate::store::{self, SessionStore, StoreError};

/// A `model.response` whose blob was read back and checked against the record.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredReply {
    pub seq: u64,
    pub req_id: ReqId,
    pub msg_id: MsgId,
    pub text: String,
    pub reasoning: Option<String>,
    pub thought_ms: Option<u64>,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: FinishReason,
    pub usage: Usage,
    pub latency_ms: u64,
    pub interrupted: bool,
    pub blob: BlobRef,
    pub blob_len: u64,
}

/// Why a stored response could not be read back as recorded.
#[derive(Debug)]
pub enum ResponseError {
    Store(StoreError),
    NoSuchEvent {
        session: SessionId,
        seq: u64,
    },
    NotAResponse {
        seq: u64,
        kind: String,
    },
    InvalidBlobRef {
        seq: u64,
        blob: BlobRef,
    },
    MissingBlob {
        seq: u64,
        blob: BlobRef,
        path: PathBuf,
    },
    WrongBlob {
        seq: u64,
        blob: BlobRef,
    },
    MalformedBlob {
        seq: u64,
        blob: BlobRef,
    },
    Mismatch {
        seq: u64,
        blob: BlobRef,
        field: &'static str,
    },
}

impl fmt::Display for ResponseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => write!(f, "{error}"),
            Self::NoSuchEvent { session, seq } => {
                write!(f, "session {session} has no event {seq}")
            }
            Self::NotAResponse { seq, kind } => {
                write!(
                    f,
                    "the event at seq {seq} is a `{kind}`, not a `model.response`"
                )
            }
            Self::InvalidBlobRef { seq, blob } => write!(
                f,
                "the response at seq {seq} cites `{blob}`, which is not a `sha256:` blob reference"
            ),
            Self::MissingBlob { seq, blob, path } => write!(
                f,
                "the response at seq {seq} is missing: no blob {blob} at {}",
                path.display()
            ),
            Self::WrongBlob { seq, blob } => write!(
                f,
                "the blob {blob} the response at seq {seq} cites does not hash to its own name"
            ),
            Self::MalformedBlob { seq, blob } => write!(
                f,
                "the blob {blob} the response at seq {seq} cites is not a parsed reply"
            ),
            Self::Mismatch { seq, blob, field } => write!(
                f,
                "the parsed reply in blob {blob} does not match the `{field}` recorded at seq {seq}"
            ),
        }
    }
}

impl ResponseError {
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
            Self::NotAResponse { .. } => "it is the `seq` of a `model.response` event",
            Self::InvalidBlobRef { .. } => {
                "the record cites a malformed blob reference, so its reply cannot be verified"
            }
            Self::MissingBlob { .. } => {
                "the parsed reply was never stored, or the blobs were removed; the response cannot be read back"
            }
            Self::WrongBlob { .. } => {
                "the blob was changed under its own name; the stored reply is not the one that was recorded"
            }
            Self::MalformedBlob { .. } => {
                "the blob the response cites is not a parsed reply this build can read"
            }
            Self::Mismatch {
                field: "reasoning", ..
            } => {
                "the event and its parsed reply disagree on reasoning: the log or the blob was changed, or the reply predates reasoning being stored in its blob"
            }
            Self::Mismatch { .. } => {
                "the event and its parsed reply disagree: the log or the blob was changed after the response was recorded"
            }
        }
    }
}

impl std::error::Error for ResponseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            _ => None,
        }
    }
}

impl From<StoreError> for ResponseError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// The parsed reply Servo records for a `model.response`.
///
/// This is Servo's own decoded shape, not provider wire bytes. Old blobs
/// serialized an optional finish reason and omitted `reasoning`; new blobs
/// always record the event's effective finish reason and include reasoning when
/// the model gave one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ParsedReply {
    pub(crate) text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reasoning: Option<String>,
    /// The endpoint's structured reasoning entries, verbatim. A resumed session
    /// rebuilds the assistant message from the event, and the blob must agree
    /// with it, or the entries a signed echo depends on could change unnoticed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reasoning_details: Option<Vec<serde_json::Value>>,
    /// The field `reasoning` arrived in, when not `reasoning_content`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reasoning_field: Option<ReasoningField>,
    pub(crate) tool_calls: Vec<ToolCall>,
    #[serde(default)]
    pub(crate) finish_reason: Option<FinishReason>,
    pub(crate) usage: Usage,
}

impl ParsedReply {
    #[must_use]
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a parsed reply serializes")
    }
}

fn valid_blob_ref(blob: &BlobRef) -> bool {
    let Some(hash) = blob.as_str().strip_prefix("sha256:") else {
        return false;
    };
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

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

/// Read one `model.response` and check its stored parsed reply.
pub fn response(
    store: &SessionStore,
    session: &SessionId,
    seq: u64,
) -> Result<StoredReply, ResponseError> {
    let dir = store.dir(session)?;
    let events = store.committed(session)?;
    let event = events
        .iter()
        .find(|event| event.seq == Some(seq))
        .ok_or_else(|| ResponseError::NoSuchEvent {
            session: session.clone(),
            seq,
        })?;
    let EventPayload::ModelResponse {
        req_id,
        msg_id,
        text,
        reasoning,
        reasoning_details,
        reasoning_field,
        thought_ms,
        tool_calls,
        finish_reason,
        usage,
        latency_ms,
        raw_blob,
        interrupted,
        ..
    } = &event.payload
    else {
        return Err(ResponseError::NotAResponse {
            seq,
            kind: kind_of(&event.payload),
        });
    };
    let blob = raw_blob.clone();
    if !valid_blob_ref(&blob) {
        return Err(ResponseError::InvalidBlobRef { seq, blob });
    }
    let bytes = match store::read_blob_in(&dir, &blob) {
        Ok(bytes) => bytes,
        Err(StoreError::Io { path, source }) if source.kind() == io::ErrorKind::NotFound => {
            return Err(ResponseError::MissingBlob { seq, blob, path });
        }
        Err(error) => return Err(error.into()),
    };
    let name = blob.as_str().strip_prefix("sha256:").unwrap_or("");
    if sha256_hex(&bytes).as_str() != name {
        return Err(ResponseError::WrongBlob { seq, blob });
    }
    let parsed: ParsedReply =
        serde_json::from_slice(&bytes).map_err(|_| ResponseError::MalformedBlob {
            seq,
            blob: blob.clone(),
        })?;
    reconcile(
        &parsed,
        text,
        reasoning.as_deref(),
        reasoning_details.as_deref(),
        *reasoning_field,
        tool_calls,
        finish_reason,
        usage,
        *interrupted,
        seq,
        &blob,
    )?;
    Ok(StoredReply {
        seq,
        req_id: req_id.clone(),
        msg_id: msg_id.clone(),
        text: text.clone(),
        reasoning: reasoning.clone(),
        thought_ms: *thought_ms,
        tool_calls: tool_calls.clone(),
        finish_reason: finish_reason.clone(),
        usage: *usage,
        latency_ms: *latency_ms,
        interrupted: *interrupted,
        blob,
        blob_len: bytes.len() as u64,
    })
}

#[allow(clippy::too_many_arguments)]
fn reconcile(
    parsed: &ParsedReply,
    text: &str,
    reasoning: Option<&str>,
    reasoning_details: Option<&[serde_json::Value]>,
    reasoning_field: Option<ReasoningField>,
    tool_calls: &[ToolCall],
    finish_reason: &FinishReason,
    usage: &Usage,
    interrupted: bool,
    seq: u64,
    blob: &BlobRef,
) -> Result<(), ResponseError> {
    let mismatch = |field| ResponseError::Mismatch {
        seq,
        blob: blob.clone(),
        field,
    };
    if parsed.text != text {
        return Err(mismatch("text"));
    }
    if parsed.reasoning.as_deref() != reasoning {
        return Err(mismatch("reasoning"));
    }
    if parsed.reasoning_details.as_deref() != reasoning_details {
        return Err(mismatch("reasoning_details"));
    }
    if parsed.reasoning_field != reasoning_field {
        return Err(mismatch("reasoning_field"));
    }
    if parsed.tool_calls != tool_calls {
        return Err(mismatch("tool_calls"));
    }
    match &parsed.finish_reason {
        Some(blob_finish) if blob_finish == finish_reason => {}
        Some(_) => return Err(mismatch("finish_reason")),
        // Old blobs serialized the optional finish as null. Only an interrupted
        // reply whose event recorded the normalized `stop` may still have one.
        None if interrupted && finish_reason.as_str() == FinishReason::STOP => {}
        None => return Err(mismatch("finish_reason")),
    }
    if parsed.usage != *usage {
        return Err(mismatch("usage"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use serde_json::json;
    use servo_agent_sdk::{
        BlobRef, CallId, EventPayload, FinishReason, MsgId, ReqId, SessionId, ToolCall, Usage,
    };

    use super::*;
    use crate::SessionStore;
    use crate::events::{DiscardEvents, Emitter};
    use crate::hash::sha256_hex;
    use crate::store::{BLOBS_DIR, EVENTS_FILE, NewSession};

    const MODEL: &str = "scenario";

    struct Seeded {
        _home: tempfile::TempDir,
        store: SessionStore,
        id: SessionId,
        emitter: Emitter,
        dir: std::path::PathBuf,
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
            let emitter = Emitter::new(open.sink(Arc::new(DiscardEvents)));
            let dir = store.dir(&id).expect("session path");
            Self {
                _home: home,
                store,
                id,
                emitter,
                dir,
            }
        }

        fn put_blob(&self, bytes: &[u8]) -> BlobRef {
            let hash = sha256_hex(bytes);
            let blobs = self.dir.join(BLOBS_DIR);
            fs::create_dir_all(&blobs).expect("blob dir");
            fs::write(blobs.join(hash.as_str()), bytes).expect("blob");
            BlobRef::new(format!("sha256:{hash}"))
        }

        /// A reply whose event carries `details`, for a blob that should or
        /// should not agree with them.
        fn response_with_details(
            &self,
            blob: Vec<u8>,
            details: Option<Vec<serde_json::Value>>,
        ) -> u64 {
            let seq = self.emitter.next_seq();
            self.emitter.commit(EventPayload::ModelResponse {
                req_id: ReqId::from("req_1"),
                msg_id: MsgId::from("msg_1"),
                text: "the answer".to_owned(),
                reasoning: None,
                reasoning_details: details,
                served: None,
                thought_ms: None,
                tool_calls: Vec::new(),
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::default(),
                latency_ms: 1,
                raw_blob: self.put_blob(&blob),
                interrupted: false,
                reasoning_field: None,
            });
            seq
        }

        fn response(&self, blob: Vec<u8>, text: &str, reasoning: Option<&str>) -> u64 {
            let seq = self.emitter.next_seq();
            self.emitter.commit(EventPayload::ModelResponse {
                req_id: ReqId::from("req_1"),
                msg_id: MsgId::from("msg_1"),
                text: text.to_owned(),
                reasoning: reasoning.map(str::to_owned),
                thought_ms: Some(7),
                tool_calls: Vec::new(),
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage {
                    input_tokens: 11,
                    output_tokens: 13,
                    cached_tokens: Some(5),
                    cache_write_tokens: None,
                    reasoning_tokens: None,
                },
                latency_ms: 42,
                raw_blob: self.put_blob(&blob),
                interrupted: false,
                reasoning_details: None,
                served: None,
                reasoning_field: None,
            });
            seq
        }
    }

    #[test]
    fn a_stored_response_reads_back_only_after_its_blob_verifies() {
        let seeded = Seeded::new();
        let usage = Usage {
            input_tokens: 11,
            output_tokens: 13,
            cached_tokens: Some(5),
            cache_write_tokens: None,
            reasoning_tokens: None,
        };
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "reasoning": "the thought",
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": usage,
        }))
        .unwrap();
        let seq = seeded.response(blob.clone(), "the answer", Some("the thought"));

        let read = super::response(&seeded.store, &seeded.id, seq).expect("a verified reply");
        assert_eq!(read.seq, seq);
        assert_eq!(read.req_id, ReqId::from("req_1"));
        assert_eq!(read.msg_id, MsgId::from("msg_1"));
        assert_eq!(read.text, "the answer");
        assert_eq!(read.reasoning.as_deref(), Some("the thought"));
        assert_eq!(read.tool_calls, Vec::<ToolCall>::new());
        assert_eq!(read.finish_reason, FinishReason::new(FinishReason::STOP));
        assert_eq!(read.usage, usage);
        assert_eq!(read.latency_ms, 42);
        assert_eq!(read.thought_ms, Some(7));
        assert!(!read.interrupted);
        assert_eq!(
            read.blob,
            BlobRef::new(format!("sha256:{}", sha256_hex(&blob)))
        );
        assert_eq!(read.blob_len, blob.len() as u64);
    }

    #[test]
    fn a_response_lookup_refuses_an_event_that_is_not_a_model_response() {
        let seeded = Seeded::new();
        let seq = seeded.emitter.next_seq();
        seeded.emitter.commit(EventPayload::UserMessage {
            msg_id: MsgId::from("msg_user"),
            content: Vec::new(),
            steered: false,
        });

        let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
        let text = error.to_string();
        assert!(text.contains("not a `model.response`"), "{text}");
        assert!(text.contains("`user.message`"), "{text}");
    }

    #[test]
    fn a_response_lookup_refuses_a_blob_reference_that_is_not_a_sha256_name() {
        let seeded = Seeded::new();
        let seq = seeded.emitter.next_seq();
        seeded.emitter.commit(EventPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_1"),
            text: "the answer".to_owned(),
            reasoning: None,
            thought_ms: None,
            tool_calls: Vec::new(),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 1,
            raw_blob: BlobRef::new("../outside"),
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        });

        let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
        let text = error.to_string();
        assert!(text.contains("not a `sha256:` blob reference"), "{text}");
    }

    #[test]
    fn a_response_lookup_refuses_a_blob_whose_text_disagrees_with_the_event() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "blob answer",
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": Usage::default(),
        }))
        .unwrap();
        let seq = seeded.response(blob, "event answer", None);

        let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
        let text = error.to_string();
        assert!(
            text.contains("does not match the `text` recorded"),
            "{text}"
        );
    }

    #[test]
    fn a_response_lookup_refuses_a_null_finish_on_an_uninterrupted_reply() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "tool_calls": [],
            "finish_reason": null,
            "usage": Usage::default(),
        }))
        .unwrap();
        let seq = seeded.response(blob, "the answer", None);

        let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
        let text = error.to_string();
        assert!(
            text.contains("does not match the `finish_reason` recorded"),
            "{text}"
        );
    }

    #[test]
    fn a_response_lookup_refuses_a_missing_reasoning_when_the_event_recorded_one() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": Usage {
                input_tokens: 11,
                output_tokens: 13,
                cached_tokens: Some(5),
                cache_write_tokens: None, reasoning_tokens: None,
            },
        }))
        .unwrap();
        let seq = seeded.response(blob, "the answer", Some("the thought"));

        let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
        let text = error.to_string();
        assert!(
            text.contains("does not match the `reasoning` recorded"),
            "{text}"
        );
    }

    #[test]
    fn a_parsed_reply_blob_serializes_reasoning_and_the_effective_finish_reason() {
        let reply = ParsedReply {
            text: "the answer".to_owned(),
            reasoning: Some("the thought".to_owned()),
            tool_calls: Vec::new(),
            finish_reason: Some(FinishReason::new(FinishReason::STOP)),
            usage: Usage::default(),
            reasoning_details: None,
            reasoning_field: None,
        };

        let value: serde_json::Value =
            serde_json::from_slice(&reply.to_bytes()).expect("parsed reply json");
        assert_eq!(value["text"], "the answer");
        assert_eq!(value["reasoning"], "the thought");
        assert_eq!(value["finish_reason"], "stop");
    }

    fn fixture_usage() -> Usage {
        Usage {
            input_tokens: 11,
            output_tokens: 13,
            cached_tokens: Some(5),
            cache_write_tokens: None,
            reasoning_tokens: None,
        }
    }

    #[test]
    fn a_response_lookup_refuses_a_missing_blob() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": fixture_usage(),
        }))
        .unwrap();
        let seq = seeded.response(blob.clone(), "the answer", None);
        let hash = sha256_hex(&blob);
        fs::remove_file(seeded.dir.join(BLOBS_DIR).join(hash.as_str())).expect("remove blob");

        let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
        let text = error.to_string();
        assert!(text.contains("is missing"), "{text}");
        assert!(text.contains("no blob"), "{text}");
    }

    #[test]
    fn a_response_lookup_refuses_a_blob_that_does_not_hash_to_its_name() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": fixture_usage(),
        }))
        .unwrap();
        let seq = seeded.response(blob.clone(), "the answer", None);
        let hash = sha256_hex(&blob);
        fs::write(seeded.dir.join(BLOBS_DIR).join(hash.as_str()), b"changed")
            .expect("overwrite blob");

        let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
        let text = error.to_string();
        assert!(text.contains("does not hash to its own name"), "{text}");
    }

    #[test]
    fn a_response_lookup_refuses_a_blob_that_is_not_a_parsed_reply() {
        let seeded = Seeded::new();
        let seq = seeded.response(b"not json".to_vec(), "the answer", None);

        let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
        let text = error.to_string();
        assert!(text.contains("is not a parsed reply"), "{text}");
    }

    #[test]
    fn a_response_lookup_refuses_a_seq_that_names_no_event() {
        let seeded = Seeded::new();

        let error = super::response(&seeded.store, &seeded.id, 99).unwrap_err();
        assert!(matches!(error, ResponseError::NoSuchEvent { seq: 99, .. }));
        assert!(error.to_string().contains("has no event 99"));
    }

    #[test]
    fn a_response_lookup_refuses_a_tool_call_list_that_disagrees_with_the_event() {
        let seeded = Seeded::new();
        let call = ToolCall {
            call_id: CallId::from("call_1"),
            name: "bash".to_owned(),
            arguments_raw: r#"{"command":"ls"}"#.to_owned(),
        };
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "tool_calls": [call],
            "finish_reason": "stop",
            "usage": fixture_usage(),
        }))
        .unwrap();
        let seq = seeded.response(blob, "the answer", None);

        let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("does not match the `tool_calls` recorded")
        );
    }

    #[test]
    fn a_response_lookup_refuses_a_reasoning_that_disagrees_with_the_event() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "reasoning": "blob thought",
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": fixture_usage(),
        }))
        .unwrap();
        let seq = seeded.response(blob, "the answer", Some("event thought"));

        let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("does not match the `reasoning` recorded")
        );
    }

    #[test]
    fn a_response_lookup_refuses_a_usage_that_disagrees_with_the_event() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": Usage { input_tokens: 1, output_tokens: 2, cached_tokens: None, cache_write_tokens: None, reasoning_tokens: None },
        }))
        .unwrap();
        let seq = seeded.response(blob, "the answer", None);

        let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("does not match the `usage` recorded")
        );
    }

    #[test]
    fn a_response_lookup_refuses_a_finish_that_disagrees_with_the_event() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "tool_calls": [],
            "finish_reason": "length",
            "usage": fixture_usage(),
        }))
        .unwrap();
        let seq = seeded.response(blob, "the answer", None);

        let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("does not match the `finish_reason` recorded")
        );
    }

    #[test]
    fn an_old_blob_without_reasoning_reads_back_when_the_event_has_none() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": fixture_usage(),
        }))
        .unwrap();
        let seq = seeded.response(blob, "the answer", None);

        let read = super::response(&seeded.store, &seeded.id, seq).expect("an old reply");
        assert_eq!(read.reasoning, None);
        assert_eq!(read.finish_reason, FinishReason::new(FinishReason::STOP));
    }

    #[test]
    fn an_old_interrupted_blob_with_a_null_finish_reads_back() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "partial",
            "tool_calls": [],
            "finish_reason": null,
            "usage": Usage::default(),
        }))
        .unwrap();
        let seq = seeded.emitter.next_seq();
        seeded.emitter.commit(EventPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_1"),
            text: "partial".to_owned(),
            reasoning: None,
            thought_ms: None,
            tool_calls: Vec::new(),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 9,
            raw_blob: seeded.put_blob(&blob),
            interrupted: true,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        });

        let read =
            super::response(&seeded.store, &seeded.id, seq).expect("an old interrupted reply");
        assert!(read.interrupted);
        assert_eq!(read.finish_reason, FinishReason::new(FinishReason::STOP));
    }

    #[test]
    fn a_response_reads_while_the_writer_still_holds_the_session() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": fixture_usage(),
        }))
        .unwrap();
        let seq = seeded.response(blob, "the answer", None);

        assert!(
            matches!(
                seeded.store.open(&seeded.id),
                Err(StoreError::SessionLocked { .. })
            ),
            "the writer holds the lock"
        );
        super::response(&seeded.store, &seeded.id, seq).expect("a locked session still reads");
    }

    #[test]
    fn a_response_reads_from_behind_a_torn_tail_it_leaves_alone() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": fixture_usage(),
        }))
        .unwrap();
        let seq = seeded.response(blob, "the answer", None);
        let path = seeded.dir.join(EVENTS_FILE);
        let mut log = fs::read(&path).expect("read log");
        log.extend_from_slice(br#"{"seq":9,"type":"model.res"#);
        fs::write(&path, &log).expect("write torn tail");

        super::response(&seeded.store, &seeded.id, seq).expect("the committed reply still reads");
        assert_eq!(
            fs::read(&path).expect("read log"),
            log,
            "the torn tail was left alone"
        );
    }

    #[test]
    fn a_reasoning_mismatch_hint_mentions_the_legacy_omission() {
        let blob = BlobRef::new("sha256:raw");
        let reasoning = ResponseError::Mismatch {
            seq: 9,
            blob: blob.clone(),
            field: "reasoning",
        };
        assert!(
            reasoning.hint().contains("predates reasoning"),
            "{}",
            reasoning.hint()
        );

        let text = ResponseError::Mismatch {
            seq: 9,
            blob,
            field: "text",
        };
        assert!(
            !text.hint().contains("predates reasoning"),
            "{}",
            text.hint()
        );
    }

    #[test]
    fn every_response_refusal_has_a_hint() {
        let session = SessionId::from("sess_1");
        let blob = BlobRef::new("sha256:raw");
        let errors = [
            ResponseError::NoSuchEvent { session, seq: 9 },
            ResponseError::NotAResponse {
                seq: 9,
                kind: "user.message".to_owned(),
            },
            ResponseError::InvalidBlobRef {
                seq: 9,
                blob: blob.clone(),
            },
            ResponseError::MissingBlob {
                seq: 9,
                blob: blob.clone(),
                path: std::path::PathBuf::from("/tmp/blob"),
            },
            ResponseError::WrongBlob {
                seq: 9,
                blob: blob.clone(),
            },
            ResponseError::MalformedBlob {
                seq: 9,
                blob: blob.clone(),
            },
            ResponseError::Mismatch {
                seq: 9,
                blob: blob.clone(),
                field: "text",
            },
        ];
        for error in errors {
            assert!(!error.hint().is_empty(), "no hint for {error:?}");
        }
    }

    // Keep the imports that only the first test would otherwise use out of warnings
    #[allow(dead_code)]
    fn _wiring(seeded: &Seeded, call: ToolCall) {
        let _ = (&seeded.dir, call.call_id, call.name, call.arguments_raw);
        let _ = CallId::from("call_1");
    }

    fn thought_entries() -> Vec<serde_json::Value> {
        vec![json!({"type": "reasoning.text", "text": "a", "signature": "s1", "index": 0})]
    }

    #[test]
    fn a_reply_with_reasoning_details_reads_back_when_its_blob_holds_them() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "reasoning_details": thought_entries(),
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": Usage::default(),
        }))
        .unwrap();
        let seq = seeded.response_with_details(blob, Some(thought_entries()));
        super::response(&seeded.store, &seeded.id, seq).expect("a verified reply");
    }

    #[test]
    fn a_response_lookup_refuses_reasoning_details_that_disagree_with_the_event() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "reasoning_details": [{"type": "reasoning.text", "text": "other"}],
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": Usage::default(),
        }))
        .unwrap();
        let seq = seeded.response_with_details(blob, Some(thought_entries()));
        let text = super::response(&seeded.store, &seeded.id, seq)
            .unwrap_err()
            .to_string();
        assert!(
            text.contains("does not match the `reasoning_details` recorded"),
            "{text}"
        );

        let missing = serde_json::to_vec(&json!({
            "text": "the answer",
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": Usage::default(),
        }))
        .unwrap();
        let seq = seeded.response_with_details(missing, Some(thought_entries()));
        assert!(super::response(&seeded.store, &seeded.id, seq).is_err());
    }

    /// The mark that keeps a thought from being sent back is part of the record,
    /// so a blob and an event that disagree on it are not the same reply.
    #[test]
    fn a_response_lookup_checks_which_field_the_reasoning_arrived_in() {
        let seeded = Seeded::new();
        let blob = |field: Option<&str>| {
            let mut value = json!({
                "text": "the answer",
                "reasoning": "a thought",
                "tool_calls": [],
                "finish_reason": "stop",
                "usage": Usage::default(),
            });
            if let Some(field) = field {
                value["reasoning_field"] = field.into();
            }
            serde_json::to_vec(&value).unwrap()
        };
        let recorded = |blob: Vec<u8>, field: Option<ReasoningField>| {
            let seq = seeded.emitter.next_seq();
            seeded.emitter.commit(EventPayload::ModelResponse {
                req_id: ReqId::from("req_1"),
                msg_id: MsgId::from("msg_1"),
                text: "the answer".to_owned(),
                reasoning: Some("a thought".to_owned()),
                reasoning_details: None,
                served: None,
                thought_ms: None,
                tool_calls: Vec::new(),
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::default(),
                latency_ms: 1,
                raw_blob: seeded.put_blob(&blob),
                interrupted: false,
                reasoning_field: field,
            });
            super::response(&seeded.store, &seeded.id, seq)
        };

        for (in_blob, in_event) in [
            (Some("reasoning"), Some(ReasoningField::Reasoning)),
            (None, None),
        ] {
            recorded(blob(in_blob), in_event).expect("a verified reply");
        }
        for (in_blob, in_event) in [
            (None, Some(ReasoningField::Reasoning)),
            (Some("reasoning"), None),
        ] {
            let refusal = recorded(blob(in_blob), in_event).unwrap_err().to_string();
            assert!(
                refusal.contains("does not match the `reasoning_field` recorded"),
                "{refusal}"
            );
        }
    }

    /// A blob written before the field existed still agrees with an event that
    /// has none, and a reply without details writes the bytes it always did.
    #[test]
    fn a_reply_without_reasoning_details_keeps_the_bytes_it_had() {
        let seeded = Seeded::new();
        let blob = serde_json::to_vec(&json!({
            "text": "the answer",
            "tool_calls": [],
            "finish_reason": "stop",
            "usage": Usage::default(),
        }))
        .unwrap();
        let seq = seeded.response_with_details(blob, None);
        super::response(&seeded.store, &seeded.id, seq).expect("a verified reply");

        let parsed = ParsedReply {
            text: "x".to_owned(),
            reasoning: None,
            reasoning_details: None,
            tool_calls: Vec::new(),
            finish_reason: Some(FinishReason::new(FinishReason::STOP)),
            usage: Usage::default(),
            reasoning_field: None,
        };
        let value: serde_json::Value = serde_json::from_slice(&parsed.to_bytes()).unwrap();
        assert!(value.get("reasoning_details").is_none(), "{value}");
    }
}
