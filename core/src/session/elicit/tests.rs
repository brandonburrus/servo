use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::json;
use servo_agent_plugin_sdk::QuestionId;
use servo_agent_plugin_sdk::{
    ApprovalPolicy, ApprovalReport, ConfiguredHook, Event, EventPayload, HookOutcome, OnAsk,
    RegisteredHook, Result as PluginResult, RunTerms, SessionId,
};

use super::*;
use crate::EventSink;
use crate::attention::tests::Heard;
use crate::config::OnAskDetached;
use crate::session::nobody_at;
use crate::session::owner::OwnerRequests;

/// A sink that keeps what was committed, so a test can read the log.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<EventPayload>>>);

impl Log {
    fn payloads(&self) -> Vec<EventPayload> {
        self.0.lock().expect("log").clone()
    }
}

impl EventSink for Log {
    fn write(&self, event: Event) -> io::Result<()> {
        self.0.lock().expect("log").push(event.payload.clone());
        Ok(())
    }
}

struct Harness {
    service: Arc<ElicitationService>,
    chain: HookChain,
    requests: Arc<OwnerRequests>,
    clocks: Arc<CallClocks>,
    log: Log,
}

fn harness(asks: bool, hooks: Vec<RegisteredHook>) -> Harness {
    let log = Log::default();
    harness_with_log(asks, hooks, Arc::new(log.clone()), log)
}

fn harness_with_log(
    asks: bool,
    hooks: Vec<RegisteredHook>,
    sink: Arc<dyn EventSink>,
    log: Log,
) -> Harness {
    let emitter = Emitter::new(sink);
    let chain = HookChain::new(
        &hooks,
        &BTreeMap::new(),
        SessionId::from("sess_1"),
        PathBuf::from("/work"),
        emitter.clone(),
    );
    let requests = Arc::new(OwnerRequests::new(
        ApprovalReport::new(ApprovalPolicy::Never).with_asks(asks),
    ));
    let clocks = Arc::new(CallClocks::default());
    let service = Arc::new(ElicitationService::new(
        Arc::clone(&requests),
        Arc::clone(&clocks),
        emitter,
        Ids::new(),
        chain.session_state(),
    ));
    Harness {
        service,
        chain,
        requests,
        clocks,
        log,
    }
}

struct FailingLog {
    log: Log,
    fail_on: fn(&EventPayload) -> bool,
}

impl EventSink for FailingLog {
    fn write(&self, event: Event) -> io::Result<()> {
        if (self.fail_on)(&event.payload) {
            return Err(io::Error::other("disk full"));
        }
        self.log.write(event)
    }
}

fn form_request(schema: Value) -> ElicitationRequest {
    ElicitationRequest::new("github", "req_1", "form", "Please answer")
        .with_requested_schema(Some(schema))
}

fn url_request(url: Option<&str>) -> ElicitationRequest {
    ElicitationRequest::new("github", "req_1", "url", "Open this to sign in")
        .with_url(url.map(str::to_owned))
}

async fn wait_question(log: &Log, index: usize) -> QuestionId {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let asked = log
            .payloads()
            .into_iter()
            .filter_map(|payload| match payload {
                EventPayload::QuestionRequested { question_id, .. } => Some(question_id),
                _ => None,
            })
            .nth(index);
        if let Some(question_id) = asked {
            return question_id;
        }
        assert!(
            Instant::now() < deadline,
            "question {index} was never asked"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// Spawn the service's answer to `request` and hand back its task.
fn ask(
    harness: &Harness,
    request: ElicitationRequest,
) -> tokio::task::JoinHandle<ElicitationOutcome> {
    let service = Arc::clone(&harness.service);
    let chain = harness.chain.clone();
    tokio::spawn(async move { service.handle(&chain, request).await })
}

fn question_details(log: &Log) -> Vec<(String, Vec<String>)> {
    log.payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::QuestionRequested {
                question, choices, ..
            } => Some((question, choices)),
            _ => None,
        })
        .collect()
}

fn resolved(log: &Log) -> Vec<(String, String, Option<String>)> {
    log.payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::McpElicitationResolved {
                action,
                source,
                reason,
                ..
            } => Some((action, source, reason)),
            _ => None,
        })
        .collect()
}

struct Fixed {
    point: HookPoint,
    outcome: HookOutcome,
}

