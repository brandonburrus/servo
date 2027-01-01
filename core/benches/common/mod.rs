//! A long conversation and a session resumed over it, for the benches that
//! measure what a transcript of that size costs.

use std::sync::Arc;

use async_trait::async_trait;
use futures::stream::BoxStream;
use servo_agent_core::{
    DiscardEvents, Emitter, EventSink, FANOUT_CAPACITY, Fanout, LocalExecutor, Prompt,
    RedactionBoundary, ResumeFindings, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session,
    SessionSettings, SharedContext, Shell, ShellSettings, StoredLog, render,
};
use servo_agent_plugin_sdk::redaction::PatternRedactor;
use servo_agent_plugin_sdk::{
    AssistantBlock, BlobRef, CommittedPayload, ContentPart, Contributions, EditContextPolicy,
    Event, FinishReason, ModelDelta, ModelRequest, MsgId, PromptEnv, Provider, ReqId, Result,
    SessionId, Sha256Hex, TextDelta, Usage, WireRequest,
};
use tokio_util::sync::CancellationToken;

/// Rows in the long transcript.
pub(crate) const ROWS: usize = 10_000;

pub(crate) fn created(id: &SessionId) -> Event {
    Event::committed(
        1,
        "2026-12-09T10:00:00.000Z",
        CommittedPayload::SessionCreated {
            system_prompt_layout: None,
            schema_version: 1,
            session_id: id.clone(),
            parent_id: None,
            depth: 0,
            cwd: "/work".to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat_completions".to_owned(),
            executor: "none".to_owned(),
            servo_version: "0.9.0".to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            system_prompt_blob: BlobRef::new("sha256:abc"),
            reasoning_effort: None,
            forked_from: None,
            automation: None,
            purpose: None,
            handed_off_from: None,
            source: None,
            chat: false,
        },
    )
}

/// A log of `ROWS` messages of about 500 bytes each, a person and the model in turn.
pub(crate) fn long_log(id: &SessionId) -> Vec<Event> {
    let body = "lorem ipsum dolor sit amet, consectetur adipiscing elit ".repeat(9);
    let mut events = vec![created(id)];
    for seq in 2..=ROWS as u64 + 1 {
        let text = format!("{seq} {body}");
        let payload = if seq % 2 == 0 {
            CommittedPayload::UserMessage {
                keyed: Vec::new(),
                typed: None,
                drafted: false,
                msg_id: MsgId::from(format!("msg_{seq}")),
                content: vec![ContentPart::Text { text }],
                steered: false,
                queue_id: None,
            }
        } else {
            CommittedPayload::ModelResponse {
                req_id: ReqId::from(format!("req_{seq}")),
                msg_id: MsgId::from(format!("msg_{seq}")),
                blocks: vec![AssistantBlock::text(text)],
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::default(),
                latency_ms: 5,
                thought_ms: None,
                reply_blob: None,
                reply_sha256: None,
                interrupted: false,
                reasoning_details: None,
                served: None,
                reasoning_field: None,
            }
        };
        events.push(Event::committed(seq, "2026-12-09T10:00:01.000Z", payload));
    }
    events
}

/// A provider that streams `deltas` one-word pieces and stops.
pub(crate) struct Scripted {
    pub(crate) deltas: usize,
}

#[async_trait]
impl Provider for Scripted {
    fn id(&self) -> &str {
        "chat_completions"
    }

    fn encode(&self, request: &ModelRequest) -> Result<WireRequest> {
        Ok(WireRequest::new(
            serde_json::to_vec(&request.messages).expect("messages serialize"),
        ))
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let deltas = (0..self.deltas)
            .map(|_| Ok(ModelDelta::Text(TextDelta::new("word "))))
            .chain([Ok(ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::default(),
            })])
            .collect::<Vec<_>>();
        Ok(Box::pin(futures::stream::iter(deltas)))
    }
}

pub(crate) fn prompt() -> Prompt {
    futures::FutureExt::now_or_never(render(
        &PromptEnv::new("linux", "x86_64", "."),
        &Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    ))
    .expect("a prompt with nothing to wait for renders at once")
}

fn settings(id: &SessionId) -> SessionSettings {
    SessionSettings {
        session_id: id.clone(),
        parent_id: None,
        depth: 0,
        automation: None,
        purpose: None,
        handed_off_from: None,
        source: None,
        cwd: "/work".to_owned(),
        model: "m".to_owned(),
        provider: "p".to_owned(),
        api: "chat_completions".to_owned(),
        executor: "none".to_owned(),
        servo_version: "0.9.0".to_owned(),
        plugins: Vec::new(),
        params: serde_json::Map::new(),
        retry: RetryPolicy::immediate(),
        blobs: None,
        providers: None,
        dispatcher: None,
        hooks: Vec::new(),
        hook_timeouts: std::collections::BTreeMap::new(),
        session_dir: None,
        reasoning: Default::default(),
        reasoning_effort: None,
    }
}

/// A session resumed over `log` the way the CLI wires one: a fanout for the
/// surface, the edit policy, a redaction boundary, and a published context.
pub(crate) fn resumed(
    id: &SessionId,
    log: &StoredLog,
    fanout: Arc<Fanout>,
    provider: Arc<dyn Provider>,
) -> Session {
    let mut session = Session::resume(
        settings(id),
        prompt(),
        provider,
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(".")),
        Emitter::new(fanout),
        log,
        ResumeFindings::default(),
    )
    .with_context_policy(Arc::new(EditContextPolicy));
    session.set_redaction(RedactionBoundary::new(
        Some(Arc::new(PatternRedactor::new())),
        None,
    ));
    session.share_context(&SharedContext::default());
    session
}

pub(crate) fn fanout(history: Vec<Event>) -> Arc<Fanout> {
    let discard: Arc<dyn EventSink> = Arc::new(DiscardEvents);
    Fanout::new(discard.clone(), discard, FANOUT_CAPACITY, history)
}
