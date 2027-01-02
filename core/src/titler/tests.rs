use servo_agent_plugin_sdk::{ReasoningDelta, TextDelta};
use std::sync::Mutex;

use async_trait::async_trait;
use futures::stream::{self, BoxStream};
use servo_agent_plugin_sdk::{
    CancellationToken, Error, FinishReason, ModelDelta, Provider, Result, Usage, WireRequest,
};

use super::*;
use crate::config::ReasoningProfile;
use crate::plugins::RedactionBoundary;
use crate::session::{ModelChoice, ResolvedProvider};

/// A provider that answers with what it was given, once, and keeps what it
/// was asked.
struct Scripted {
    reply: Mutex<Option<Vec<Result<ModelDelta>>>>,
    asked: Mutex<Vec<ModelRequest>>,
    never: bool,
}

impl Scripted {
    fn saying(text: &str) -> std::sync::Arc<Self> {
        Self::with(vec![
            Ok(ModelDelta::Text(TextDelta::new(text.to_owned()))),
            Ok(finish()),
        ])
    }

    fn with(deltas: Vec<Result<ModelDelta>>) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            reply: Mutex::new(Some(deltas)),
            asked: Mutex::new(Vec::new()),
            never: false,
        })
    }

    fn silent() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            reply: Mutex::new(None),
            asked: Mutex::new(Vec::new()),
            never: true,
        })
    }

    fn asked(&self) -> Vec<ModelRequest> {
        self.asked.lock().expect("the record").clone()
    }
}

fn meter() -> Meter {
    Meter::alone(std::sync::Arc::new(crate::events::DiscardEvents))
}

fn finish() -> ModelDelta {
    ModelDelta::Finish {
        finish_reason: FinishReason::new(FinishReason::STOP),
        usage: Usage::default(),
    }
}

#[async_trait]
impl Provider for Scripted {
    fn id(&self) -> &str {
        "test"
    }

    fn encode(&self, request: &ModelRequest) -> Result<WireRequest> {
        self.asked.lock().expect("the record").push(request.clone());
        Ok(WireRequest::new(Vec::new()))
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        if self.never {
            return Ok(Box::pin(stream::pending()));
        }
        let deltas = self
            .reply
            .lock()
            .expect("the record")
            .take()
            .expect("one request");
        Ok(Box::pin(stream::iter(deltas)))
    }
}

/// A host whose summarizer is `provider`, or has none.
struct Host(
    Option<std::sync::Arc<dyn Provider>>,
    servo_agent_plugin_sdk::Dialect,
    Option<u64>,
);

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Host")
    }
}

impl std::fmt::Debug for Scripted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Scripted")
    }
}

impl Providers for Host {
    fn resolve(&self, _spec: &str) -> Result<ResolvedProvider> {
        Err(Error::Invalid("no default here".to_owned()))
    }

    fn resolve_summarizer(&self) -> Result<ResolvedProvider> {
        match &self.0 {
            Some(provider) => Ok((
                std::sync::Arc::clone(provider),
                ModelChoice {
                    provider: "test".to_owned(),
                    model: "small".to_owned(),
                    api: "test".to_owned(),
                },
                ReasoningProfile {
                    dialect: self.1,
                    max_output_tokens: self.2,
                    ..ReasoningProfile::default()
                },
            )),
            None => Err(Error::Invalid("no summarizer".to_owned())),
        }
    }
}

fn host(provider: &std::sync::Arc<Scripted>) -> Host {
    Host(
        Some(std::sync::Arc::clone(provider) as std::sync::Arc<dyn Provider>),
        servo_agent_plugin_sdk::Dialect::default(),
        None,
    )
}

/// The e2e mock tells a title request from a turn by this opening, which it
/// cannot import: a change here has to change it there, or a scenario's
/// scripted replies start going to titles.
#[test]
fn the_instructions_open_the_way_the_e2e_mock_looks_for() {
    assert!(SYSTEM_PROMPT.starts_with("You write short titles for conversations"));
}

#[tokio::test]
async fn the_summarizer_is_asked_for_a_title_with_no_tools() {
    let provider = Scripted::saying("Parser rewrite");

    let title = generate(
        &host(&provider),
        &RedactionBoundary::default(),
        &meter(),
        "please rewrite the parser to be lazy",
    )
    .await
    .expect("a title");

    assert_eq!(title, "Parser rewrite");
    let asked = provider.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].system_prompt, SYSTEM_PROMPT);
    assert!(asked[0].tools.is_empty());
    assert!(asked[0].reasoning_effort.is_none());
    let Message::User { content, .. } = &asked[0].messages[0] else {
        panic!("the request is a user message");
    };
    assert!(
        format!("{content:?}").contains("please rewrite the parser to be lazy"),
        "{content:?}"
    );
}