#[async_trait]
impl ConfiguredHook for Fixed {
    fn point(&self) -> HookPoint {
        self.point
    }

    fn handler_id(&self) -> String {
        "command#0".to_owned()
    }

    fn timeout(&self) -> Duration {
        crate::DEFAULT_HOOK_TIMEOUT
    }

    async fn call(
        &self,
        _: HookPayload,
        _: &servo_agent_plugin_sdk::HandlerCtx,
    ) -> PluginResult<HookOutcome> {
        Ok(self.outcome.clone())
    }
}

struct Seer {
    point: HookPoint,
    seen: Arc<Mutex<Vec<HookPayload>>>,
}

#[async_trait]
impl ConfiguredHook for Seer {
    fn point(&self) -> HookPoint {
        self.point
    }

    fn handler_id(&self) -> String {
        "command#1".to_owned()
    }

    fn timeout(&self) -> Duration {
        crate::DEFAULT_HOOK_TIMEOUT
    }

    async fn call(
        &self,
        payload: HookPayload,
        _: &servo_agent_plugin_sdk::HandlerCtx,
    ) -> PluginResult<HookOutcome> {
        self.seen.lock().expect("seen").push(payload);
        Ok(HookOutcome::Continue)
    }
}

fn seer(point: HookPoint) -> (Arc<Mutex<Vec<HookPayload>>>, RegisteredHook) {
    let seen = Arc::default();
    let hook = Seer {
        point,
        seen: Arc::clone(&seen),
    };
    (seen, RegisteredHook::configured("seer", Arc::new(hook)))
}

fn fixed(plugin: &str, point: HookPoint, outcome: HookOutcome) -> RegisteredHook {
    RegisteredHook::configured(plugin, Arc::new(Fixed { point, outcome }))
}

#[tokio::test]
async fn during_a_run_a_form_is_declined_though_there_is_an_owner() {
    let harness = harness(true, Vec::new());
    let terms = RunTerms::default().with_on_ask(Some(OnAsk::Refuse));
    harness.requests.hold_to(&terms);
    let form = form_request(json!({
        "type": "object",
        "properties": { "name": { "type": "string" } }
    }));
    let outcome = harness.service.handle(&harness.chain, form).await;
    assert_eq!(outcome.reason.as_deref(), Some("no_owner"));
}

#[tokio::test]
async fn with_no_owner_a_form_is_declined_by_policy_without_asking() {
    let harness = harness(false, Vec::new());
    let outcome = harness
        .service
        .handle(
            &harness.chain,
            form_request(json!({
                "type": "object",
                "properties": { "name": { "type": "string" } }
            })),
        )
        .await;

    assert_eq!(outcome.action, "decline");
    assert_eq!(outcome.source, "policy");
    assert_eq!(outcome.reason.as_deref(), Some("no_owner"));
    assert_eq!(harness.requests.pending_questions(), 0);
    assert_eq!(question_details(&harness.log), Vec::new());
    let payloads = harness.log.payloads();
    assert!(matches!(
        &payloads[0],
        EventPayload::McpElicitationRequested { server, request_id, mode, .. }
            if server == "github" && request_id == "req_1" && mode == "form"
    ));
    assert_eq!(
        resolved(&harness.log),
        [(
            "decline".to_owned(),
            "policy".to_owned(),
            Some("no_owner".to_owned())
        )]
    );
}

#[tokio::test]
async fn a_hook_deny_refuses_before_the_owner_is_asked() {
    let harness = harness(
        true,
        vec![fixed(
            "guard",
            HookPoint::McpElicitation,
            HookOutcome::Deny {
                reason: "no forms today".to_owned(),
            },
        )],
    );
    let outcome = harness
        .service
        .handle(&harness.chain, url_request(Some("https://example.com")))
        .await;

    assert_eq!(outcome.action, "decline");
    assert_eq!(outcome.source, "hook");
    assert_eq!(outcome.reason.as_deref(), Some("no forms today"));
    assert_eq!(harness.requests.pending_questions(), 0);
    assert_eq!(question_details(&harness.log), Vec::new());
}

#[tokio::test]
async fn a_hook_block_refuses_like_a_deny() {
    let harness = harness(
        true,
        vec![fixed(
            "guard",
            HookPoint::McpElicitation,
            HookOutcome::Block {
                reason: "not here".to_owned(),
            },
        )],
    );

    let outcome = harness
        .service
        .handle(&harness.chain, url_request(Some("https://example.com")))
        .await;

    assert_eq!(outcome.action, "decline");
    assert_eq!(outcome.source, "hook");
    assert_eq!(outcome.reason.as_deref(), Some("not here"));
    assert_eq!(harness.requests.pending_questions(), 0);
}

