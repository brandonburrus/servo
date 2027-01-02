//! One request to one provider with nothing around it: no session, no tools, no
//! transcript.
//!
//! What the harness asks a model on its own account goes this way: a session's
//! title ([`crate::titler`]) and a compaction summary ([`ask_summarizer`]). The
//! caller builds the request, decides what a refusal or a cut-off reply means, and
//! records a reply. One that never finished is recorded here.

use std::sync::Arc;
use std::time::Instant;

use futures::StreamExt as _;
use futures::stream::BoxStream;
use serde_json::Value;
use servo_agent_plugin_sdk::{
    CacheTtl, Error, FinishReason, Media, Message, ModelDelta, ModelRef, ModelRequest, Provider,
    REVIEW_PURPOSE, ReplyEnd, ReqId, Result, SummarizerReply, SummarizerRequest, Usage,
    estimate_tokens,
};
use tokio_util::sync::CancellationToken;

use crate::aside::AsideSeed;
use crate::backup::{NO_PRICE, no_backup_worked, too_small};
use crate::config::ReasoningProfile;
use crate::metering::{Answered, Meter, Sending, Try, side_id};
use crate::own_text::OwnText;
use crate::permissions::plain_error;
use crate::plugins::RedactionBoundary;
use crate::provider::bounded_reply;
use crate::retry::{RetryPolicy, attempt_with_retry};
use crate::session::{CONTENT_FILTER_FINISH, ModelChoice, Providers};

/// Who answers a session's side requests, and how hard a failed one is retried.
#[derive(Clone, Debug)]
pub(crate) struct Summarizer {
    pub(crate) providers: Arc<dyn Providers>,
    pub(crate) retry: RetryPolicy,
    /// What a copy of the session is made of.
    pub(crate) aside: AsideSeed,
}

/// What came back: the text, and why it ended when the endpoint said.
#[derive(Debug, Default)]
pub(crate) struct Said {
    pub(crate) text: String,
    pub(crate) finish: Option<FinishReason>,
    pub(crate) usage: Usage,
    /// How long the provider was asked to keep what the request wrote to its cache.
    pub(crate) cache_ttl: Option<CacheTtl>,
    /// What was asked, when whoever records this keeps it.
    pub(crate) asked: Option<OwnText>,
}

/// On whose account a request goes, and what for.
#[derive(Clone, Copy)]
pub(crate) struct Account<'a> {
    pub(crate) meter: &'a Meter,
    pub(crate) purpose: &'a str,
    pub(crate) choice: &'a ModelChoice,
}

impl Account<'_> {
    pub(crate) fn model(&self) -> ModelRef {
        ModelRef::new(&self.choice.provider, &self.choice.model)
    }

    /// Follow a request of `bytes` that is about to go out.
    pub(crate) fn follow(
        &self,
        bytes: usize,
        cache_ttl: Option<CacheTtl>,
        text: Option<OwnText>,
    ) -> Try {
        self.meter.follow(Sending {
            req_id: side_id(),
            purpose: Some(self.purpose.to_owned()),
            model: self.model(),
            cache_ttl,
            bytes,
            text,
        })
    }

    /// Record the request that `said` answers, which was first sent at `started`.
    pub(crate) fn answered(&self, said: &Said, started: Instant) -> ReqId {
        let req_id = side_id();
        self.meter.answered(Answered {
            req_id: req_id.clone(),
            purpose: self.purpose.to_owned(),
            model: self.model(),
            finish: said.finish.clone(),
            usage: said.usage,
            cache_ttl: said.cache_ttl,
            latency_ms: started.elapsed().as_millis() as u64,
            text: said
                .asked
                .clone()
                .map(|asked| asked.answered(said.text.as_str())),
        });
        req_id
    }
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

/// Send `request` once and read the reply until it says why it ends.
///
/// Dropping the future cancels the request, which is then recorded as one that was cut
/// off.
pub(crate) async fn send(
    provider: &dyn Provider,
    request: &ModelRequest,
    account: Account<'_>,
) -> Result<Said> {
    let cancel = CancellationToken::new();
    // The token is cancelled when the wait ends, so a request that is still
    // running does not outlive the answer it was for.
    let _stop = cancel.clone().drop_guard();
    provider.prepare().await?;
    let wire = provider.encode(request)?;
    let cache_ttl = request.cache_ttl.filter(|_| request.cache_markers);
    // A review that was answered is kept by whoever asked it, with its questions apart.
    let text = OwnText::of(request);
    let asked = (account.purpose != REVIEW_PURPOSE).then(|| text.clone());
    let sent = account.follow(wire.body.len(), cache_ttl, Some(text));
    let reply = read(provider.send(wire, cancel.clone()), &sent).await;
    match reply {
        Ok(said) => {
            sent.finished();
            Ok(Said {
                cache_ttl,
                asked,
                ..said
            })
        }
        Err(error) => {
            sent.failed(&error);
            Err(error)
        }
    }
}

