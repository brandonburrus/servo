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
    Provider, ReplyEnd, ReqId, Result, SummarizerReply, SummarizerRequest, Usage, estimate_tokens,
};
use tokio_util::sync::CancellationToken;

use crate::backup::{NO_PRICE, no_backup_worked, too_small};
use crate::config::ReasoningProfile;
use crate::events::Emitter;
use crate::permissions::plain_error;
use crate::plugins::RedactionBoundary;
use crate::provider::bounded_reply;
use crate::retry::{RetryPolicy, attempt_with_retry};
use crate::session::{CONTENT_FILTER_FINISH, ModelChoice, Providers};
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
    let mut stream = bounded_reply(provider.send(wire, cancel.clone()).await?);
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

/// A model that can be asked for a summary.
type Served = (Arc<dyn Provider>, ModelChoice, ReasoningProfile);

/// Ask the summarizer role what `request` says, record what it used, and tell `spent`.
/// One that cannot be reached is replaced by the first of its backups that can be, as
/// long as `priced` says that what it uses can be counted.
///
/// The model's own request knobs and default effort apply, as they would to a
/// session on that model. What needs a tool does not: none is offered.
pub(crate) async fn ask_summarizer(
    summarizer: &Summarizer,
    redaction: &RedactionBoundary,
    emitter: &Emitter,
    priced: impl Fn(&ModelRef) -> bool,
    spent: impl FnOnce(Bill),
    request: SummarizerRequest,
) -> Result<SummarizerReply> {
    let started = Instant::now();
    let main = summarizer.providers.resolve_summarizer()?;
    let asked = ask(&main, summarizer.retry, redaction, &request).await;
    let (said, choice) = match asked {
        Ok(said) => (said, main.1),
        Err(error) if error.is_retryable() => {
            let mut unusable = Vec::new();
            let mut answered = None;
            for (name, served) in summarizer.providers.backup_summarizers() {
                let policy = summarizer.retry.of_backup();
                let reply = async {
                    let served = served?;
                    fits(&served, &priced, &request)?;
                    let said = ask(&served, policy, redaction, &request).await?;
                    Ok::<_, Error>((said, served.1))
                };
                match reply.await {
                    Ok(reply) => {
                        answered = Some(reply);
                        break;
                    }
                    Err(why) => {
                        let why = plain_error(&redaction.redact_error(why));
                        unusable.push(format!("{name}: {why}"));
                    }
                }
            }
            match answered {
                Some(answered) => answered,
                None if unusable.is_empty() => return Err(error),
                None => return Err(no_backup_worked(error, &unusable)),
            }
        }
        Err(error) => return Err(error),
    };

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

/// Refuse a backup that could not read `request`, or whose cost nobody could count.
fn fits(
    (_, choice, profile): &Served,
    priced: impl Fn(&ModelRef) -> bool,
    request: &SummarizerRequest,
) -> Result<()> {
    let holds = estimate_tokens(request.instructions.len() + request.input.len());
    if let Some(why) = too_small(profile.context_window, holds) {
        return Err(Error::Invalid(why));
    }
    if !priced(&ModelRef::new(&choice.provider, &choice.model)) {
        return Err(Error::Invalid(NO_PRICE.to_owned()));
    }
    Ok(())
}

/// Ask one model, as often as `policy` lets it fail.
async fn ask(
    (provider, _, profile): &Served,
    policy: RetryPolicy,
    redaction: &RedactionBoundary,
    request: &SummarizerRequest,
) -> Result<Said> {
    let mut params = profile.request.clone();
    // Those the endpoint's `extra_body` sets are left out where the provider is
    // resolved.
    params.remove("tool_choice");
    params.remove("parallel_tool_calls");
    // The answer is prose, whatever format the endpoint's `extra_body` asks for on
    // every request: a `null` is what keeps the encoder from merging one in.
    params.insert("response_format".to_owned(), serde_json::Value::Null);
    let mut wanted = ModelRequest::new(
        request.instructions.clone(),
        vec![Message::user(request.input.clone())],
        Vec::new(),
        params,
        profile.default.clone(),
        // One request with its own prompt has no prefix to keep warm.
        false,
        Media::default(),
    );
    wanted.dialect = profile.dialect;
    wanted.max_output_tokens = profile.max_output_tokens;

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
        let said = send(&**provider, &wanted).await?;
        if said.finish.is_none() {
            return Err(Error::Stream(
                "the reply ended before saying why it stopped".to_owned(),
            ));
        }
        Ok(said)
    };
    let mut said = attempt_with_retry(&policy, &never, attempt, |_| {})
        .await
        .map_err(|error| redaction.redact_error(error))?
        .ok_or_else(|| Error::Other("the summarizer request was cancelled".to_owned()))?;
    if let Some(pass) = redaction.pass() {
        pass.text(&mut said.text);
    }
    Ok(said)
}

#[cfg(test)]
mod tests;