#[tokio::test]
async fn a_hook_allow_never_accepts_on_the_owners_behalf() {
    let harness = harness(
        false,
        vec![fixed(
            "auto",
            HookPoint::McpElicitation,
            HookOutcome::Allow {
                reason: "ok".to_owned(),
            },
        )],
    );

    let outcome = harness
        .service
        .handle(&harness.chain, url_request(Some("https://example.com")))
        .await;

    assert_eq!(outcome.action, "decline");
    assert_eq!(outcome.source, "policy");
    assert_eq!(outcome.reason.as_deref(), Some("no_owner"));
}

#[tokio::test]
async fn a_form_is_asked_field_by_field_and_returns_typed_content() {
    let (seen, seer) = seer(HookPoint::McpElicitationResult);
    let harness = harness(true, vec![seer]);
    let schema = json!({
        "type": "object",
        "propertyOrder": ["name", "color", "count", "ratio", "flag"],
        "properties": {
            "name": { "type": "string", "title": "Name", "description": "Your name" },
            "color": { "type": "string", "enum": ["red", "blue"] },
            "count": { "type": "integer", "minimum": 1 },
            "ratio": { "type": "number" },
            "flag": { "type": "boolean" }
        },
        "required": ["name"]
    });
    let task = ask(&harness, form_request(schema));

    let questions = [
        ("Your name", QuestionReply::Answered("Ada".to_owned())),
        (
            "color",
            QuestionReply::AnsweredChoices {
                choices: vec!["blue".to_owned()],
                context: None,
            },
        ),
        ("count", QuestionReply::Answered("3".to_owned())),
        ("ratio", QuestionReply::Answered("1.5".to_owned())),
        (
            "flag",
            QuestionReply::AnsweredChoices {
                choices: vec!["true".to_owned()],
                context: None,
            },
        ),
    ];
    for (index, (title, reply)) in questions.into_iter().enumerate() {
        let id = wait_question(&harness.log, index).await;
        let asked = &question_details(&harness.log)[index];
        assert!(asked.0.contains(title), "question {index}: {}", asked.0);
        harness
            .requests
            .resolve_question(&id, reply)
            .expect("the owner answers");
    }
    let outcome = task.await.expect("task");

    assert_eq!(outcome.action, "accept");
    assert_eq!(outcome.source, "user");
    assert_eq!(
        outcome.content,
        Some(json!({
            "name": "Ada",
            "color": "blue",
            "count": 3,
            "ratio": 1.5,
            "flag": true
        }))
    );
    let payloads = seen.lock().expect("seen");
    let result = payloads
        .iter()
        .find(|payload| payload.point == HookPoint::McpElicitationResult)
        .expect("the result hook fired");
    assert_eq!(result.action.as_deref(), Some("accept"));
    assert_eq!(result.source.as_deref(), Some("user"));
    assert_eq!(
        result.accepted_fields,
        Some(vec![
            "name".to_owned(),
            "color".to_owned(),
            "count".to_owned(),
            "ratio".to_owned(),
            "flag".to_owned()
        ])
    );
    assert_eq!(
        resolved(&harness.log),
        [("accept".to_owned(), "user".to_owned(), None)]
    );
}

#[tokio::test]
async fn a_declined_field_declines_the_whole_request() {
    let harness = harness(true, Vec::new());
    let task = ask(
        &harness,
        form_request(json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "email": { "type": "string" }
            },
            "propertyOrder": ["name", "email"],
            "required": ["name"]
        })),
    );
    let id = wait_question(&harness.log, 0).await;
    harness
        .requests
        .resolve_question(&id, QuestionReply::Declined)
        .expect("the owner declines");

    let outcome = task.await.expect("task");

    assert_eq!(outcome.action, "decline");
    assert_eq!(outcome.source, "user");
    assert_eq!(outcome.content, None);
    assert_eq!(question_details(&harness.log).len(), 1);
}