/// The summarizer's endpoint may want `developer` where the default is
/// `system`, so the title request speaks the role its model declared. Nothing
/// else of the dialect rides along: a title has no reasoning to echo, no knob,
/// and no tool to make strict.
#[tokio::test]
async fn the_title_request_uses_the_summarizers_system_role_and_nothing_else_of_its_dialect() {
    use servo_agent_plugin_sdk::{Dialect, ReasoningEcho, SystemRole};
    let provider = Scripted::saying("A title");
    let host = Host(
        Some(std::sync::Arc::clone(&provider) as std::sync::Arc<dyn Provider>),
        Dialect::default()
            .with_system_role(SystemRole::Developer)
            .with_reasoning_echo(ReasoningEcho::ReasoningDetails)
            .with_strict_tools(true),
        None,
    );

    generate(&host, &RedactionBoundary::default(), &meter(), "hello")
        .await
        .expect("a title");

    let asked = provider.asked();
    assert_eq!(
        asked[0].dialect,
        Dialect::default().with_system_role(SystemRole::Developer)
    );
}

/// An API that requires an output limit refuses one above the model's own.
#[tokio::test]
async fn the_title_request_carries_the_summarizers_output_limit() {
    let provider = Scripted::saying("A title");
    let mut host = host(&provider);
    host.2 = Some(4_096);
    generate(&host, &RedactionBoundary::default(), &meter(), "hello")
        .await
        .expect("a title");
    assert_eq!(provider.asked()[0].max_output_tokens, Some(4_096));
}

#[tokio::test]
async fn the_default_summarizer_is_asked_in_the_default_dialect() {
    let provider = Scripted::saying("A title");
    generate(
        &host(&provider),
        &RedactionBoundary::default(),
        &meter(),
        "hello",
    )
    .await
    .expect("a title");
    assert!(provider.asked()[0].dialect.is_default());
}

#[tokio::test]
async fn a_long_first_request_is_cut_before_it_is_sent() {
    let provider = Scripted::saying("A title");
    let long = "x".repeat(PROMPT_CHARS * 3);

    generate(
        &host(&provider),
        &RedactionBoundary::default(),
        &meter(),
        &long,
    )
    .await
    .expect("a title");

    let asked = provider.asked();
    let Message::User { content, .. } = &asked[0].messages[0] else {
        panic!("the request is a user message");
    };
    assert!(format!("{content:?}").len() < PROMPT_CHARS * 2, "cut");
}

#[test]
fn a_reply_is_tidied_into_a_title() {
    assert_eq!(tidy("\"Fix the build\"").as_deref(), Some("Fix the build"));
    assert_eq!(tidy("  Fix the build.  ").as_deref(), Some("Fix the build"));
    assert_eq!(
        tidy("\n\nFix the build\nbecause it is red").as_deref(),
        Some("Fix the build"),
        "the first line is the title"
    );
    assert_eq!(tidy("“Fix the build”。").as_deref(), Some("Fix the build"));
    assert_eq!(tidy("`Fix the build`").as_deref(), Some("Fix the build"));
    assert_eq!(tidy(""), None);
    assert_eq!(
        tidy("  \n \" \" "),
        None,
        "quotes around nothing are nothing"
    );
}

#[test]
fn a_title_longer_than_a_listing_shows_is_cut() {
    let long = "word ".repeat(40);
    let title = tidy(&long).expect("a title");
    assert_eq!(title.chars().count(), crate::title::TITLE_CHARS);
    assert!(title.ends_with('…'), "{title}");
}

#[tokio::test]
async fn a_reply_with_nothing_in_it_is_not_a_title() {
    let provider = Scripted::saying("   ");
    let error = generate(
        &host(&provider),
        &RedactionBoundary::default(),
        &meter(),
        "hello",
    )
    .await
    .unwrap_err();
    assert_eq!(error, "the summarizer did not give a title");
}

#[tokio::test]
async fn a_stream_that_breaks_is_an_error() {
    let provider = Scripted::with(vec![
        Ok(ModelDelta::Text(TextDelta::new("Half a ti"))),
        Err(Error::Other("the connection dropped".to_owned())),
    ]);
    let error = generate(
        &host(&provider),
        &RedactionBoundary::default(),
        &meter(),
        "hello",
    )
    .await
    .unwrap_err();
    assert!(error.contains("the connection dropped"), "{error}");
}

#[tokio::test]
async fn a_host_with_no_summarizer_gives_no_title() {
    let error = generate(
        &Host(None, servo_agent_plugin_sdk::Dialect::default(), None),
        &RedactionBoundary::default(),
        &meter(),
        "hello",
    )
    .await
    .unwrap_err();
    assert!(error.contains("no summarizer"), "{error}");
}

#[tokio::test]
async fn a_summarizer_that_never_answers_is_given_up_on() {
    let provider = Scripted::silent();
    let error = generate_within(
        &host(&provider),
        &RedactionBoundary::default(),
        &meter(),
        "hello",
        Duration::from_millis(50),
    )
    .await
    .unwrap_err();
    assert_eq!(error, "the summarizer did not answer in time");
}

