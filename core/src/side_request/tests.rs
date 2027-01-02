use crate::aside::AsideSeed;
use std::collections::VecDeque;
use std::fmt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::{self, BoxStream};
use servo_agent_plugin_sdk::{
    Event, EventPayload, EventSink, PriceTable, Pricing, ReasoningEffort, SpendCap, TextDelta,
    WireRequest,
};

use super::*;
use crate::config::ReasoningProfile;
use crate::events::Emitter;
use crate::session::{ModelChoice, ResolvedProvider};

/// One scripted attempt: the request is refused, or the stream says these.
pub(crate) enum Attempt {
    Refused(Error),
    Says(Vec<Result<ModelDelta>>),
    Never,
}

pub(crate) struct Scripted {
    attempts: Mutex<VecDeque<Attempt>>,
    asked: Mutex<Vec<ModelRequest>>,
    cancelled: Arc<AtomicBool>,
    /// A key the first `prepare` resolves, and where it is then known.
    key: Option<(&'static str, RedactionBoundary)>,
}

impl Scripted {
    pub(crate) fn new(attempts: impl IntoIterator<Item = Attempt>) -> Arc<Self> {
        Arc::new(Self {
            attempts: Mutex::new(attempts.into_iter().collect()),
            asked: Mutex::new(Vec::new()),
            cancelled: Arc::default(),
            key: None,
        })
    }

    pub(crate) fn asked(&self) -> Vec<ModelRequest> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl Provider for Scripted {
    fn id(&self) -> &str {
        "test"
    }

    async fn prepare(&self) -> Result<()> {
        if let Some((key, known)) = &self.key {
            known.add_seeds([*key]);
        }
        Ok(())
    }

    fn encode(&self, request: &ModelRequest) -> Result<WireRequest> {
        self.asked.lock().unwrap().push(request.clone());
        Ok(WireRequest::new(Vec::new()))
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    async fn send(
        &self,
        _wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let attempt = self.attempts.lock().unwrap().pop_front();
        match attempt.expect("one attempt too many") {
            Attempt::Refused(error) => Err(error),
            Attempt::Says(deltas) => Ok(Box::pin(stream::iter(deltas))),
            Attempt::Never => {
                let cancelled = Arc::clone(&self.cancelled);
                tokio::spawn(async move {
                    cancel.cancelled().await;
                    cancelled.store(true, Ordering::SeqCst);
                });
                Ok(Box::pin(stream::pending()))
            }
        }
    }
}

struct Host {
    backups: Vec<(&'static str, Result<Arc<Scripted>>, ReasoningProfile)>,
    provider: Arc<Scripted>,
    profile: ReasoningProfile,
}

impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Host")
    }
}

impl Providers for Host {
    fn resolve(&self, _spec: &str) -> Result<ResolvedProvider> {
        Err(Error::Invalid("no default here".to_owned()))
    }

    fn resolve_summarizer(&self) -> Result<ResolvedProvider> {
        Ok((
            Arc::clone(&self.provider) as Arc<dyn Provider>,
            ModelChoice {
                provider: "test".to_owned(),
                model: "small".to_owned(),
                api: "chat".to_owned(),
            },
            self.profile.clone(),
        ))
    }
    fn backup_summarizers(&self) -> Vec<crate::BackupSummarizer> {
        let served = self.backups.iter().map(|(model, provider, profile)| {
            let choice = ModelChoice {
                provider: "other".to_owned(),
                model: (*model).to_owned(),
                api: "chat".to_owned(),
            };
            let provider = provider.clone();
            let served =
                provider.map(|provider| (provider as Arc<dyn Provider>, choice, profile.clone()));
            (format!("other/{model}"), served)
        });
        served.collect()
    }
}

#[derive(Default)]
struct Log(Mutex<Vec<EventPayload>>);

impl EventSink for Log {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.0.lock().unwrap().push(event.payload);
        Ok(())
    }
}

pub(crate) struct Hides;

impl servo_agent_plugin_sdk::Redactor for Hides {
    fn id(&self) -> &str {
        "hides"
    }