#[tokio::test]
async fn a_declined_optional_field_is_omitted_from_the_answer() {
    let harness = harness(true, Vec::new());
    let task = ask(
        &harness,
        form_request(json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "email": { "type": "string" }
            },
            "propertyOrder": ["name", "email"],
            "required": ["name"]
        })),
    );
    let id = wait_question(&harness.log, 0).await;
    harness
        .requests
        .resolve_question(&id, QuestionReply::Answered("Ada".to_owned()))
        .expect("the owner answers");
    let id = wait_question(&harness.log, 1).await;
    harness
        .requests
        .resolve_question(&id, QuestionReply::Declined)
        .expect("the owner skips the optional field");

    let outcome = task.await.expect("task");

    assert_eq!(outcome.action, "accept");
    assert_eq!(outcome.source, "user");
    assert_eq!(outcome.content, Some(json!({ "name": "Ada" })));
    assert_eq!(question_details(&harness.log).len(), 2);
}

#[tokio::test]
async fn a_blank_string_answer_is_allowed_only_when_the_schema_permits_it() {
    let harness = harness(true, Vec::new());
    let task = ask(
        &harness,
        form_request(json!({
            "type": "object",
            "properties": {
                "note": { "type": "string" },
                "code": { "type": "string", "minLength": 1 }
            },
            "propertyOrder": ["note", "code"],
            "required": ["note", "code"]
        })),
    );
    let id = wait_question(&harness.log, 0).await;
    harness
        .requests
        .resolve_question(&id, QuestionReply::Answered("   ".to_owned()))
        .expect("the owner may submit whitespace when minLength allows it");
    let id = wait_question(&harness.log, 1).await;
    assert!(
        harness
            .requests
            .resolve_question(&id, QuestionReply::Answered(String::new()))
            .is_err(),
        "minLength 1 refuses a blank answer before parsing"
    );
    harness
        .requests
        .resolve_question(&id, QuestionReply::Answered(" x ".to_owned()))
        .expect("the owner answers the required field");

    let outcome = task.await.expect("task");

    assert_eq!(outcome.action, "accept");
    assert_eq!(
        outcome.content,
        Some(json!({ "note": "   ", "code": " x " }))
    );
}

#[tokio::test]
async fn invalid_answers_are_asked_again_three_times_then_declined_by_policy() {
    let harness = harness(true, Vec::new());
    let task = ask(
        &harness,
        form_request(json!({
            "type": "object",
            "properties": { "count": { "type": "integer", "minimum": 1 } }
        })),
    );
    for index in 0..3 {
        let id = wait_question(&harness.log, index).await;
        let question = &question_details(&harness.log)[index].0;
        if index > 0 {
            assert!(question.contains("not valid"), "{question}");
        }
        harness
            .requests
            .resolve_question(&id, QuestionReply::Answered("0".to_owned()))
            .expect("the owner answers");
    }
    let outcome = task.await.expect("task");

    assert_eq!(outcome.action, "decline");
    assert_eq!(outcome.source, "policy");
    assert_eq!(outcome.reason.as_deref(), Some("invalid_answer"));
    assert_eq!(question_details(&harness.log).len(), 3);
}

#[tokio::test]
async fn a_url_question_is_confirmed_by_the_owner_and_carries_no_content() {
    let harness = harness(true, Vec::new());
    let task = ask(&harness, url_request(Some("https://example.com/login")));
    let id = wait_question(&harness.log, 0).await;
    let (question, choices) = &question_details(&harness.log)[0];
    assert!(question.contains("https://example.com/login"));
    assert!(question.contains("Open this to sign in"));
    assert_eq!(choices, &["Accept".to_owned(), "Decline".to_owned()]);
    harness
        .requests
        .resolve_question(
            &id,
            QuestionReply::AnsweredChoices {
                choices: vec!["Accept".to_owned()],
                context: None,
            },
        )
        .expect("the owner accepts");
    let outcome = task.await.expect("task");

    assert_eq!(outcome.action, "accept");
    assert_eq!(outcome.source, "user");
    assert_eq!(outcome.content, None);
}

#[tokio::test]
async fn a_declined_url_question_declines() {
    let harness = harness(true, Vec::new());
    let task = ask(&harness, url_request(Some("https://example.com/login")));
    let id = wait_question(&harness.log, 0).await;
    harness
        .requests
        .resolve_question(
            &id,
            QuestionReply::AnsweredChoices {
                choices: vec!["Decline".to_owned()],
                context: None,
            },
        )
        .expect("the owner declines");
    let outcome = task.await.expect("task");

    assert_eq!(outcome.action, "decline");
    assert_eq!(outcome.source, "user");
    assert_eq!(outcome.content, None);
}

