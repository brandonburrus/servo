use std::fs;
use std::sync::Arc;

use serde_json::json;
use servo_agent_plugin_sdk::{
    AssistantBlock, BlobRef, CallId, CommittedPayload, FinishReason, MsgId, ReqId, SessionId,
    Sha256Hex, ToolCall, Usage,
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
    fn response_with_details(&self, blob: Vec<u8>, details: Option<Vec<serde_json::Value>>) -> u64 {
        let seq = self.emitter.next_seq();
        self.emitter.commit(CommittedPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_1"),
            blocks: vec![servo_agent_plugin_sdk::AssistantBlock::text("the answer")],
            reasoning_details: details,
            served: None,
            thought_ms: None,
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 1,
            reply_blob: Some(self.put_blob(&blob)),
            reply_sha256: None,
            interrupted: false,
            reasoning_field: None,
        });
        seq
    }

    fn response(&self, blob: Vec<u8>, text: &str, reasoning: Option<&str>) -> u64 {
        let seq = self.emitter.next_seq();
        self.emitter.commit(CommittedPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_1"),
            blocks: {
                let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
                if let Some(reasoning) = reasoning.map(str::to_owned)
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
            thought_ms: Some(7),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::new(11, 13, Some(5), None),
            latency_ms: 42,
            reply_blob: Some(self.put_blob(&blob)),
            reply_sha256: None,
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
    let usage = Usage::new(11, 13, Some(5), None);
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

fn inline_blocks(text: &str) -> Vec<AssistantBlock> {
    vec![AssistantBlock::text(text.to_owned())]
}

fn commit_inline_response(
    seeded: &Seeded,
    blocks: Vec<AssistantBlock>,
    finish_reason: FinishReason,
    usage: Usage,
    reply_sha256: Option<Sha256Hex>,
) -> u64 {
    let seq = seeded.emitter.next_seq();
    seeded.emitter.commit(CommittedPayload::ModelResponse {
        req_id: ReqId::from("req_1"),
        msg_id: MsgId::from("msg_1"),
        blocks,
        thought_ms: None,
        finish_reason,
        usage,
        latency_ms: 5,
        reply_blob: None,
        reply_sha256,
        reasoning_details: None,
        reasoning_field: None,
        served: None,
        interrupted: false,
    });
    seq
}

fn reply_hash(blocks: &[AssistantBlock], finish_reason: FinishReason, usage: Usage) -> Sha256Hex {
    let parsed = ParsedReply::from_reply(blocks.to_vec(), finish_reason, usage);
    Sha256Hex::new(sha256_hex(&parsed.to_bytes()).as_str())
}

#[test]
fn a_v4_response_reads_back_from_its_inline_hash() {
    let seeded = Seeded::new();
    let blocks = inline_blocks("the answer");
    let finish = FinishReason::new(FinishReason::STOP);
    let usage = Usage::new(11, 13, Some(5), None);
    let hash = reply_hash(&blocks, finish.clone(), usage);
    let seq = commit_inline_response(&seeded, blocks, finish.clone(), usage, Some(hash.clone()));

    let read = super::response(&seeded.store, &seeded.id, seq).expect("a hashed reply");
    assert_eq!(read.text, "the answer");
    assert_eq!(read.finish_reason, finish);
    assert_eq!(read.usage, usage);
    assert_eq!(read.blob, BlobRef::new(format!("sha256:{hash}")));
    assert!(read.blob_len > 0);
}

#[test]
fn a_response_lookup_refuses_a_v4_reply_with_no_hash() {
    let seeded = Seeded::new();
    let seq = commit_inline_response(
        &seeded,
        inline_blocks("the answer"),
        FinishReason::new(FinishReason::STOP),
        Usage::default(),
        None,
    );

    let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
    assert!(
        matches!(error, ResponseError::MissingHash { seq: 1 }),
        "{error:?}"
    );
    assert!(
        error.hint().contains("blob or a payload hash"),
        "{}",
        error.hint()
    );
}

#[test]
fn a_response_lookup_refuses_a_v4_reply_whose_hash_disagrees() {
    let seeded = Seeded::new();
    let seq = commit_inline_response(
        &seeded,
        inline_blocks("the answer"),
        FinishReason::new(FinishReason::STOP),
        Usage::default(),
        Some(Sha256Hex::new("0".repeat(64))),
    );

    let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
    assert!(
        matches!(error, ResponseError::HashMismatch { .. }),
        "{error:?}"
    );
}

#[test]
fn a_response_lookup_refuses_an_event_that_is_not_a_model_response() {
    let seeded = Seeded::new();
    let seq = seeded.emitter.next_seq();
    seeded.emitter.commit(CommittedPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: MsgId::from("msg_user"),
        content: Vec::new(),
        steered: false,
        queue_id: None,
    });

    let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
    let text = error.to_string();
    assert!(text.contains("not a model.response"), "{text}");
    assert!(text.contains("user.message"), "{text}");
}

#[test]
fn a_response_lookup_refuses_a_blob_reference_that_is_not_a_sha256_name() {
    let seeded = Seeded::new();
    let seq = seeded.emitter.next_seq();
    seeded.emitter.commit(CommittedPayload::ModelResponse {
        req_id: ReqId::from("req_1"),
        msg_id: MsgId::from("msg_1"),
        blocks: {
            let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
            if let Some(reasoning) = None::<String>
                && !reasoning.is_empty()
            {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                    reasoning, None,
                ));
            }
            let text = "the answer".to_owned();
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
        reply_blob: Some(BlobRef::new("../outside")),
        reply_sha256: None,
        interrupted: false,
        reasoning_details: None,
        served: None,
        reasoning_field: None,
    });

    let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
    let text = error.to_string();
    assert!(text.contains("not a sha256: blob reference"), "{text}");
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
    assert!(text.contains("does not match the text recorded"), "{text}");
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
        text.contains("does not match the finish_reason recorded"),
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
        "usage": Usage::new(11, 13, Some(5), None),
    }))
    .unwrap();
    let seq = seeded.response(blob, "the answer", Some("the thought"));

    let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
    let text = error.to_string();
    assert!(
        text.contains("does not match the reasoning recorded"),
        "{text}"
    );
}