    fn redact(&self, text: &str, _: &[String]) -> servo_agent_plugin_sdk::Redaction {
        servo_agent_plugin_sdk::Redaction::new(
            text.replace("sk-secret", "[redacted]"),
            text.matches("sk-secret").count(),
        )
    }
}

fn text(said: &str) -> Result<ModelDelta> {
    Ok(ModelDelta::Text(TextDelta::new(said.to_owned())))
}

fn finish(reason: &str) -> Result<ModelDelta> {
    Ok(ModelDelta::Finish {
        finish_reason: FinishReason::new(reason),
        usage: Usage::new(120, 30, None, None),
    })
}

pub(crate) fn says(said: &str, reason: &str) -> Attempt {
    Attempt::Says(vec![text(said), finish(reason)])
}

pub(crate) fn unavailable() -> Attempt {
    Attempt::Refused(Error::Connect("connection refused".to_owned()))
}

fn summarizer(provider: &Arc<Scripted>, profile: ReasoningProfile) -> Summarizer {
    Summarizer {
        providers: Arc::new(Host {
            backups: Vec::new(),
            provider: Arc::clone(provider),
            profile,
        }),
        retry: RetryPolicy::immediate(),
        aside: AsideSeed::default(),
    }
}

/// Ask `provider` to work on `input`, and give back the answer and what was logged.
async fn ask(
    provider: &Arc<Scripted>,
    input: &str,
) -> (Result<SummarizerReply>, Vec<EventPayload>) {
    let log = Arc::new(Log::default());
    let reply = ask_summarizer(
        &summarizer(provider, ReasoningProfile::default()),
        &RedactionBoundary::new(Some(Arc::new(Hides)), None),
        &Meter::alone(log.clone()),
        SummarizerRequest::new("compaction", "shorten this", input),
    )
    .await;
    let logged = log.0.lock().unwrap().clone();
    (reply, logged)
}

#[tokio::test]
async fn the_answer_comes_back_and_what_it_used_is_recorded() {
    let provider = Scripted::new([says("short", FinishReason::STOP)]);

    let (reply, logged) = ask(&provider, "something long").await;

    let reply = reply.expect("an answer");
    assert_eq!(reply.text, "short");
    assert_eq!(reply.end, ReplyEnd::Complete);
    assert_eq!(reply.usage.input_tokens, 120);
    let [
        EventPayload::ModelSideRequest {
            req_id,
            purpose,
            provider: asked,
            model,
            finish_reason,
            usage,
            ..
        },
    ] = &logged[..]
    else {
        panic!("one record: {logged:?}");
    };
    assert!(req_id.as_str().starts_with("side_"), "{req_id:?}");
    assert_eq!(
        (purpose.as_str(), asked.as_str(), model.as_str()),
        ("compaction", "test", "small")
    );
    assert_eq!(finish_reason.as_str(), "stop");
    assert_eq!((usage.input_tokens, usage.output_tokens), (120, 30));
}

/// What was asked and answered is kept by the id of its record, without secrets, also when the
/// answer never came.
#[tokio::test]
async fn what_it_was_asked_is_kept_beside_the_log() {
    let broken = || Attempt::Says(vec![text("half of")]);
    let first = says("it is sk-secret", FinishReason::STOP);
    let tries = RetryPolicy::immediate().max_attempts;
    let provider = Scripted::new(std::iter::once(first).chain((0..tries).map(|_| broken())));
    let session = tempfile::tempdir().expect("a folder");
    let log = Arc::new(Log::default());
    let meter = Meter::alone(log.clone()).keeping_in(Some(session.path()));
    for answered in [true, false] {
        let reply = ask_summarizer(
            &summarizer(&provider, ReasoningProfile::default()),
            &RedactionBoundary::new(Some(Arc::new(Hides)), None),
            &meter,
            SummarizerRequest::new("compaction", "shorten this", "sk-secret is long"),
        )
        .await;
        assert_eq!(reply.is_ok(), answered);
    }

    let logged = log.0.lock().unwrap().clone();
    let kept: Vec<_> = logged
        .iter()
        .map(|payload| match payload {
            EventPayload::ModelSideRequest { req_id, .. }
            | EventPayload::ModelUnfinished { req_id, .. } => {
                let sent = crate::own_text::read(session.path(), req_id).expect("it reads");
                sent.expect("it is kept")
            }
            other => panic!("a record of a request: {other:?}"),
        })
        .collect();
    assert_eq!(kept[0].answer.as_deref(), Some("it is [redacted]"));
    assert!(kept.len() > 1 && kept[1..].iter().all(|sent| sent.answer.is_none()));
    for sent in kept {
        assert_eq!(sent.instructions.as_deref(), Some("shorten this"));
        assert_eq!(sent.input, "[redacted] is long");
    }
}

/// A folder that can't be written is said once for the request, and the answer stands.
#[tokio::test]
async fn what_cannot_be_kept_is_said_and_the_answer_stands() {
    let provider = Scripted::new([says("short", FinishReason::STOP)]);
    let session = tempfile::tempdir().expect("a folder");
    std::fs::write(session.path().join("requests"), "a file").expect("written");
    let log = Arc::new(Log::default());
    let reply = ask_summarizer(
        &summarizer(&provider, ReasoningProfile::default()),
        &RedactionBoundary::default(),
        &Meter::alone(log.clone()).keeping_in(Some(session.path())),
        SummarizerRequest::new("compaction", "shorten this", "long"),
    )
    .await;
    assert_eq!(reply.expect("an answer").text, "short");
    let logged = log.0.lock().unwrap();
    let warned = |event: &&EventPayload| matches!(event, EventPayload::Warning { code, .. } if code == "request_kept");
    assert_eq!(logged.iter().filter(warned).count(), 1, "{logged:?}");
}

/// The text it reads is untrusted, so nothing it says can run; and the answer is
/// prose, so a format configured for the model's own answers is not asked for.
#[tokio::test]
async fn it_keeps_the_models_knobs_and_leaves_out_what_a_tool_or_a_format_needs() {
    let provider = Scripted::new([says("short", FinishReason::STOP)]);
    let effort = ReasoningEffort::parse("low").unwrap();
    let request = serde_json::json!({
        "temperature": 0.2,
        "tool_choice": "required",
        "parallel_tool_calls": true,
        "response_format": {"type": "json_object"},
    });
    let profile = ReasoningProfile {
        default: Some(effort.clone()),
        request: request.as_object().unwrap().clone(),
        max_output_tokens: Some(4_096),
        ..ReasoningProfile::default()
    };

    ask_summarizer(
        &summarizer(&provider, profile),
        &RedactionBoundary::default(),
        &Meter::alone(Arc::new(Log::default())),
        SummarizerRequest::new("compaction", "shorten this", "something long"),
    )
    .await
    .expect("an answer");

    let asked = &provider.asked()[0];
    assert!(asked.tools.is_empty());
    assert_eq!(asked.system_prompt, "shorten this");
    assert_eq!(asked.max_output_tokens, Some(4_096));
    assert_eq!(asked.reasoning_effort, Some(effort));
    assert_eq!(
        serde_json::Value::Object(asked.params.clone()),
        serde_json::json!({"temperature": 0.2, "response_format": null})
    );
}

#[tokio::test]
async fn a_secret_is_scrubbed_from_what_is_sent_and_from_what_comes_back() {
    let provider = Scripted::new([says("the key is sk-secret", FinishReason::STOP)]);

    let (reply, _) = ask(&provider, "export KEY=sk-secret").await;

    assert_eq!(
        provider.asked()[0].messages[0].text(),
        "export KEY=[redacted]"
    );
    assert_eq!(reply.unwrap().text, "the key is [redacted]");
}

/// Scrubs whatever values it is told are known, and nothing else.
struct HidesKnown;

impl servo_agent_plugin_sdk::Redactor for HidesKnown {
    fn id(&self) -> &str {
        "hides-known"
    }