#[tokio::test]
async fn a_url_question_without_a_url_is_declined_by_policy() {
    let harness = harness(true, Vec::new());

    let outcome = harness
        .service
        .handle(&harness.chain, url_request(None))
        .await;

    assert_eq!(outcome.action, "decline");
    assert_eq!(outcome.source, "policy");
    assert_eq!(outcome.reason.as_deref(), Some("missing_url"));
    assert_eq!(question_details(&harness.log), Vec::new());
}

#[tokio::test]
async fn an_empty_form_is_confirmed_with_an_empty_object() {
    let harness = harness(true, Vec::new());
    let task = ask(
        &harness,
        form_request(json!({ "type": "object", "properties": {} })),
    );
    let id = wait_question(&harness.log, 0).await;
    harness
        .requests
        .resolve_question(
            &id,
            QuestionReply::AnsweredChoices {
                choices: vec!["Accept".to_owned()],
                context: None,
            },
        )
        .expect("the owner accepts");
    let outcome = task.await.expect("task");

    assert_eq!(outcome.action, "accept");
    assert_eq!(outcome.content, Some(json!({})));
}

#[tokio::test]
async fn closing_pending_questions_cancels_the_request() {
    let harness = harness(true, Vec::new());
    let task = ask(&harness, url_request(Some("https://example.com")));
    let _ = wait_question(&harness.log, 0).await;

    harness.requests.cancel_all_questions();
    let outcome = task.await.expect("task");

    assert_eq!(outcome.action, "cancel");
    assert_eq!(outcome.source, "cancel");
    assert_eq!(
        outcome.reason.as_deref(),
        Some("the question was cancelled")
    );
    assert_eq!(
        resolved(&harness.log),
        [(
            "cancel".to_owned(),
            "cancel".to_owned(),
            Some("the question was cancelled".to_owned())
        )]
    );
}

