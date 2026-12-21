//! Reading a stored `model.response` from the log it was recorded in.

use std::fmt;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use servo_agent_sdk::{
    BlobRef, EventPayload, FinishReason, MsgId, ReqId, SessionId, ToolCall, Usage,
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
        thought_ms,
        tool_calls,
        finish_reason,
        usage,
        latency_ms,
        reply_blob,
        interrupted,
    } = &event.payload
    else {
        return Err(ResponseError::NotAResponse {
            seq,
            kind: kind_of(&event.payload),
        });
    };
    let blob = reply_blob.clone();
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
mod tests;
