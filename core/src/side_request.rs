//! One request to one provider with nothing around it: no session, no tools, no
//! transcript.
//!
//! What the harness asks a model on its own account goes this way: a session's
//! title ([`crate::titler`]) and a compaction summary ([`ask_summarizer`]). The
//! caller builds the request and decides what a refusal or a cut-off reply means.

use std::sync::Arc;
use std::time::Instant;

use futures::StreamExt as _;
use servo_agent_sdk::{
    CommittedPayload, Error, FinishReason, Media, Message, ModelDelta, ModelRef, ModelRequest,
    Provider, ReplyEnd, ReqId, Result, SummarizerReply, SummarizerRequest, Usage,
};
use tokio_util::sync::CancellationToken;

use crate::events::Emitter;
use crate::plugins::RedactionBoundary;
use crate::retry::{RetryPolicy, attempt_with_retry};
use crate::session::{CONTENT_FILTER_FINISH, Providers};
use crate::tree::Bill;

/// Who answers a session's side requests, and how hard a failed one is retried.
#[derive(Clone, Debug)]
pub(crate) struct Summarizer {
    pub(crate) providers: Arc<dyn Providers>,
    pub(crate) retry: RetryPolicy,
}

/// What came back: the text, and why it ended when the endpoint said.
#[derive(Debug, Default)]
pub(crate) struct Said {
    pub(crate) text: String,
    pub(crate) finish: Option<FinishReason>,
    pub(crate) usage: Usage,
}

impl Said {
    /// The model declined, or the endpoint's filter ended the reply: the text is
    /// what was said instead of an answer.
    pub(crate) fn declined(&self) -> bool {
        self.finish
            .as_ref()
            .is_some_and(|finish| finish.is_refusal() || finish.as_str() == CONTENT_FILTER_FINISH)
    }
}

/// Send `request` once and read the reply to its end.
///
/// Dropping the future cancels the request.
pub(crate) async fn send(provider: &dyn Provider, request: &ModelRequest) -> Result<Said> {
    let cancel = CancellationToken::new();
    // The token is cancelled when the wait ends, so a request that is still
    // running does not outlive the answer it was for.
    let _stop = cancel.clone().drop_guard();
    provider.prepare().await?;
    let wire = provider.encode(request)?;
    let mut stream = provider.send(wire, cancel.clone()).await?;
    let mut said = Said::default();
    while let Some(delta) = stream.next().await {
        match delta? {
            ModelDelta::Text(delta) => said.text.push_str(&delta.text),
            ModelDelta::Finish {
                finish_reason,
                usage,
            } => {
                said.finish = Some(finish_reason);
                said.usage = usage;
                break;
            }
            _ => {}
        }
    }
    Ok(said)
}

/// Ask the summarizer role what `request` says, record what it used, and tell `spent`.
///
/// The model's own request knobs and default effort apply, as they would to a
/// session on that model. What needs a tool does not: none is offered.
pub(crate) async fn ask_summarizer(
    summarizer: &Summarizer,
    redaction: &RedactionBoundary,
    emitter: &Emitter,
    spent: impl FnOnce(Bill),
    request: SummarizerRequest,
) -> Result<SummarizerReply> {
    let (provider, choice, profile) = summarizer.providers.resolve_summarizer()?;
    let mut params = profile.request.clone();
    // Those the endpoint's `extra_body` sets are left out where the provider is
    // resolved.
    params.remove("tool_choice");
    params.remove("parallel_tool_calls");
    // The answer is prose, whatever format the endpoint's `extra_body` asks for on
    // every request: a `null` is what keeps the encoder from merging one in.
    params.insert("response_format".to_owned(), serde_json::Value::Null);
    let mut wanted = ModelRequest::new(
        request.instructions,
        vec![Message::user(request.input)],
        Vec::new(),
        params,
        profile.default.clone(),
        // One request with its own prompt has no prefix to keep warm.
        false,
        Media::default(),
    );
    wanted.dialect = profile.dialect;
    wanted.max_output_tokens = profile.max_output_tokens;

    let started = Instant::now();
    // Never cancelled: whoever stops waiting drops this future, which drops the
    // attempt in flight with it.
    let never = CancellationToken::new();
    let attempt = || async {
        // First, because the key a provider resolves on first use is a secret to
        // scrub from then on, and the text may hold it.
        provider.prepare().await?;
        let mut wanted = wanted.clone();
        if let Some(pass) = redaction.pass() {
            pass.request(&mut wanted);
        }
        let said = send(&*provider, &wanted).await?;
        if said.finish.is_none() {
            return Err(Error::Stream(
                "the reply ended before saying why it stopped".to_owned(),
            ));
        }
        Ok(said)
    };
    let mut said = attempt_with_retry(&summarizer.retry, &never, attempt, |_| {})
        .await
        .map_err(|error| redaction.redact_error(error))?
        .ok_or_else(|| Error::Other("the summarizer request was cancelled".to_owned()))?;
    if let Some(pass) = redaction.pass() {
        pass.text(&mut said.text);
    }

    let end = if said.declined() {
        ReplyEnd::Refused
    } else if said.finish.as_ref().is_some_and(FinishReason::is_length) {
        ReplyEnd::Truncated
    } else if said
        .finish
        .as_ref()
        .is_some_and(|finish| finish.as_str() == FinishReason::ERROR)
    {
        ReplyEnd::Interrupted
    } else {
        ReplyEnd::Complete
    };
    spent(Bill {
        model: ModelRef::new(&choice.provider, &choice.model),
        usage: said.usage,
    });
    emitter.commit(CommittedPayload::ModelSideRequest {
        req_id: ReqId::from(format!("side_{}", crate::id::new_id_string())),
        purpose: request.purpose,
        provider: choice.provider,
        model: choice.model,
        finish_reason: said
            .finish
            .unwrap_or_else(|| FinishReason::new(FinishReason::STOP)),
        usage: said.usage,
        latency_ms: started.elapsed().as_millis() as u64,
    });
    Ok(SummarizerReply::new(said.text, end, said.usage))
}

#[cfg(test)]
mod tests;