/// A title is prose, so a `response_format` the summarizer's endpoint adds
/// to every request is turned off with a `null`.
#[tokio::test]
async fn the_title_request_asks_for_no_response_format() {
    let provider = Scripted::saying("A title");
    generate(
        &host(&provider),
        &RedactionBoundary::default(),
        &meter(),
        "hello",
    )
    .await
    .expect("a title");
    let asked = provider.asked();
    assert_eq!(
        asked[0].params.get("response_format"),
        Some(&serde_json::Value::Null)
    );
}

#[tokio::test]
async fn a_refusal_is_not_a_title() {
    let provider = Scripted::with(vec![
        Ok(ModelDelta::Text(TextDelta::new("I can't help with that."))),
        Ok(ModelDelta::Finish {
            finish_reason: FinishReason::new(FinishReason::REFUSAL),
            usage: Usage::default(),
        }),
    ]);
    let error = generate(
        &host(&provider),
        &RedactionBoundary::default(),
        &meter(),
        "hello",
    )
    .await
    .unwrap_err();
    assert_eq!(error, "the summarizer declined to give a title");
}

/// A refusal the endpoint's filter cut ends `content_filter`, and what text
/// came before the cut is not a title either.
#[tokio::test]
async fn an_answer_the_content_filter_cut_is_not_a_title() {
    let provider = Scripted::with(vec![
        Ok(ModelDelta::Text(TextDelta::new("I can't help with"))),
        Ok(ModelDelta::Finish {
            finish_reason: FinishReason::new("content_filter"),
            usage: Usage::default(),
        }),
    ]);
    let error = generate(
        &host(&provider),
        &RedactionBoundary::default(),
        &meter(),
        "hello",
    )
    .await
    .unwrap_err();
    assert_eq!(error, "the summarizer declined to give a title");
}

/// Only those two endings are refused: a title cut at the token limit is
/// still a title.
#[tokio::test]
async fn an_answer_cut_at_the_token_limit_is_still_a_title() {
    let provider = Scripted::with(vec![
        Ok(ModelDelta::Text(TextDelta::new("Fix the parser"))),
        Ok(ModelDelta::Finish {
            finish_reason: FinishReason::new(FinishReason::LENGTH),
            usage: Usage::default(),
        }),
    ]);
    assert_eq!(
        generate(
            &host(&provider),
            &RedactionBoundary::default(),
            &meter(),
            "hello"
        )
        .await
        .as_deref(),
        Ok("Fix the parser")
    );
}

#[tokio::test]
async fn reasoning_and_tool_calls_are_not_the_title() {
    let provider = Scripted::with(vec![
        Ok(ModelDelta::Reasoning(ReasoningDelta::new(
            "thinking about it",
        ))),
        Ok(ModelDelta::Text(TextDelta::new("The title"))),
        Ok(ModelDelta::ToolCall {
            index: 0,
            id: None,
            name: Some("bash".to_owned()),
            arguments: None,
            opaque: None,
        }),
        Ok(finish()),
    ]);
    assert_eq!(
        generate(
            &host(&provider),
            &RedactionBoundary::default(),
            &meter(),
            "hello"
        )
        .await
        .as_deref(),
        Ok("The title")
    );
}

struct Hides;

impl servo_agent_plugin_sdk::Redactor for Hides {
    fn id(&self) -> &str {
        "hides"
    }

    fn redact(&self, text: &str, _: &[String]) -> servo_agent_plugin_sdk::Redaction {
        servo_agent_plugin_sdk::Redaction::new(
            text.replace("made-up-key", "[redacted]"),
            text.matches("made-up-key").count(),
        )
    }
}

#[tokio::test]
async fn a_title_is_redacted_like_any_other_reply() {
    // Long enough that the title is cut to length.
    let provider = Scripted::saying(&format!("{} made-up-key", "x".repeat(52)));
    let redaction = RedactionBoundary::new(Some(std::sync::Arc::new(Hides)), None);

    let title = generate(&host(&provider), &redaction, &meter(), "hello")
        .await
        .expect("a title");

    assert!(!title.contains("made"), "{title}");
}

/// A key that was typed into the first message goes to no model and into no file.
#[tokio::test]
async fn what_it_was_asked_is_kept_without_secrets() {
    let provider = Scripted::saying("Rotate sk-secret");
    let session = tempfile::tempdir().expect("a folder");
    let meter = meter().keeping_in(Some(session.path()));
    let hides = std::sync::Arc::new(crate::side_request::tests::Hides);
    let redaction = RedactionBoundary::new(Some(hides), None);
    generate(&host(&provider), &redaction, &meter, "rotate sk-secret")
        .await
        .expect("a title");

    let sent = &provider.asked()[0].messages[0];
    assert!(!sent.text().contains("sk-secret"), "{sent:?}");
    let files = std::fs::read_dir(session.path().join("requests")).expect("the folder");
    let kept: Vec<String> = files
        .map(|file| std::fs::read_to_string(file.expect("a file").path()).expect("its text"))
        .collect();
    let [kept] = &kept[..] else {
        panic!("one file: {kept:?}");
    };
    assert!(!kept.contains("sk-secret"), "{kept}");
    assert!(kept.contains("rotate [redacted]") && kept.contains("Rotate [redacted]"));
}