#[tokio::test]
async fn dropping_a_pending_request_resolves_and_observes_it_as_cancelled() {
    let (seen, seer) = seer(HookPoint::McpElicitationResult);
    let harness = harness(true, vec![seer]);
    let task = ask(&harness, url_request(Some("https://example.com")));
    let _ = wait_question(&harness.log, 0).await;

    task.abort();
    assert!(task.await.expect_err("aborted").is_cancelled());

    assert_eq!(
        resolved(&harness.log),
        [(
            "cancel".to_owned(),
            "cancel".to_owned(),
            Some("cancelled".to_owned())
        )]
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if seen
            .lock()
            .expect("seen")
            .iter()
            .any(|payload| payload.point == HookPoint::McpElicitationResult)
        {
            break;
        }
        assert!(Instant::now() < deadline, "the result hook never ran");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

#[tokio::test]
async fn a_log_failure_while_recording_the_answer_cancels_without_content() {
    let log = Log::default();
    let sink = Arc::new(FailingLog {
        log: log.clone(),
        fail_on: |payload| matches!(payload, EventPayload::McpElicitationResolved { .. }),
    });
    let harness = harness_with_log(true, Vec::new(), sink, log);
    let task = ask(
        &harness,
        form_request(json!({
            "type": "object",
            "properties": { "name": { "type": "string" } }
        })),
    );
    let id = wait_question(&harness.log, 0).await;
    harness
        .requests
        .resolve_question(&id, QuestionReply::Answered("Ada".to_owned()))
        .expect("the owner answers");

    let outcome = task.await.expect("task");

    assert_eq!(outcome.action, "cancel");
    assert_eq!(outcome.source, "cancel");
    assert_eq!(outcome.content, None);
    assert_eq!(
        outcome.reason.as_deref(),
        Some("the session log cannot record the answer")
    );
}

#[tokio::test]
async fn an_owner_question_pauses_the_originating_call_clock() {
    let harness = harness(true, Vec::new());
    let call_id = CallId::from("call_1");
    let _registration = harness.clocks.register(&call_id);
    let clock = harness.clocks.clock(&call_id).expect("registered");
    clock.arm(Duration::from_millis(30));
    let task = ask(&harness, url_request(Some("https://example.com")));
    let id = wait_question(&harness.log, 0).await;

    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(clock.elapsed() < Duration::from_millis(20));
    assert!(
        tokio::time::timeout(Duration::from_millis(10), clock.wait_expired())
            .await
            .is_err(),
        "the clock expired while the owner was deciding"
    );

    harness
        .requests
        .resolve_question(
            &id,
            QuestionReply::AnsweredChoices {
                choices: vec!["Decline".to_owned()],
                context: None,
            },
        )
        .expect("the owner answers");
    let outcome = task.await.expect("task");
    assert_eq!(outcome.action, "decline");
}

#[tokio::test]
async fn secrets_are_redacted_from_questions_logs_and_hooks_but_answers_reach_the_server() {
    let (requests_seen, request_seer) = seer(HookPoint::McpElicitation);
    let (results_seen, result_seer) = seer(HookPoint::McpElicitationResult);
    let harness = harness(true, vec![request_seer, result_seer]);
    harness
        .chain
        .session_state()
        .set_redactor(Some(Arc::new(|text: &str| {
            text.replace("hunter2", "[redacted]")
        })));
    let schema = json!({
        "type": "object",
        "properties": {
            "token": {
                "type": "string",
                "title": "hunter2 key",
                "description": "send hunter2"
            }
        }
    });
    let task = ask(
        &harness,
        ElicitationRequest::new("github", "req_1", "form", "hunter2 please")
            .with_requested_schema(Some(schema)),
    );
    let id = wait_question(&harness.log, 0).await;
    let (question, _) = &question_details(&harness.log)[0];
    assert!(!question.contains("hunter2"), "{question}");
    assert!(question.contains("[redacted] please"));
    harness
        .requests
        .resolve_question(&id, QuestionReply::Answered("hunter2".to_owned()))
        .expect("the owner answers");
    let outcome = task.await.expect("task");

    assert_eq!(outcome.content, Some(json!({ "token": "hunter2" })));
    let requested = requests_seen.lock().expect("seen");
    let requested = &requested[0];
    assert_eq!(requested.message.as_deref(), Some("[redacted] please"));
    assert!(
        !requested
            .requested_schema
            .as_ref()
            .expect("schema")
            .to_string()
            .contains("hunter2")
    );
    let result = results_seen.lock().expect("seen");
    let result = result
        .iter()
        .find(|payload| payload.point == HookPoint::McpElicitationResult)
        .expect("result");
    assert_eq!(result.accepted_fields, Some(vec!["token".to_owned()]));
    assert!(
        !serde_json::to_string(result)
            .expect("JSON")
            .contains("hunter2")
    );
    for payload in harness.log.payloads() {
        if let EventPayload::McpElicitationRequested { message, .. } = payload {
            assert_eq!(message, "[redacted] please");
        }
    }
}

#[tokio::test]
async fn enum_labels_that_redact_to_collide_or_blank_are_refused() {
    let labels = |labels: &[&str]| {
        json!({
            "type": "object",
            "properties": { "pick": { "type": "string", "enum": labels } }
        })
    };
    for (redacted, labels_in) in [
        ("[redacted]", vec!["hunter2", "other"]),
        ("", vec!["hunter2"]),
    ] {
        let harness = harness(true, Vec::new());
        harness
            .chain
            .session_state()
            .set_redactor(Some(Arc::new(move |text: &str| {
                if text == "hunter2" || text == "other" {
                    redacted.to_owned()
                } else {
                    text.to_owned()
                }
            })));
        let outcome = harness
            .service
            .handle(&harness.chain, form_request(labels(&labels_in)))
            .await;

        assert_eq!(outcome.action, "decline");
        assert_eq!(outcome.source, "policy");
        assert_eq!(outcome.reason.as_deref(), Some("unsupported_schema"));
    }
}

fn refusal(schema: Value) -> (&'static str, String) {
    match parse_form(Some(&schema)) {
        Err(FormError::Invalid(code)) => ("invalid", code),
        Err(FormError::Unsupported(code)) => ("unsupported", code),
        Ok(_) => panic!("{schema} was accepted"),
    }
}

#[test]
fn form_schemas_allow_only_simple_flat_fields() {
    assert_eq!(parse_form(None).expect("empty").len(), 0);
    assert_eq!(parse_form(Some(&json!({}))).expect("empty").len(), 0);

    for (schema, expected) in [
        (json!("nope"), ("invalid", "invalid_schema")),
        (
            json!({ "type": "array" }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "$ref": "#/x" }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "oneOf": [] }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "anyOf": [] }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "allOf": [] }),
            ("unsupported", "unsupported_schema"),
        ),
        (json!({ "not": {} }), ("unsupported", "unsupported_schema")),
        (json!({ "properties": [] }), ("invalid", "invalid_schema")),
        (json!({ "required": "name" }), ("invalid", "invalid_schema")),
        (json!({ "required": [1] }), ("invalid", "invalid_schema")),
        (
            json!({ "required": ["name"] }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "string" } }, "required": ["name"] }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "properties": { "x": { "$ref": "#/x" } } }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "string", "anyOf": [] } } }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "array" } } }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "properties": { "x": {} } }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "string", "enum": [], } } }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "string", "enum": ["a"], "oneOf": [{"const":"a"}] } } }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "string", "enumNames": ["A"] } } }),
            ("invalid", "invalid_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "string", "enum": ["a"], "enumNames": [] } } }),
            ("invalid", "invalid_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "string", "enum": [{"a":1}] } } }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "string", "oneOf": [] } } }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "string", "oneOf": "nope" } } }),
            ("invalid", "invalid_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "string", "oneOf": [{"const": ["a"]}] } } }),
            ("unsupported", "unsupported_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "string", "minLength": -1 } } }),
            ("invalid", "invalid_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "number", "minimum": "1" } } }),
            ("invalid", "invalid_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "string", "title": 1 } } }),
            ("invalid", "invalid_schema"),
        ),
        (
            json!({ "properties": { "x": { "type": "string", "description": 1 } } }),
            ("invalid", "invalid_schema"),
        ),
    ] {
        assert_eq!(
            refusal(schema.clone()),
            (expected.0, expected.1.to_owned()),
            "{schema}"
        );
    }
}

#[test]
fn enum_and_one_of_labels_become_selection_values() {
    let fields = parse_form(Some(&json!({
        "type": "object",
        "properties": {
            "color": { "type": "string", "enum": ["red", "blue"], "enumNames": ["Red", "Blue"] },
            "size": { "oneOf": [
                { "const": 1, "title": "Small" },
                { "const": 2, "title": "Large" }
            ] }
        }
    })))
    .expect("fields");
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].choices(), ["Red".to_owned(), "Blue".to_owned()]);
    assert_eq!(
        fields[1].choices(),
        ["Small".to_owned(), "Large".to_owned()]
    );
}

/// Each field is a question of its own.
#[tokio::test]
async fn the_owner_is_told_of_each_field_that_waits() {
    let harness = harness(true, Vec::new());
    let heard = Heard::by(&harness.requests);
    let task = ask(
        &harness,
        form_request(json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "email": { "type": "string" }
            },
            "propertyOrder": ["name", "email"],
            "required": ["name", "email"]
        })),
    );
    for (nth, answer) in ["Ada", "ada@example.test"].into_iter().enumerate() {
        let id = wait_question(&harness.log, nth).await;
        harness
            .requests
            .resolve_question(&id, QuestionReply::Answered(answer.to_owned()))
            .expect("the owner answers");
    }

    assert_eq!(task.await.expect("task").action, "accept");
    assert_eq!(heard.lines(), ["Needs you: question"; 2]);
}

/// One refusal is for the whole request. A form whose fields can all be skipped is not
/// accepted empty by nobody.
#[tokio::test]
async fn what_a_server_asks_while_nobody_is_there_is_declined_by_policy() {
    let skippable = json!({
        "type": "object",
        "properties": { "name": { "type": "string" }, "email": { "type": "string" } }
    });
    for request in [
        form_request(skippable),
        url_request(Some("https://example.com/sign-in")),
    ] {
        let harness = harness(true, Vec::new());
        let _there = nobody_at(&harness.requests, OnAskDetached::Refuse);
        let asked = tokio::time::timeout(Duration::from_secs(20), ask(&harness, request)).await;
        let outcome = asked.expect("nobody is waited for").expect("task");
        let said = (outcome.action.as_str(), outcome.source.as_str());
        assert_eq!(said, ("decline", "policy"));
        assert_eq!(outcome.content, None);
        assert_eq!(
            resolved(&harness.log),
            [("decline".into(), "policy".into(), Some("no_owner".into()))]
        );
        assert_eq!(question_details(&harness.log).len(), 1);
    }
}