    fn redact(&self, text: &str, known: &[String]) -> servo_agent_plugin_sdk::Redaction {
        let count = known.iter().map(|value| text.matches(value).count()).sum();
        let text = known.iter().fold(text.to_owned(), |text, value| {
            text.replace(value, "[redacted]")
        });
        servo_agent_plugin_sdk::Redaction::new(text, count)
    }
}

/// The summarizer's own key can come out of the keychain for this very request. It is
/// a secret from then on, in what is sent and in what comes back.
#[tokio::test]
async fn a_key_resolved_for_the_request_is_scrubbed_from_it() {
    const KEY: &str = "opaque-value-1234567890";
    let boundary = RedactionBoundary::new(Some(Arc::new(HidesKnown)), None);
    let mut provider = Scripted::new([says(&format!("it is {KEY}"), FinishReason::STOP)]);
    Arc::get_mut(&mut provider).unwrap().key = Some((KEY, boundary.clone()));

    let reply = ask_summarizer(
        &summarizer(&provider, ReasoningProfile::default()),
        &boundary,
        &Meter::alone(Arc::new(Log::default())),
        SummarizerRequest::new("compaction", "shorten this", format!("KEY={KEY}")),
    )
    .await
    .expect("an answer");

    assert_eq!(provider.asked()[0].messages[0].text(), "KEY=[redacted]");
    assert_eq!(reply.text, "it is [redacted]");
}

#[tokio::test]
async fn a_failure_worth_retrying_is_retried_and_one_that_is_not_ends_it() {
    let provider = Scripted::new([unavailable(), says("short", FinishReason::STOP)]);
    let (reply, logged) = ask(&provider, "long").await;
    assert_eq!(reply.unwrap().text, "short");
    assert_eq!(provider.asked().len(), 2);
    assert_eq!(logged.len(), 1, "only the answer is recorded: {logged:?}");

    let provider = Scripted::new([Attempt::Refused(Error::Invalid("bad sk-secret".to_owned()))]);
    let (reply, logged) = ask(&provider, "long").await;
    let error = reply.expect_err("a permanent refusal").to_string();
    assert!(error.contains("bad [redacted]"), "{error}");
    assert!(logged.is_empty(), "{logged:?}");
}

/// Half an answer is not an answer, so a stream that stops without saying why is
/// tried again like any other broken stream.
#[tokio::test]
async fn a_reply_that_breaks_off_is_retried() {
    let provider = Scripted::new([
        Attempt::Says(vec![text("half")]),
        says("whole", FinishReason::STOP),
    ]);

    let (reply, _) = ask(&provider, "long").await;

    assert_eq!(reply.unwrap().text, "whole");
}

#[tokio::test]
async fn a_reply_that_ended_early_says_so_and_still_counts() {
    for (reason, end) in [
        (FinishReason::LENGTH, ReplyEnd::Truncated),
        (FinishReason::REFUSAL, ReplyEnd::Refused),
        ("content_filter", ReplyEnd::Refused),
        (FinishReason::ERROR, ReplyEnd::Interrupted),
    ] {
        let provider = Scripted::new([says("as far as it got", reason)]);

        let (reply, logged) = ask(&provider, "long").await;

        assert_eq!(reply.unwrap().end, end, "{reason}");
        assert_eq!(logged.len(), 1, "{reason}");
    }
}

#[tokio::test]
async fn giving_up_on_the_answer_stops_the_request_and_records_an_estimate() {
    let provider = Scripted::new([Attempt::Never]);
    let log = Arc::new(Log::default());
    let asked = tokio::time::timeout(
        Duration::from_millis(50),
        ask_summarizer(
            &summarizer(&provider, ReasoningProfile::default()),
            &RedactionBoundary::default(),
            &Meter::alone(log.clone()),
            SummarizerRequest::new("compaction", "shorten this", "long"),
        ),
    )
    .await;

    assert!(asked.is_err(), "it was still waiting");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !provider.cancelled.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the request was cancelled");
    let logged = log.0.lock().unwrap();
    let [EventPayload::ModelUnfinished { purpose, usage, .. }] = &logged[..] else {
        panic!("one record: {logged:?}");
    };
    assert_eq!(purpose.as_deref(), Some("compaction"));
    assert_eq!(usage.output_tokens, 0);
}

/// The handle a command holds asks whoever the session published, and says so
/// when the host has no such model. What the answer used counts for the session.
#[tokio::test]
async fn a_session_handle_asks_the_summarizer_its_session_published() {
    let provider = Scripted::new([says("short", FinishReason::STOP)]);
    let shared = crate::child::SharedContext::default();
    let log = Arc::new(Log::default());
    let place = crate::child::Place::default();
    let used = || place.tree.used(&"sess_1".into());
    let handle = crate::child::CurrentSession::handle(
        crate::child::Hosting::new("sess_1".into(), 0, std::env::temp_dir())
            .with_context(shared.clone())
            .with_place(place.clone()),
        Arc::new(NoChildren),
        Emitter::new(log.clone()),
        crate::child::Children::new(),
    );
    let request = SummarizerRequest::new("compaction", "shorten this", "long");

    let refused = handle.ask_summarizer(request.clone()).await;
    assert!(
        refused.unwrap_err().to_string().contains("no summarizer"),
        "nothing was published"
    );
    assert_eq!(used().requests, 0);

    shared.set_summarizer(Some(summarizer(&provider, ReasoningProfile::default())));
    let reply = handle.ask_summarizer(request).await.expect("an answer");
    assert_eq!(reply.text, "short");
    assert_eq!((used().requests, used().tokens), (1, 150));
    assert!(
        log.0
            .lock()
            .unwrap()
            .iter()
            .any(|payload| matches!(payload, EventPayload::ModelSideRequest { .. }))
    );
}

struct NoChildren;

#[async_trait]
impl crate::child::ChildHost for NoChildren {
    async fn build(
        self: Arc<Self>,
        _: crate::child::ChildRequest<'_>,
    ) -> Result<crate::session::Session> {
        Err(Error::Other("no children".to_owned()))
    }
}

/// What a summarizer that cannot be reached says with `backups`. The one named
/// `unpriced` has no known price under a cost limit.
async fn ask_with(
    backups: Vec<(&'static str, Result<Arc<Scripted>>, ReasoningProfile)>,
) -> (Result<SummarizerReply>, Vec<EventPayload>) {
    let log = Arc::new(Log::default());
    let summarizer = Summarizer {
        providers: Arc::new(Host {
            backups,
            provider: Scripted::new((0..6).map(|_| unavailable())),
            profile: ReasoningProfile::default(),
        }),
        retry: RetryPolicy::immediate(),
        aside: AsideSeed::default(),
    };
    let free = || Pricing::per_mtok(0.0, 0.0).expect("a price");
    let priced = ["small"].map(|model| ("test", model)).into_iter();
    let priced = priced.chain(["tiny", "down", "up", "locked"].map(|model| ("other", model)));
    let prices = priced.fold(PriceTable::new(), |prices, (provider, model)| {
        prices.with_model(provider, model, free())
    });
    let meter = Meter::limited(log.clone(), SpendCap::new(None, None, Some(1)), prices);
    let reply = ask_summarizer(
        &summarizer,
        &RedactionBoundary::new(Some(Arc::new(Hides)), None),
        &meter,
        SummarizerRequest::new("compaction", "shorten this", "something long"),
    )
    .await;
    let logged = log.0.lock().unwrap().clone();
    (reply, logged)
}

#[tokio::test]
async fn a_backup_answers_for_a_summarizer_that_is_down() {
    let profile = ReasoningProfile::default;
    let unused = || Ok(Scripted::new([]));
    let tiny = ReasoningProfile {
        context_window: Some(2),
        ..profile()
    };
    let (reply, logged) = ask_with(vec![
        ("tiny", unused(), tiny),
        ("unpriced", unused(), profile()),
        (
            "down",
            Ok(Scripted::new([unavailable(), unavailable()])),
            profile(),
        ),
        (
            "up",
            Ok(Scripted::new([says("short", FinishReason::STOP)])),
            profile(),
        ),
    ])
    .await;

    assert_eq!(reply.expect("the last one answers").text, "short");
    let [
        EventPayload::ModelSideRequest {
            provider, model, ..
        },
    ] = &logged[..]
    else {
        panic!("one record: {logged:?}");
    };
    assert_eq!((provider.as_str(), model.as_str()), ("other", "up"));
}

#[tokio::test]
async fn a_summarizer_and_its_backups_that_all_fail_are_named() {
    let locked = Err(Error::Invalid("no key, not even sk-secret".to_owned()));
    let (reply, logged) = ask_with(vec![
        (
            "unpriced",
            Ok(Scripted::new([])),
            ReasoningProfile::default(),
        ),
        ("locked", locked, ReasoningProfile::default()),
    ])
    .await;

    assert_eq!(
        reply.expect_err("nothing answers").to_string(),
        "Connect: connection refused. No backup model worked: other/unpriced: a cost limit is \
         set, and its price is not known; other/locked: no key, not even [redacted]"
    );
    assert!(logged.is_empty(), "{logged:?}");
}