#[test]
fn a_parsed_reply_blob_serializes_reasoning_and_the_effective_finish_reason() {
    let reply = ParsedReply {
        blocks: Vec::new(),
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
    Usage::new(11, 13, Some(5), None)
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
    fs::write(seeded.dir.join(BLOBS_DIR).join(hash.as_str()), b"changed").expect("overwrite blob");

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
    let call = ToolCall::new(
        CallId::from("call_1"),
        "bash".to_owned(),
        r#"{"command":"ls"}"#.to_owned(),
    );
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
            .contains("does not match the tool_calls recorded")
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
            .contains("does not match the reasoning recorded")
    );
}

#[test]
fn a_response_lookup_refuses_a_usage_that_disagrees_with_the_event() {
    let seeded = Seeded::new();
    let blob = serde_json::to_vec(&json!({
        "text": "the answer",
        "tool_calls": [],
        "finish_reason": "stop",
        "usage": Usage::new(1, 2, None, None),
    }))
    .unwrap();
    let seq = seeded.response(blob, "the answer", None);

    let error = super::response(&seeded.store, &seeded.id, seq).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("does not match the usage recorded")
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
            .contains("does not match the finish_reason recorded")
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
    seeded.emitter.commit(CommittedPayload::ModelResponse {
        req_id: ReqId::from("req_1"),
        msg_id: MsgId::from("msg_1"),
        blocks: {
            let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
            if let Some(reasoning) = None::<String>
                && !reasoning.is_empty()
            {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                    reasoning, None,
                ));
            }
            let text = "partial".to_owned();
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
        latency_ms: 9,
        reply_blob: Some(seeded.put_blob(&blob)),
        reply_sha256: None,
        interrupted: true,
        reasoning_details: None,
        served: None,
        reasoning_field: None,
    });

    let read = super::response(&seeded.store, &seeded.id, seq).expect("an old interrupted reply");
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
        ResponseError::HashMismatch {
            seq: 9,
            recorded: "a".to_owned(),
            computed: "b".to_owned(),
        },
        ResponseError::MissingHash { seq: 9 },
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
        text.contains("does not match the reasoning_details recorded"),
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
        seeded.emitter.commit(CommittedPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_1"),
            blocks: vec![
                servo_agent_plugin_sdk::AssistantBlock::reasoning("a thought", None),
                servo_agent_plugin_sdk::AssistantBlock::text("the answer"),
            ],
            reasoning_details: None,
            served: None,
            thought_ms: None,
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 1,
            reply_blob: Some(seeded.put_blob(&blob)),
            reply_sha256: None,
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
            refusal.contains("does not match the reasoning_field recorded"),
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
        blocks: Vec::new(),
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

#[test]
fn every_response_refusal_names_the_event_and_what_was_wrong_with_it() {
    let blob = BlobRef::new("sha256:raw");
    let path = std::path::PathBuf::from("/tmp/blob");
    let cases = [
        (
            ResponseError::NoSuchEvent {
                session: SessionId::from("sess_1"),
                seq: 9,
            },
            "sess_1 has no event 9",
        ),
        (
            ResponseError::NotAResponse {
                seq: 9,
                kind: "user.message".to_owned(),
            },
            "seq 9 is a user.message",
        ),
        (
            ResponseError::InvalidBlobRef {
                seq: 9,
                blob: blob.clone(),
            },
            "not a sha256: blob reference",
        ),
        (
            ResponseError::MissingBlob {
                seq: 9,
                blob: blob.clone(),
                path: path.clone(),
            },
            "no blob sha256:raw at /tmp/blob",
        ),
        (
            ResponseError::WrongBlob {
                seq: 9,
                blob: blob.clone(),
            },
            "does not hash to its own name",
        ),
        (
            ResponseError::MalformedBlob {
                seq: 9,
                blob: blob.clone(),
            },
            "is not a parsed reply",
        ),
        (
            ResponseError::Mismatch {
                seq: 9,
                blob,
                field: "text",
            },
            "does not match the text recorded at seq 9",
        ),
        (
            ResponseError::HashMismatch {
                seq: 9,
                recorded: "aaa".to_owned(),
                computed: "bbb".to_owned(),
            },
            "records reply hash aaa, but its parsed reply hashes to bbb",
        ),
        (
            ResponseError::MissingHash { seq: 9 },
            "neither a reply blob nor a payload hash",
        ),
    ];
    for (error, wanted) in cases {
        let said = error.to_string();
        assert!(said.contains(wanted), "{said}");
        assert!(std::error::Error::source(&error).is_none(), "{said}");
    }
}

#[test]
fn a_store_failure_is_passed_through_with_its_cause() {
    let error = ResponseError::from(crate::store::StoreError::NotFound(SessionId::from("gone")));

    let source = std::error::Error::source(&error).expect("the store error");

    assert_eq!(source.to_string(), error.to_string());
    assert!(error.to_string().contains("gone"), "{error}");
}
