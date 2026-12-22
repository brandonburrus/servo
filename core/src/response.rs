//! Reading a stored `model.response` from the log it was recorded in.

use std::fmt;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use servo_agent_sdk::{
    AssistantBlock, BlobRef, EventPayload, FinishReason, Message, MsgId, ReasoningField, ReqId,
    SessionId, ToolCall, Usage,
};

use crate::hash::sha256_hex;
use crate::store::{self, SessionStore, StoreError};

/// A `model.response` whose blob was read back and checked against the record.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredReply {
    pub seq: u64,
    pub req_id: ReqId,
    pub msg_id: MsgId,
    /// The ordered blocks the model produced, with any provider metadata.
    pub blocks: Vec<AssistantBlock>,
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
    HashMismatch {
        seq: u64,
        recorded: String,
        computed: String,
    },
    MissingHash {
        seq: u64,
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
            Self::HashMismatch {
                seq,
                recorded,
                computed,
            } => write!(
                f,
                "the response at seq {seq} records reply hash `{recorded}`, but its parsed reply hashes to `{computed}`"
            ),
            Self::MissingHash { seq } => write!(
                f,
                "the response at seq {seq} cites neither a reply blob nor a payload hash"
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
            Self::HashMismatch { .. } => {
                "the event's inline reply does not match its recorded hash: the log was changed after the response was recorded"
            }
            Self::MissingHash { .. } => {
                "the record is incomplete: a reply must carry a blob or a payload hash"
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
/// This is Servo's own decoded shape, not provider wire bytes. New blobs record
/// the ordered assistant blocks, which carry provider metadata; older blobs
/// serialized `text`, `reasoning`, `tool_calls`, and an optional finish reason.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ParsedReply {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) blocks: Vec<AssistantBlock>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) tool_calls: Vec<ToolCall>,
    #[serde(default)]
    pub(crate) finish_reason: Option<FinishReason>,
    pub(crate) usage: Usage,
}

impl ParsedReply {
    pub(crate) fn from_reply(
        blocks: Vec<AssistantBlock>,
        finish_reason: FinishReason,
        usage: Usage,
    ) -> Self {
        Self {
            blocks,
            text: String::new(),
            reasoning: None,
            tool_calls: Vec::new(),
            reasoning_details: None,
            reasoning_field: None,
            finish_reason: Some(finish_reason),
            usage,
        }
    }

    /// The same record with the structured reasoning the reply carried.
    pub(crate) fn with_reasoning(
        mut self,
        reasoning_details: Option<Vec<serde_json::Value>>,
        reasoning_field: Option<ReasoningField>,
    ) -> Self {
        self.reasoning_details = reasoning_details;
        self.reasoning_field = reasoning_field;
        self
    }

    /// The blocks this blob records, deriving them from the legacy fields when
    /// the blob predates ordered blocks.
    fn canonical_blocks(&self) -> Vec<AssistantBlock> {
        if !self.blocks.is_empty() {
            return self.blocks.clone();
        }
        let mut blocks = Vec::new();
        if let Some(reasoning) = self.reasoning.as_ref().filter(|text| !text.is_empty()) {
            blocks.push(AssistantBlock::reasoning(reasoning.clone(), None));
        }
        if !self.text.is_empty() {
            blocks.push(AssistantBlock::text(self.text.clone()));
        }
        blocks.extend(
            self.tool_calls
                .iter()
                .cloned()
                .map(AssistantBlock::ToolCall),
        );
        blocks
    }

    fn assistant(&self) -> Message {
        Message::assistant_blocks(self.canonical_blocks())
    }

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
        .find(|event| event.seq() == Some(seq))
        .ok_or_else(|| ResponseError::NoSuchEvent {
            session: session.clone(),
            seq,
        })?;
    let EventPayload::ModelResponse {
        req_id,
        msg_id,
        blocks,
        reasoning_details,
        reasoning_field,
        thought_ms,
        finish_reason,
        usage,
        latency_ms,
        reply_blob,
        reply_sha256,
        interrupted,
        ..
    } = &event.payload
    else {
        return Err(ResponseError::NotAResponse {
            seq,
            kind: kind_of(&event.payload),
        });
    };
    let (blob, blob_len) = match reply_blob {
        Some(blob) => {
            if !valid_blob_ref(blob) {
                return Err(ResponseError::InvalidBlobRef {
                    seq,
                    blob: blob.clone(),
                });
            }
            let bytes = match store::read_blob_in(&dir, blob) {
                Ok(bytes) => bytes,
                Err(StoreError::Io { path, source })
                    if source.kind() == io::ErrorKind::NotFound =>
                {
                    return Err(ResponseError::MissingBlob {
                        seq,
                        blob: blob.clone(),
                        path,
                    });
                }
                Err(error) => return Err(error.into()),
            };
            let name = blob.as_str().strip_prefix("sha256:").unwrap_or("");
            if sha256_hex(&bytes).as_str() != name {
                return Err(ResponseError::WrongBlob {
                    seq,
                    blob: blob.clone(),
                });
            }
            let parsed: ParsedReply =
                serde_json::from_slice(&bytes).map_err(|_| ResponseError::MalformedBlob {
                    seq,
                    blob: blob.clone(),
                })?;
            reconcile(
                &parsed,
                blocks,
                reasoning_details.as_deref(),
                *reasoning_field,
                finish_reason,
                usage,
                *interrupted,
                seq,
                blob,
            )?;
            (blob.clone(), bytes.len() as u64)
        }
        None => {
            let recorded = reply_sha256
                .clone()
                .ok_or(ResponseError::MissingHash { seq })?;
            let parsed = ParsedReply::from_reply(blocks.clone(), finish_reason.clone(), *usage)
                .with_reasoning(reasoning_details.clone(), *reasoning_field);
            let bytes = parsed.to_bytes();
            let computed = sha256_hex(&bytes);
            if computed != recorded {
                return Err(ResponseError::HashMismatch {
                    seq,
                    recorded: recorded.to_string(),
                    computed: computed.to_string(),
                });
            }
            (
                BlobRef::new(format!("sha256:{computed}")),
                bytes.len() as u64,
            )
        }
    };
    let message = Message::assistant_blocks(blocks.clone());
    Ok(StoredReply {
        seq,
        req_id: req_id.clone(),
        msg_id: msg_id.clone(),
        blocks: blocks.clone(),
        text: message.text(),
        reasoning: message.reasoning(),
        thought_ms: *thought_ms,
        tool_calls: message.tool_calls(),
        finish_reason: finish_reason.clone(),
        usage: *usage,
        latency_ms: *latency_ms,
        interrupted: *interrupted,
        blob,
        blob_len,
    })
}

#[allow(clippy::too_many_arguments)]
fn reconcile(
    parsed: &ParsedReply,
    blocks: &[AssistantBlock],
    reasoning_details: Option<&[serde_json::Value]>,
    reasoning_field: Option<ReasoningField>,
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
    let message = Message::assistant_blocks(blocks.to_vec());
    let parsed_message = parsed.assistant();
    if parsed_message.text() != message.text() {
        return Err(mismatch("text"));
    }
    if parsed_message.reasoning() != message.reasoning() {
        return Err(mismatch("reasoning"));
    }
    if parsed.reasoning_details.as_deref() != reasoning_details {
        return Err(mismatch("reasoning_details"));
    }
    if parsed.reasoning_field != reasoning_field {
        return Err(mismatch("reasoning_field"));
    }
    if parsed_message.tool_calls() != message.tool_calls() {
        return Err(mismatch("tool_calls"));
    }
    if parsed_message.blocks() != message.blocks() {
        return Err(mismatch("blocks"));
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
mod tests;