async fn read(
    reply: impl Future<Output = Result<BoxStream<'static, Result<ModelDelta>>>>,
    sent: &Try,
) -> Result<Said> {
    let mut stream = bounded_reply(reply.await?);
    let mut said = Said::default();
    while let Some(delta) = stream.next().await {
        let delta = delta?;
        sent.heard(&delta);
        match delta {
            ModelDelta::Text(delta) => said.text.push_str(&delta.text),
            ModelDelta::Finish {
                finish_reason,
                usage,
            } => {
                said.finish = Some(finish_reason);
                said.usage = usage;
                return Ok(said);
            }
            _ => {}
        }
    }
    Err(Error::Stream(
        "the reply ended before saying why it stopped".to_owned(),
    ))
}

/// A model that can be asked for a summary.
pub(crate) type Served = (Arc<dyn Provider>, ModelChoice, ReasoningProfile);

/// Ask the summarizer role what `request` says, and record what it used with `meter`.
/// One that cannot be reached is replaced by the first of its backups that can be, as
/// long as what that uses can be counted.
///
/// The model's own request knobs and default effort apply, as they would to a
/// session on that model. What needs a tool does not: none is offered.
pub(crate) async fn ask_summarizer(
    summarizer: &Summarizer,
    redaction: &RedactionBoundary,
    meter: &Meter,
    request: SummarizerRequest,
) -> Result<SummarizerReply> {
    let started = Instant::now();
    let main = summarizer.providers.resolve_summarizer()?;
    let asked = ask(&main, summarizer.retry, redaction, meter, (&request).into()).await;
    let (said, choice) = match asked {
        Ok(said) => (said, main.1),
        Err(error) if error.is_retryable() => {
            let mut unusable = Vec::new();
            let mut answered = None;
            for (name, served) in summarizer.providers.backup_summarizers() {
                let policy = summarizer.retry.of_backup();
                let reply = async {
                    let served = served?;
                    fits(&served, meter, &request)?;
                    let said = ask(&served, policy, redaction, meter, (&request).into()).await?;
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

    let end = end_of(&said);
    let account = Account {
        meter,
        purpose: &request.purpose,
        choice: &choice,
    };
    account.answered(&said, started);
    Ok(SummarizerReply::new(said.text, end, said.usage))
}

/// Why the reply `said` ended.
pub(crate) fn end_of(said: &Said) -> ReplyEnd {
    let finish = said.finish.as_ref();
    if said.declined() {
        ReplyEnd::Refused
    } else if finish.is_some_and(FinishReason::is_length) {
        ReplyEnd::Truncated
    } else if finish.is_some_and(|finish| finish.as_str() == FinishReason::ERROR) {
        ReplyEnd::Interrupted
    } else {
        ReplyEnd::Complete
    }
}

/// What one model is asked, with no tool.
#[derive(Clone)]
pub(crate) struct Wanted<'a> {
    pub(crate) instructions: &'a str,
    pub(crate) input: &'a str,
    pub(crate) purpose: &'a str,
    /// The `response_format`, when the answer is no prose.
    pub(crate) format: Option<Value>,
    /// The most tokens of the answer, when that is less than the model may give.
    pub(crate) most_output: Option<u64>,
}

impl<'a> From<&'a SummarizerRequest> for Wanted<'a> {
    fn from(request: &'a SummarizerRequest) -> Self {
        Self {
            instructions: &request.instructions,
            input: &request.input,
            purpose: &request.purpose,
            format: None,
            most_output: None,
        }
    }
}

/// Refuse a backup that could not read `request`, or whose cost nobody could count.
fn fits((_, choice, profile): &Served, meter: &Meter, request: &SummarizerRequest) -> Result<()> {
    let holds = estimate_tokens(request.instructions.len() + request.input.len());
    if let Some(why) = too_small(profile.context_window, holds) {
        return Err(Error::Invalid(why));
    }
    if !meter.counts_cost(&ModelRef::new(&choice.provider, &choice.model)) {
        return Err(Error::Invalid(NO_PRICE.to_owned()));
    }
    Ok(())
}

/// Ask one model, as often as `policy` lets it fail.
pub(crate) async fn ask(
    (provider, choice, profile): &Served,
    policy: RetryPolicy,
    redaction: &RedactionBoundary,
    meter: &Meter,
    request: Wanted<'_>,
) -> Result<Said> {
    let mut params = profile.request.clone();
    // Those the endpoint's `extra_body` sets are left out where the provider is
    // resolved.
    params.remove("tool_choice");
    params.remove("parallel_tool_calls");
    // Whatever format the endpoint's `extra_body` asks for on every request: for prose a
    // `null` is what keeps the encoder from merging one in.
    let format = request.format.unwrap_or(Value::Null);
    params.insert("response_format".to_owned(), format);
    let mut wanted = ModelRequest::new(
        request.instructions.to_owned(),
        vec![Message::user(request.input)],
        Vec::new(),
        params,
        profile.default.clone(),
        // One request with its own prompt has no prefix to keep warm.
        false,
        Media::default(),
    );
    wanted.dialect = profile.dialect;
    // One that is never told a limit takes what the model gives.
    wanted.max_output_tokens = match (profile.max_output_tokens, request.most_output) {
        (Some(most), Some(wanted)) => Some(most.min(wanted)),
        (most, _) => most,
    };

    let account = Account {
        meter,
        purpose: request.purpose,
        choice,
    };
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
        send(&**provider, &wanted, account).await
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
pub(crate) mod tests;
