use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use opentelemetry::trace::{Event as OtelEvent, SpanKind, Status};
use opentelemetry::{KeyValue, Value};
use opentelemetry_sdk::error::{OTelSdkError, OTelSdkResult};
use servo_agent_plugin_sdk::{
    BlobRef, CallId, CommittedPayload, ErrorKind, Event, EventPayload, FinishReason, HookPoint,
    InvocationId, MsgId, ReqId, Sha256Hex, StoppedBy, ToolCall, TurnId, TurnReason, Usage,
};

use super::*;
use crate::{Emitter, EventSink};

#[derive(Clone, Debug, Default)]
struct Collector {
    spans: Arc<Mutex<Vec<SpanData>>>,
    attempts: Arc<AtomicUsize>,
    fail: bool,
    stall: bool,
    delay: Option<Duration>,
    fail_first: usize,
}

impl Collector {
    fn failing() -> Self {
        Self {
            fail: true,
            ..Self::default()
        }
    }

    fn failing_after(delay: Duration) -> Self {
        Self {
            fail: true,
            delay: Some(delay),
            ..Self::default()
        }
    }

    /// A collector that is down for the first `attempts` exports.
    fn down_for(attempts: usize) -> Self {
        Self {
            fail_first: attempts,
            ..Self::default()
        }
    }

    fn stalled() -> Self {
        Self {
            stall: true,
            ..Self::default()
        }
    }

    fn spans(&self) -> Vec<SpanData> {
        self.spans.lock().expect("no test poisons the lock").clone()
    }
}

impl SdkSpanExporter for Collector {
    fn export(&self, batch: Vec<SpanData>) -> impl Future<Output = OTelSdkResult> + Send {
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
        let spans = Arc::clone(&self.spans);
        let fail = self.fail || attempt < self.fail_first;
        let stall = self.stall;
        let delay = self.delay;
        async move {
            if stall {
                std::future::pending::<()>().await;
            }
            if let Some(delay) = delay {
                tokio::time::sleep(delay).await;
            }
            if fail {
                return Err(OTelSdkError::InternalFailure(
                    "collector unavailable".into(),
                ));
            }
            spans
                .lock()
                .expect("no test poisons the lock")
                .extend(batch);
            Ok(())
        }
    }

    fn shutdown_with_timeout(&self, _timeout: Duration) -> OTelSdkResult {
        Ok(())
    }
}

fn telemetry(collector: Collector, include_content: bool) -> Telemetry {
    Telemetry::with_exporter(collector, include_content)
}

fn sha() -> Sha256Hex {
    Sha256Hex::new("abc")
}

fn blob() -> BlobRef {
    BlobRef::new("sha256:abc")
}

fn session_created(id: &str) -> CommittedPayload {
    CommittedPayload::SessionCreated {
        system_prompt_layout: None,
        schema_version: 1,
        session_id: SessionId::from(id),
        parent_id: None,
        depth: 0,
        cwd: "/tmp/work".into(),
        model: "model-a".into(),
        provider: "provider-a".into(),
        api: "chat".into(),
        executor: "local".into(),
        servo_version: "1.2.3".into(),
        plugins: vec![],
        system_prompt_sha256: sha(),
        system_prompt_blob: blob(),
        reasoning_effort: None,
        forked_from: None,
        automation: None,
        purpose: None,
        handed_off_from: None,
        source: None,
        chat: false,
    }
}

fn model_request(req: &str) -> EventPayload {
    EventPayload::ModelRequest {
        shared_prompt: None,
        cache_ttl: None,
        cache_key: None,
        max_output_tokens: None,
        thinking_digest: None,
        turn_id: TurnId::from("turn-1"),
        req_id: ReqId::from(req),
        attempt: 1,
        provider: "provider-a".into(),
        api: "chat".into(),
        encoder_version: 2,
        model: "model-a".into(),
        message_ids: vec![MsgId::from("msg-1")],
        message_count: 0,
        message_ids_hash: 0,
        context_policy: None,
        context_edits: 0,
        messages_blob: None,
        tools_blob: None,
        params: serde_json::Map::new(),
        system_prompt_sha256: sha(),
        body_sha256: sha(),
        body_len: 12,
        reasoning_effort: None,
        cache_markers: false,
        dialect: Default::default(),
    }
}

fn model_response(req: &str, text: &str, reasoning: &str) -> EventPayload {
    EventPayload::ModelResponse {
        req_id: ReqId::from(req),
        msg_id: MsgId::from("msg-2"),
        blocks: {
            let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
            if let Some(reasoning) = Some(reasoning.to_owned())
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
                (vec![ToolCall::new(
                    CallId::from("call-1"),
                    "bash".into(),
                    "{\"command\":\"echo\"}".into(),
                )])
                .into_iter()
                .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
            );
            blocks
        },
        thought_ms: Some(25),
        finish_reason: FinishReason::new("tool_calls"),
        usage: Usage::new(7, 5, Some(3), None),
        latency_ms: 40,
        reply_blob: Some(blob()),
        reply_sha256: None,
        interrupted: false,
        reasoning_details: None,
        served: None,
        reasoning_field: None,
    }
}

fn tool_started(description: &str, command: &str) -> EventPayload {
    EventPayload::ToolStarted {
        call_id: CallId::from("call-1"),
        description: description.into(),
        command: command.into(),
        timeout_s: 30,
        shell: Some("zsh".into()),
        allowed: None,
    }
}

fn tool_finished(output: &str, exit_code: i32) -> EventPayload {
    EventPayload::ToolFinished {
        call_id: CallId::from("call-1"),
        shell_reset: false,
        shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
        cwd: Some("/tmp/work".into()),
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(120, output)
            .with_exit_code(Some(exit_code))
            .with_signal(None)
            .with_timed_out(false)
            .with_interrupted(false)
            .with_output_path(None)
            .with_output_bytes(15)
            .with_output_lines(2)
            .with_binary(false),
        parts: Vec::new(),
        annotations: Vec::new(),
    }
}

fn command_invoked(argv: &str) -> EventPayload {
    EventPayload::CommandInvoked {
        call_id: Some(CallId::from("call-1")),
        invocation_id: InvocationId::from("inv-1"),
        name: "plugin".into(),
        argv: vec!["plugin".into(), argv.into()],
    }
}

fn command_finished(exit_code: i32) -> EventPayload {
    EventPayload::CommandFinished {
        invocation_id: InvocationId::from("inv-1"),
        exit_code,
        duration_ms: 80,
    }
}

fn attr(span: &SpanData, key: &str) -> Option<String> {
    span.attributes.iter().find_map(|kv| {
        if kv.key.as_str() != key {
            return None;
        }
        match &kv.value {
            Value::String(value) => Some(value.as_str().to_owned()),
            other => Some(other.to_string()),
        }
    })
}

fn attr_event(event: &OtelEvent, key: &str) -> Option<String> {
    event.attributes.iter().find_map(|kv| {
        if kv.key.as_str() != key {
            return None;
        }
        match &kv.value {
            Value::String(value) => Some(value.as_str().to_owned()),
            other => Some(other.to_string()),
        }
    })
}

fn find<'a>(spans: &'a [SpanData], name: &str) -> &'a SpanData {
    spans
        .iter()
        .find(|span| span.name == name)
        .unwrap_or_else(|| {
            panic!(
                "missing span {name} in {:?}",
                spans.iter().map(|s| &s.name).collect::<Vec<_>>()
            )
        })
}

#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<Event>>,
}

impl Recorder {
    fn events(&self) -> Vec<Event> {
        self.events
            .lock()
            .expect("no test poisons the lock")
            .clone()
    }

    fn warnings(&self) -> Vec<(String, String)> {
        self.events()
            .into_iter()
            .filter_map(|event| match event.payload {
                EventPayload::Warning { code, message, .. } => Some((code, message)),
                _ => None,
            })
            .collect()
    }
}

impl EventSink for Recorder {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.events
            .lock()
            .expect("no test poisons the lock")
            .push(event);
        Ok(())
    }
}

fn observe_full_session(trace: &mut SessionTrace, suffix: &str) {
    trace.observe(&EventPayload::from(session_created("sess-1")));
    trace.observe(&EventPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: MsgId::from("msg-0"),
        content: vec![servo_agent_plugin_sdk::ContentPart::Text {
            text: format!("USER_{suffix}"),
        }],
        steered: false,
        queue_id: None,
    });
    trace.observe(&EventPayload::DeveloperMessage {
        prompt_changes: Vec::new(),
        msg_id: MsgId::from("msg-dev"),
        content: format!("DEVELOPER_{suffix}"),
        trigger: None,
        steered: false,
        quiet: false,
    });
    trace.observe(&EventPayload::TurnStarted {
        turn_id: TurnId::from("turn-1"),
    });
    trace.observe(&model_request("req-1"));
    trace.observe(&model_response(
        "req-1",
        &format!("ASSISTANT_{suffix}"),
        &format!("REASONING_{suffix}"),
    ));
    let mut hook = trace.start_hook(HookPoint::ToolBefore, "guard");
    hook.finish(
        Status::error("deny"),
        vec![KeyValue::new("hook.outcome", "deny")],
    );
    trace.observe(&tool_started(
        &format!("DESC_{suffix}"),
        &format!("COMMAND_{suffix}"),
    ));
    let mut tool_hook = trace.start_hook(HookPoint::ModelRequest, "guard");
    tool_hook.finish(Status::Ok, vec![KeyValue::new("hook.outcome", "continue")]);
    trace.observe(&command_invoked(&format!("ARGV_{suffix}")));
    trace.observe(&command_finished(0));
    trace.observe(&tool_finished(&format!("OUTPUT_{suffix}"), 0));
    trace.observe(&EventPayload::Warning {
        code: "warn".into(),
        message: format!("WARNING_{suffix}"),
        hint: Some("try again".into()),
    });
    trace.observe(&EventPayload::PluginError {
        plugin: "guard".into(),
        point: HookPoint::ToolBefore,
        message: format!("PLUGIN_ERROR_{suffix}"),
    });
    trace.observe(&EventPayload::TurnFinished {
        turn_id: TurnId::from("turn-1"),
        reason: TurnReason::Completed,
        stopped_by: Some(StoppedBy::new("guard".into(), format!("STOP_{suffix}"))),
    });
    trace.finish("completed", false);
}

fn with_effort(mut payload: EventPayload, effort: &str) -> EventPayload {
    let effort = servo_agent_plugin_sdk::ReasoningEffort::parse(effort).unwrap();
    match &mut payload {
        EventPayload::SessionCreated {
            reasoning_effort, ..
        }
        | EventPayload::SessionResumed {
            reasoning_effort, ..
        }
        | EventPayload::ModelRequest {
            reasoning_effort, ..
        }
        | EventPayload::ReasoningChanged { reasoning_effort } => {
            *reasoning_effort = Some(effort);
        }
        _ => panic!("not an event with reasoning effort"),
    }
    payload
}

#[tokio::test]
async fn a_reload_that_withdraws_the_effort_is_traced_as_a_reasoning_change() {
    let collector = Collector::default();
    let session_telemetry = telemetry(collector.clone(), false);
    let trace = session_telemetry.session(SessionId::from("sess-reload"));
    {
        let mut trace = trace.lock().unwrap();
        trace.observe(&EventPayload::from(session_created("sess-reload")));
        trace.observe(&EventPayload::SessionReloaded {
            system_prompt_layout: None,
            system_prompt_sha256: sha(),
            system_prompt_blob: blob(),
            plugins: Vec::new(),
            api: None,
            executor: None,
            reasoning_effort_cleared: true,
        });
        trace.finish("completed", false);
    }
    session_telemetry.flush().await;
    let spans = collector.spans();
    let session = find(&spans, "servo.session");
    let change = session
        .events
        .iter()
        .find(|event| event.name == "reasoning.changed")
        .expect("the withdrawal is traced");
    assert_eq!(attr_event(change, "servo.reasoning_effort"), None);
}

#[tokio::test]
async fn reasoning_effort_is_recorded_on_session_chat_and_change_events() {
    let collector = Collector::default();
    let session_telemetry = telemetry(collector.clone(), false);
    let trace = session_telemetry.session(SessionId::from("sess-effort"));
    {
        let mut trace = trace.lock().unwrap();
        trace.observe(&with_effort(
            EventPayload::from(session_created("sess-effort")),
            "high",
        ));
        trace.observe(&EventPayload::DeveloperMessage {
            prompt_changes: Vec::new(),
            msg_id: "msg_dev".into(),
            content: "DEVELOPER_VISIBLE CONFIG_SECRET_VALUE".into(),
            trigger: None,
            steered: false,
            quiet: false,
        });
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&with_effort(model_request("req-1"), "low"));
        trace.observe(&EventPayload::Warning {
            code: "warn".into(),
            message: "noise".into(),
            hint: Some("try again".into()),
        });
        trace.observe(&with_effort(
            EventPayload::ReasoningChanged {
                reasoning_effort: None,
            },
            "medium",
        ));
        trace.observe(&EventPayload::ReasoningChanged {
            reasoning_effort: None,
        });
        trace.observe(&EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        trace.finish("completed", false);
    }
    session_telemetry.flush().await;
    let spans = collector.spans();
    let session = find(&spans, "servo.session");
    assert_eq!(
        attr(session, "servo.reasoning_effort").as_deref(),
        Some("high")
    );
    let chat = find(&spans, "gen_ai.chat");
    assert_eq!(attr(chat, "servo.reasoning_effort").as_deref(), Some("low"));
    let changes: Vec<_> = session
        .events
        .iter()
        .filter(|event| event.name == "reasoning.changed")
        .collect();
    assert_eq!(changes.len(), 2);
    assert_eq!(
        attr_event(changes[0], "servo.reasoning_effort").as_deref(),
        Some("medium")
    );
    assert_eq!(attr_event(changes[1], "servo.reasoning_effort"), None);

    let collector = Collector::default();
    let resumed_telemetry = telemetry(collector.clone(), false);
    let trace = resumed_telemetry.session(SessionId::from("sess-resumed"));
    {
        let mut trace = trace.lock().unwrap();
        trace.observe(&with_effort(
            EventPayload::SessionResumed {
                system_prompt_layout: None,
                schema_version: servo_agent_plugin_sdk::EVENT_SCHEMA_VERSION,
                recovered_events: 2,
                dropped_bytes: 0,
                servo_version: "1.2.3".into(),
                system_prompt_sha256: sha(),
                system_prompt_blob: blob(),
                model: None,
                provider: None,
                reasoning_effort: None,
                executor: None,
            },
            "minimal",
        ));
        trace.finish("completed", false);
    }
    resumed_telemetry.flush().await;
    let spans = collector.spans();
    let session = find(&spans, "servo.session");
    assert_eq!(
        attr(session, "servo.reasoning_effort").as_deref(),
        Some("minimal")
    );
}

#[tokio::test]
async fn all_six_spans_correlate_by_event_ids() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().unwrap();
        observe_full_session(&mut trace, "X");
    }
    telemetry.flush().await;
    let spans = collector.spans();
    let names: Vec<&str> = spans.iter().map(|span| span.name.as_ref()).collect();
    assert_eq!(names.len(), 7);
    for required in [
        "servo.session",
        "servo.turn",
        "gen_ai.chat",
        "servo.tool.bash",
        "servo.command",
        "servo.hook",
    ] {
        assert!(names.contains(&required), "missing {required}");
    }
    assert_eq!(
        names.iter().filter(|name| **name == "servo.hook").count(),
        2
    );

    let session = find(&spans, "servo.session");
    assert_eq!(
        session.parent_span_id,
        opentelemetry::trace::SpanId::INVALID
    );
    assert_eq!(attr(session, "session.id").as_deref(), Some("sess-1"));
    assert_eq!(attr(session, "session.trigger").as_deref(), Some("created"));
    assert_eq!(attr(session, "session.end").as_deref(), Some("completed"));
    assert_eq!(session.status, Status::Ok);

    let turn = find(&spans, "servo.turn");
    assert_eq!(turn.parent_span_id, session.span_context.span_id());
    assert_eq!(attr(turn, "turn.index").as_deref(), Some("1"));
    assert_eq!(attr(turn, "turn.reason").as_deref(), Some("completed"));

    let chat = find(&spans, "gen_ai.chat");
    assert_eq!(chat.parent_span_id, turn.span_context.span_id());
    assert_eq!(chat.span_kind, SpanKind::Client);
    assert_eq!(attr(chat, "gen_ai.system").as_deref(), Some("provider-a"));
    assert_eq!(
        attr(chat, "gen_ai.request.model").as_deref(),
        Some("model-a")
    );
    assert_eq!(
        attr(chat, "gen_ai.usage.input_tokens").as_deref(),
        Some("7")
    );
    assert_eq!(
        attr(chat, "gen_ai.usage.output_tokens").as_deref(),
        Some("5")
    );
    assert_eq!(
        attr(chat, "gen_ai.usage.cached_tokens").as_deref(),
        Some("3")
    );
    assert_eq!(
        chat.attributes
            .iter()
            .find(|kv| kv.key.as_str() == "gen_ai.response.finish_reasons")
            .map(|kv| &kv.value),
        Some(&Value::Array(opentelemetry::Array::String(vec![
            opentelemetry::StringValue::from("tool_calls")
        ])))
    );
    assert_eq!(attr(chat, "request.id").as_deref(), Some("req-1"));

    let tool = find(&spans, "servo.tool.bash");
    assert_eq!(tool.parent_span_id, turn.span_context.span_id());
    assert_eq!(attr(tool, "tool.name").as_deref(), Some("bash"));
    assert_eq!(attr(tool, "tool.call.id").as_deref(), Some("call-1"));
    assert_eq!(attr(tool, "tool.exit_code").as_deref(), Some("0"));
    assert_eq!(tool.status, Status::Ok);

    let command = find(&spans, "servo.command");
    assert_eq!(command.parent_span_id, tool.span_context.span_id());
    assert_eq!(
        attr(command, "servo.command.name").as_deref(),
        Some("plugin")
    );
    assert_eq!(
        attr(command, "command.invocation.id").as_deref(),
        Some("inv-1")
    );
    assert_eq!(attr(command, "tool.call.id").as_deref(), Some("call-1"));

    // Hooks land under whichever span is deepest while they run: the
    // first after the model call has ended (the turn), the second inside
    // the active tool span.
    let hooks: Vec<&SpanData> = spans
        .iter()
        .filter(|span| span.name == "servo.hook")
        .collect();
    assert_eq!(hooks[0].parent_span_id, turn.span_context.span_id());
    assert_eq!(hooks[1].parent_span_id, tool.span_context.span_id());
    assert_eq!(hooks[0].status, Status::error("deny"));
    assert_eq!(attr(hooks[0], "hook.outcome").as_deref(), Some("deny"));
    assert_eq!(attr(hooks[1], "hook.outcome").as_deref(), Some("continue"));
    assert_eq!(hooks[1].status, Status::Ok);
}

#[tokio::test]
async fn default_export_omits_all_interaction_content() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().unwrap();
        observe_full_session(&mut trace, "SECRET");
    }
    telemetry.flush().await;
    let rendered = format!("{:?}", collector.spans());
    for sentinel in [
        "USER_SECRET",
        "DEVELOPER_SECRET",
        "ASSISTANT_SECRET",
        "REASONING_SECRET",
        "DESC_SECRET",
        "COMMAND_SECRET",
        "ARGV_SECRET",
        "OUTPUT_SECRET",
        "WARNING_SECRET",
        "PLUGIN_ERROR_SECRET",
        "STOP_SECRET",
    ] {
        assert!(!rendered.contains(sentinel), "leaked {sentinel}");
    }
}

#[tokio::test]
async fn include_content_exports_allowlisted_interaction_text() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), true);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().unwrap();
        observe_full_session(&mut trace, "VISIBLE");
    }
    telemetry.flush().await;
    let rendered = format!("{:?}", collector.spans());
    for sentinel in [
        "USER_VISIBLE",
        "DEVELOPER_VISIBLE",
        "ASSISTANT_VISIBLE",
        "REASONING_VISIBLE",
        "DESC_VISIBLE",
        "COMMAND_VISIBLE",
        "ARGV_VISIBLE",
        "OUTPUT_VISIBLE",
        "WARNING_VISIBLE",
        "PLUGIN_ERROR_VISIBLE",
        "STOP_VISIBLE",
    ] {
        assert!(rendered.contains(sentinel), "missing {sentinel}");
    }
}

/// The text a span recorded as user messages, in order.
fn user_words(span: &SpanData) -> Vec<String> {
    span.events
        .iter()
        .filter(|event| event.name == "user.message")
        .flat_map(|event| event.attributes.iter())
        .filter(|attribute| attribute.key.as_str() == "servo.content.user")
        .map(|attribute| attribute.value.to_string())
        .collect()
}

/// Words steered into a turn belong to that turn's span. Read as the opening
/// of the next one they would be reported against a turn that never saw them.
#[tokio::test]
async fn a_steered_message_is_recorded_on_the_turn_it_was_steered_into() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), true);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().unwrap();
        let user = |id: &str, text: &str, steered: bool| EventPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from(id),
            content: vec![servo_agent_plugin_sdk::ContentPart::Text { text: text.into() }],
            steered,
            queue_id: None,
        };
        let turn = |id: &str| TurnId::from(id);
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&user("msg-0", "FIRST_OPENING", false));
        trace.observe(&EventPayload::TurnStarted {
            turn_id: turn("turn-1"),
        });
        trace.observe(&user("msg-1", "STEERED_IN", true));
        trace.observe(&EventPayload::TurnFinished {
            turn_id: turn("turn-1"),
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        trace.observe(&user("msg-2", "SECOND_OPENING", false));
        trace.observe(&EventPayload::TurnStarted {
            turn_id: turn("turn-2"),
        });
        trace.observe(&EventPayload::TurnFinished {
            turn_id: turn("turn-2"),
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        trace.finish("completed", false);
    }
    telemetry.flush().await;

    let spans = collector.spans();
    let words_of = |id: &str| {
        let span = spans
            .iter()
            .find(|span| {
                span.name == "servo.turn"
                    && span.attributes.iter().any(|attribute| {
                        attribute.key.as_str() == "turn.id" && attribute.value.as_str() == id
                    })
            })
            .unwrap_or_else(|| panic!("a span for {id}"));
        user_words(span)
    };
    assert_eq!(words_of("turn-1"), ["FIRST_OPENING", "STEERED_IN"]);
    assert_eq!(words_of("turn-2"), ["SECOND_OPENING"]);
}

#[tokio::test]
async fn boundary_values_resolved_after_setup_are_redacted_from_telemetry() {
    let collector = Collector::default();
    let boundary = RedactionBoundary::new(None, None);
    let telemetry = telemetry(collector.clone(), true).with_redaction_boundary(&boundary);
    let session = telemetry.session(SessionId::from("sess-late"));
    boundary.add_seeds(["LATE_PROVIDER_KEY_123"]);
    {
        let mut trace = session.lock().unwrap();
        trace.observe(&session_created("sess-late").into());
        trace.observe(&EventPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from("msg-late"),
            content: vec![servo_agent_plugin_sdk::ContentPart::Text {
                text: "VISIBLE LATE_PROVIDER_KEY_123".into(),
            }],
            steered: false,
            queue_id: None,
        });
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-late"),
        });
        trace.observe(&EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-late"),
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        trace.finish("completed", true);
    }
    telemetry.flush().await;
    let rendered = format!("{:?}", collector.spans());
    assert!(rendered.contains("VISIBLE"), "{rendered}");
    assert!(rendered.contains("[redacted]"), "{rendered}");
    assert!(!rendered.contains("LATE_PROVIDER_KEY_123"), "{rendered}");
}

#[tokio::test]
async fn include_content_redacts_configured_secrets_and_endpoint_urls() {
    let endpoint_url = "https://alice:endpoint-url-password@gateway.test/v1?api-key=endpoint-query-secret#endpoint-fragment-secret";
    let mut headers = std::collections::BTreeMap::new();
    headers.insert("x-auth", "endpoint-header-secret");
    let extra_body = serde_json::json!({
        "wrapper": {"auth": {"token": "endpoint-body-secret"}}
    })
    .as_object()
    .expect("object")
    .clone();
    let endpoint = servo_agent_plugin_sdk::ProviderEndpoint::new("chat_completions")
        .with_base_url(Some(endpoint_url.to_owned()))
        .with_api_key(Some("sk-endpoint-api-key".to_owned()))
        .with_extra_body(extra_body)
        .with_headers(
            headers
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .collect(),
        );
    let endpoint_secrets = servo_agent_plugin_sdk::EndpointSecrets::from_endpoint(&endpoint);
    let collector = Collector::default();
    let telemetry =
        telemetry(collector.clone(), true).with_sensitive_values(endpoint_secrets.values());
    let secrets_text =
        format!("{endpoint_url} sk-endpoint-api-key endpoint-header-secret endpoint-body-secret");
    let session = telemetry.session(SessionId::from("sess-1"));
    let message = format!(
        "{secrets_text} Bearer BEARER_SECRET_123 https://bob:URL_PASSWORD@api.example.test/v1?token=QUERY_SECRET"
    );
    {
        let mut trace = session.lock().unwrap();
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&EventPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from("msg-0"),
            content: vec![servo_agent_plugin_sdk::ContentPart::Text {
                text: format!("USER_VISIBLE {message}"),
            }],
            steered: false,
            queue_id: None,
        });
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&model_request("req-1"));
        trace.observe(&model_response(
            "req-1",
            &format!("ASSISTANT_VISIBLE {message}"),
            &format!("REASONING_VISIBLE {message}"),
        ));
        let mut hook = trace.start_hook(HookPoint::ToolBefore, "guard");
        let reason = format!("HOOK_VISIBLE {message}");
        hook.finish_hook("deny", false, Some(&reason), true);
        trace.observe(&tool_started(
            &format!("DESC_VISIBLE {secrets_text}"),
            &format!("COMMAND_VISIBLE curl {endpoint_url}"),
        ));
        trace.observe(&tool_finished(&format!("OUTPUT_VISIBLE {message}"), 0));
        trace.observe(&command_invoked(&format!(
                "ARGV_VISIBLE {endpoint_url} sk-endpoint-api-key endpoint-header-secret endpoint-body-secret"
            )));
        trace.observe(&command_finished(0));
        trace.observe(&EventPayload::Warning {
            code: "warn".into(),
            message: format!("WARNING_VISIBLE {message}"),
            hint: Some("try again".into()),
        });
        trace.observe(&EventPayload::PluginError {
            plugin: "guard".into(),
            point: HookPoint::ToolBefore,
            message: format!("PLUGIN_ERROR_VISIBLE {message}"),
        });
        trace.observe(&model_request("req-2"));
        trace.observe(&EventPayload::ModelError {
            req_id: ReqId::from("req-2"),
            error_kind: ErrorKind::new(ErrorKind::STREAM),
            status: None,
            message: format!("ERROR_VISIBLE {message}"),
        });
        trace.observe(&EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: TurnReason::Error,
            stopped_by: Some(StoppedBy::new(
                "guard".into(),
                format!("STOP_VISIBLE {message}"),
            )),
        });
        trace.finish("failed", true);
    }
    telemetry.flush().await;
    let spans = collector.spans();
    let rendered = format!("{spans:?}");
    for visible in [
        "USER_VISIBLE",
        "ASSISTANT_VISIBLE",
        "REASONING_VISIBLE",
        "HOOK_VISIBLE",
        "DESC_VISIBLE",
        "COMMAND_VISIBLE",
        "OUTPUT_VISIBLE",
        "ARGV_VISIBLE",
        "WARNING_VISIBLE",
        "PLUGIN_ERROR_VISIBLE",
        "ERROR_VISIBLE",
        "STOP_VISIBLE",
    ] {
        assert!(rendered.contains(visible), "missing safe content {visible}");
    }
    for secret in [
        "endpoint-url-password",
        "endpoint-query-secret",
        "endpoint-fragment-secret",
        "endpoint-header-secret",
        "endpoint-body-secret",
        "sk-endpoint-api-key",
        "gateway.test",
        "URL_PASSWORD",
        "api.example.test",
        "QUERY_SECRET",
        "BEARER_SECRET_123",
    ] {
        assert!(!rendered.contains(secret), "leaked {secret}");
    }
    assert!(rendered.contains("[redacted]"));
    assert!(!rendered.contains("[redacted-url]"));
}

/// A quote, a backslash or a line break is written differently in JSON, so a value with one is
/// found before it is encoded or not at all.
#[tokio::test]
async fn content_of_several_parts_is_redacted_before_it_is_encoded() {
    let secret = "p\"q\\r5tuvwx\nsecond-line";
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), true).with_sensitive_values([secret]);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().unwrap();
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&model_request("req-1"));
        let arguments = serde_json::json!({"command": format!("VISIBLE '{secret}'")});
        let mut call = ToolCall::new(
            CallId::from("call-1"),
            "bash".to_owned(),
            arguments.to_string(),
        );
        let kept = serde_json::json!({"kept": "PROVIDER_DATA"});
        call.opaque = Some(servo_agent_plugin_sdk::ProviderOpaque::new(kept));
        let mut response = model_response("req-1", "", "");
        let EventPayload::ModelResponse { blocks, .. } = &mut response else {
            unreachable!("it is a reply");
        };
        *blocks = vec![servo_agent_plugin_sdk::AssistantBlock::ToolCall(call)];
        trace.observe(&response);
        trace.observe(&tool_started("run", "true"));
        trace.observe(&command_invoked(&format!("ARGV_VISIBLE {secret}")));
        trace.finish("completed", false);
    }
    telemetry.flush().await;
    let rendered = format!("{:?}", collector.spans());
    assert!(rendered.contains("ARGV_VISIBLE [redacted]"), "{rendered}");
    assert!(rendered.contains("VISIBLE '[redacted]'"), "{rendered}");
    for leaked in ["r5tuvwx", "second-line", "PROVIDER_DATA"] {
        assert!(!rendered.contains(leaked), "{leaked}: {rendered}");
    }
}

#[tokio::test]
async fn missing_tool_exit_code_is_exported_as_a_failure() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().unwrap();
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&tool_started("run", "echo hi"));
        trace.observe(&EventPayload::ToolFinished {
            call_id: CallId::from("call-1"),
            shell_reset: false,
            shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
            cwd: Some("/tmp/work".into()),
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(0, "spawn failed")
                .with_exit_code(None)
                .with_signal(None)
                .with_timed_out(false)
                .with_interrupted(false)
                .with_output_path(None)
                .with_output_bytes(12)
                .with_output_lines(1)
                .with_binary(false),
            parts: Vec::new(),
            annotations: Vec::new(),
        });
        trace.observe(&EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        trace.finish("completed", false);
    }
    telemetry.flush().await;
    let spans = collector.spans();
    let tool = find(&spans, "servo.tool.bash");
    assert_eq!(tool.status, Status::error("tool failed"));
    assert_eq!(attr(tool, "tool.exit_code"), None);
}

#[tokio::test]
async fn partial_response_after_model_error_keeps_error_metadata_and_text() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), true);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().unwrap();
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&model_request("req-1"));
        trace.observe(&EventPayload::ModelError {
            req_id: ReqId::from("req-1"),
            error_kind: ErrorKind::new(ErrorKind::STREAM),
            status: Some(502),
            message: "stream failed".into(),
        });
        trace.observe(&EventPayload::ModelResponse {
            req_id: ReqId::from("req-1"),
            msg_id: MsgId::from("msg-2"),
            blocks: {
                let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
                if let Some(reasoning) = None::<String>
                    && !reasoning.is_empty()
                {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                        reasoning, None,
                    ));
                }
                let text = "PARTIAL_VISIBLE".to_owned();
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
            finish_reason: FinishReason::new("error"),
            usage: Usage::new(7, 5, None, None),
            latency_ms: 40,
            reply_blob: Some(blob()),
            reply_sha256: None,
            interrupted: true,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        });
        trace.observe(&EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: TurnReason::Error,
            stopped_by: None,
        });
        trace.finish("failed", true);
    }
    telemetry.flush().await;
    let spans = collector.spans();
    let chats: Vec<&SpanData> = spans
        .iter()
        .filter(|span| span.name == "gen_ai.chat")
        .collect();
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0].status, Status::error("model request failed"));
    assert_eq!(attr(chats[0], "error.kind").as_deref(), Some("stream"));
    assert_eq!(attr(chats[0], "servo.outcome").as_deref(), Some("error"));
    assert_eq!(
        attr(chats[0], "servo.content.assistant").as_deref(),
        Some("PARTIAL_VISIBLE")
    );
    assert_eq!(attr(chats[0], "servo.interrupted").as_deref(), Some("true"));
}

#[tokio::test]
async fn model_error_without_partial_response_exports_at_turn_finish() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().unwrap();
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&model_request("req-1"));
        trace.observe(&EventPayload::ModelError {
            req_id: ReqId::from("req-1"),
            error_kind: ErrorKind::new(ErrorKind::HTTP_STATUS),
            status: Some(503),
            message: "unavailable".into(),
        });
        trace.observe(&EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: TurnReason::Error,
            stopped_by: None,
        });
        trace.finish("failed", true);
    }
    telemetry.flush().await;
    let spans = collector.spans();
    let chat = find(&spans, "gen_ai.chat");
    assert_eq!(chat.status, Status::error("model request failed"));
    assert_eq!(attr(chat, "error.kind").as_deref(), Some("http_status"));
    assert_eq!(
        attr(chat, "http.response.status_code").as_deref(),
        Some("503")
    );
}

#[tokio::test]
async fn model_retry_finishes_the_failed_attempt_span() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().unwrap();
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&model_request("req-1"));
        trace.observe(&EventPayload::ModelRetry {
            req_id: ReqId::from("req-1"),
            attempt: 1,
            max_attempts: None,
            error_kind: ErrorKind::new(ErrorKind::HTTP_STATUS),
            status: Some(503),
            retry_in_ms: 20,
            message: None,
        });
        trace.observe(&model_request("req-2"));
        trace.observe(&model_response("req-2", "done", "thought"));
        trace.observe(&EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        trace.finish("completed", false);
    }
    telemetry.flush().await;
    let spans = collector.spans();
    let chats: Vec<&SpanData> = spans
        .iter()
        .filter(|span| span.name == "gen_ai.chat")
        .collect();
    assert_eq!(chats.len(), 2);
    let failed = chats
        .iter()
        .find(|span| attr(span, "request.id").as_deref() == Some("req-1"))
        .unwrap();
    assert_eq!(failed.status, Status::error("model request failed"));
    assert_eq!(attr(failed, "error.kind").as_deref(), Some("http_status"));
    assert_eq!(
        attr(failed, "http.response.status_code").as_deref(),
        Some("503")
    );
    assert_eq!(attr(failed, "servo.outcome").as_deref(), Some("retry"));
    assert!(
        failed
            .events
            .iter()
            .any(|event| event.name == "model.retry"),
        "retry event is retained on the failed attempt"
    );
    let succeeded = chats
        .iter()
        .find(|span| attr(span, "request.id").as_deref() == Some("req-2"))
        .unwrap();
    assert_eq!(succeeded.status, Status::Ok);
}

#[tokio::test]
async fn unmatched_tool_result_during_turn_synthesizes_an_error_span() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().unwrap();
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&EventPayload::ToolFinished {
            call_id: CallId::from("call-missing"),
            shell_reset: false,
            shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
            cwd: None,
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(
                0,
                "cancelled before start",
            )
            .with_exit_code(None)
            .with_signal(None)
            .with_timed_out(false)
            .with_interrupted(true)
            .with_output_path(None)
            .with_output_bytes(21)
            .with_output_lines(1)
            .with_binary(false),
            parts: Vec::new(),
            annotations: Vec::new(),
        });
        trace.observe(&EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        trace.finish("completed", false);
    }
    telemetry.flush().await;
    let spans = collector.spans();
    let turn = find(&spans, "servo.turn");
    let tools: Vec<&SpanData> = spans
        .iter()
        .filter(|span| span.name == "servo.tool.bash")
        .collect();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].parent_span_id, turn.span_context.span_id());
    assert_eq!(
        attr(tools[0], "tool.call.id").as_deref(),
        Some("call-missing")
    );
    assert_eq!(tools[0].status, Status::error("tool failed"));
}

#[tokio::test]
async fn resume_repair_tool_result_stays_outside_the_new_trace() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().unwrap();
        trace.observe(&EventPayload::ToolFinished {
            call_id: CallId::from("call-repaired"),
            shell_reset: false,
            shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
            cwd: None,
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(0, "interrupted")
                .with_exit_code(None)
                .with_signal(None)
                .with_timed_out(false)
                .with_interrupted(true)
                .with_output_path(None)
                .with_output_bytes(11)
                .with_output_lines(1)
                .with_binary(false),
            parts: Vec::new(),
            annotations: Vec::new(),
        });
        trace.observe(&EventPayload::SessionResumed {
            system_prompt_layout: None,
            schema_version: servo_agent_plugin_sdk::EVENT_SCHEMA_VERSION,
            recovered_events: 2,
            dropped_bytes: 0,
            servo_version: "1.2.3".into(),
            system_prompt_sha256: sha(),
            system_prompt_blob: blob(),
            model: None,
            provider: None,
            reasoning_effort: None,
            executor: None,
        });
        trace.finish("completed", false);
    }
    telemetry.flush().await;
    let spans = collector.spans();
    assert!(
        spans.iter().all(|span| span.name != "servo.tool.bash"),
        "repair records must not create spans in the resumed session"
    );
    assert!(spans.iter().any(|span| span.name == "servo.session"));
}

#[tokio::test]
async fn command_span_outlives_its_turn_until_completion() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().unwrap();
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&EventPayload::CommandInvoked {
            call_id: None,
            invocation_id: InvocationId::from("inv-late"),
            name: "plugin".into(),
            argv: vec!["plugin".into(), "run".into()],
        });
        trace.observe(&EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        trace.observe(&EventPayload::CommandFinished {
            invocation_id: InvocationId::from("inv-late"),
            exit_code: 0,
            duration_ms: 80,
        });
        trace.finish("completed", false);
    }
    telemetry.flush().await;
    let spans = collector.spans();
    let command = find(&spans, "servo.command");
    assert_eq!(command.status, Status::Ok);
    assert_eq!(attr(command, "command.exit_code").as_deref(), Some("0"));
    assert_eq!(attr(command, "servo.duration_ms").as_deref(), Some("80"));
}

#[tokio::test]
async fn unfinished_command_drains_when_the_session_ends() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().unwrap();
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&EventPayload::CommandInvoked {
            call_id: None,
            invocation_id: InvocationId::from("inv-open"),
            name: "plugin".into(),
            argv: vec!["plugin".into()],
        });
        trace.observe(&EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        trace.finish("completed", false);
    }
    telemetry.flush().await;
    let spans = collector.spans();
    let command = find(&spans, "servo.command");
    assert_eq!(command.status, Status::error("command undrained"));
}

#[tokio::test]
async fn failed_export_warns_once_and_sessions_continue() {
    let collector = Collector::failing();
    let telemetry = telemetry(collector.clone(), false);
    let first = Arc::new(Recorder::default());
    let emitter = Emitter::new(first.clone());
    emitter.attach_telemetry(&telemetry, &SessionId::from("parent"));
    emitter.commit(session_created("parent"));
    emitter.commit(CommittedPayload::TurnStarted {
        turn_id: TurnId::from("turn-1"),
    });
    emitter.commit(CommittedPayload::TurnFinished {
        turn_id: TurnId::from("turn-1"),
        reason: TurnReason::Completed,
        stopped_by: None,
    });
    // Turn span is now queued; flushing exports it and fails.
    telemetry.flush().await;
    assert!(telemetry.has_failed());
    // The next ordinary commit delivers the one warning after the write.
    emitter.commit(CommittedPayload::ModelChanged {
        provider: "provider-a".into(),
        model: "model-b".into(),
        api: "chat".into(),
        reason: servo_agent_plugin_sdk::ModelChangeReason::Owner,
        from: None,
        error_kind: None,
    });
    let events = first.events();
    let warnings: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::Warning { code, message, .. } => Some((code.clone(), message.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        warnings,
        vec![(
            TELEMETRY_WARNING_CODE.to_owned(),
            TELEMETRY_WARNING_MESSAGE.to_owned()
        )]
    );
    assert!(
        emitter.failure().is_none(),
        "warning never fails the session"
    );
    assert_eq!(events.len(), 5);

    // A second session sharing the process exporter receives no repeat.
    let second = Arc::new(Recorder::default());
    let child = Emitter::new(second.clone());
    child.attach_telemetry(&telemetry, &SessionId::from("child"));
    child.commit(session_created("child"));
    child.commit(CommittedPayload::ModelChanged {
        provider: "provider-a".into(),
        model: "model-b".into(),
        api: "chat".into(),
        reason: servo_agent_plugin_sdk::ModelChangeReason::Owner,
        from: None,
        error_kind: None,
    });
    assert!(second.warnings().is_empty());
    assert!(child.failure().is_none());
    assert_eq!(collector.attempts.load(Ordering::SeqCst), 1);
    telemetry.shutdown(Duration::from_secs(1));
    assert_eq!(collector.attempts.load(Ordering::SeqCst), 1);
}

/// One finished turn, which ends a span, then a flush that exports it.
async fn traced_turn(telemetry: &Telemetry, emitter: &Emitter, turn: &str) {
    emitter.commit(CommittedPayload::TurnStarted {
        turn_id: TurnId::from(turn),
    });
    emitter.commit(CommittedPayload::TurnFinished {
        turn_id: TurnId::from(turn),
        reason: TurnReason::Completed,
        stopped_by: None,
    });
    telemetry.flush().await;
}

/// A collector that was down for a moment gets later spans: the failure costs
/// the spans finished while the exporter waits, not the rest of the process.
#[tokio::test]
async fn a_collector_that_comes_back_gets_spans_again() {
    let collector = Collector::down_for(1);
    let telemetry = telemetry(collector.clone(), false);
    let emitter = Emitter::new(Arc::new(Recorder::default()));
    emitter.attach_telemetry(&telemetry, &SessionId::from("sess-1"));
    emitter.commit(session_created("sess-1"));

    traced_turn(&telemetry, &emitter, "turn-1").await;
    traced_turn(&telemetry, &emitter, "turn-2").await;
    assert_eq!(collector.attempts.load(Ordering::SeqCst), 1, "no retry yet");

    tokio::time::sleep(Duration::from_millis(1_100)).await;
    traced_turn(&telemetry, &emitter, "turn-3").await;

    assert_eq!(collector.attempts.load(Ordering::SeqCst), 2);
    assert_eq!(collector.spans.lock().expect("spans").len(), 1);
    telemetry.shutdown(Duration::from_secs(1));
}

/// Each failure in a row waits twice as long, up to a minute, and a success
/// starts again from a second.
#[test]
fn an_export_pause_doubles_up_to_a_minute_and_resets_on_success() {
    let latch = Latch::default();
    let mut now = Instant::now();
    assert!(!latch.is_paused_at(now));
    for pause in [1, 2, 4, 8, 16, 32, 60, 60] {
        latch.fail_at(now);
        assert!(
            latch.is_paused_at(now + Duration::from_secs(pause - 1)),
            "{pause}"
        );
        now += Duration::from_secs(pause);
        assert!(!latch.is_paused_at(now), "{pause}");
    }
    latch.recover();
    latch.fail_at(now);
    assert!(!latch.is_paused_at(now + Duration::from_secs(1)));
}

#[tokio::test]
async fn session_end_flushes_and_delivers_failure_warning() {
    let collector = Collector::failing();
    let telemetry = telemetry(collector.clone(), false);
    let recorder = Arc::new(Recorder::default());
    let emitter = Emitter::new(recorder.clone());
    emitter.attach_telemetry(&telemetry, &SessionId::from("sess-1"));
    emitter.commit(session_created("sess-1"));
    emitter.end_telemetry("completed", false).await;
    let warnings = recorder.warnings();
    assert_eq!(
        warnings,
        vec![(
            TELEMETRY_WARNING_CODE.to_owned(),
            TELEMETRY_WARNING_MESSAGE.to_owned()
        )]
    );
    assert!(emitter.failure().is_none());
    telemetry.shutdown(Duration::from_secs(1));
}

#[tokio::test]
async fn a_slow_failing_export_still_warns_before_the_sink_is_released() {
    let collector = Collector::failing_after(Duration::from_millis(700));
    let telemetry = telemetry(collector, false);
    let recorder = Arc::new(Recorder::default());
    let emitter = Emitter::new(recorder.clone());
    emitter.attach_telemetry(&telemetry, &SessionId::from("sess-1"));
    emitter.commit(session_created("sess-1"));
    emitter.end_telemetry("completed", false).await;
    assert!(telemetry.has_failed());
    assert_eq!(
        recorder.warnings(),
        vec![(
            TELEMETRY_WARNING_CODE.to_owned(),
            TELEMETRY_WARNING_MESSAGE.to_owned()
        )],
        "an export slower than the old flush window must still reach a live sink"
    );
}

#[test]
fn shutdown_waits_for_a_slow_export_failure_before_the_warning_can_be_lost() {
    let collector = Collector::failing_after(Duration::from_millis(700));
    let telemetry = telemetry(collector, false);
    let trace = telemetry.session(SessionId::from("sess-1"));
    let mut trace = trace.lock().unwrap();
    trace.observe(&EventPayload::from(session_created("sess-1")));
    trace.finish("completed", false);
    drop(trace);
    telemetry.shutdown(Duration::from_secs(2));
    assert!(telemetry.has_failed());
    assert_eq!(
        telemetry.take_pending_warning(),
        Some(TELEMETRY_WARNING_MESSAGE),
        "process shutdown keeps the warning available for a visible fallback"
    );
}

#[tokio::test]
async fn a_session_without_a_visible_warning_path_does_not_claim_it() {
    let collector = Collector::failing();
    let telemetry = telemetry(collector, false);
    let silent = Arc::new(Recorder::default());
    let child = Emitter::new(silent.clone());
    child.attach_telemetry_with_warning(&telemetry, &SessionId::from("child"), false);
    child.commit(session_created("child"));
    child.end_telemetry("completed", false).await;
    assert!(telemetry.has_failed());
    assert!(
        silent.warnings().is_empty(),
        "a discard log cannot make the process warning visible"
    );

    let visible = Arc::new(Recorder::default());
    let parent = Emitter::new(visible.clone());
    parent.attach_telemetry(&telemetry, &SessionId::from("parent"));
    parent.commit(session_created("parent"));
    parent.end_telemetry("completed", false).await;
    assert_eq!(
        visible.warnings(),
        vec![(
            TELEMETRY_WARNING_CODE.to_owned(),
            TELEMETRY_WARNING_MESSAGE.to_owned()
        )],
        "the warning stays available for a session that can show it"
    );
}

#[test]
fn a_failed_export_is_warned_of_once() {
    let latch = Latch::default();
    latch.fail();
    latch.fail();
    assert!(latch.is_failed());
    assert!(latch.warning.take());
    latch.fail();
    assert!(!latch.warning.take());
}

#[tokio::test]
async fn flush_is_bounded_and_full_queue_never_blocks_observation() {
    let collector = Collector::stalled();
    let telemetry = telemetry(collector, false);
    let session = telemetry.session(SessionId::from("sess-1"));
    let started = Instant::now();
    {
        let mut trace = session.lock().unwrap();
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        for index in 0..1_100 {
            trace.observe(&EventPayload::CommandInvoked {
                call_id: None,
                invocation_id: InvocationId::from(format!("inv-{index}")),
                name: "plugin".into(),
                argv: vec![],
            });
            trace.observe(&EventPayload::CommandFinished {
                invocation_id: InvocationId::from(format!("inv-{index}")),
                exit_code: 0,
                duration_ms: 1,
            });
        }
    }
    assert!(started.elapsed() < Duration::from_secs(1));
    let flush_started = Instant::now();
    telemetry.flush().await;
    assert!(
        flush_started.elapsed() < SESSION_FLUSH_TIMEOUT + Duration::from_millis(500),
        "a stalled collector must not hold the close past the flush bound"
    );
}

#[test]
fn failed_exporter_config_never_puts_endpoint_in_error() {
    let config = OtlpConfig {
        endpoint: "http://127.0.0.1:1/TOKEN_SECRET".into(),
        protocol: OtlpProtocol::Grpc,
        include_content: true,
    };
    // Invalid gRPC path is rejected during validation, but even a direct
    // builder error must carry fixed text, never the endpoint.
    if let Err(error) = Telemetry::from_config(&config) {
        let text = format!("{error} {error:?}");
        assert!(!text.contains("TOKEN_SECRET"));
    }
}

#[cfg(feature = "otlp")]
#[test]
fn otlp_http_sends_the_configured_url_verbatim() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local collector");
    let addr = listener.local_addr().expect("collector address");
    let (seen, request_line) = mpsc::sync_channel(1);
    let collector = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept the export");
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("read timeout");
        let mut request = Vec::new();
        let mut buf = [0_u8; 4096];
        loop {
            let read = stream.read(&mut buf).expect("read the export");
            assert!(read > 0, "the exporter closed before sending a request");
            request.extend_from_slice(&buf[..read]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        let head = String::from_utf8_lossy(&request);
        let line = head.lines().next().expect("request line").to_owned();
        seen.send(line).expect("report the request line");
        stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/x-protobuf\r\ncontent-length: 0\r\n\r\n",
                )
                .expect("acknowledge the export");
    });

    let endpoint = format!("http://{addr}/custom/prefix/traces?tenant=one");
    let telemetry = Telemetry::from_config(&OtlpConfig {
        endpoint: endpoint.clone(),
        protocol: OtlpProtocol::Http,
        include_content: false,
    })
    .expect("the local endpoint builds");
    let trace = telemetry.session(SessionId::from("http-session"));
    let mut trace = trace.lock().unwrap();
    trace.observe(&EventPayload::from(session_created("http-session")));
    trace.finish("completed", false);
    drop(trace);
    telemetry.shutdown(Duration::from_secs(2));

    let line = request_line
        .recv_timeout(Duration::from_secs(3))
        .expect("the collector received the export");
    assert_eq!(
        line, "POST /custom/prefix/traces?tenant=one HTTP/1.1",
        "the endpoint must be requested verbatim, not with a path appended"
    );
    collector.join().expect("collector thread");
}

#[cfg(feature = "otlp")]
#[tokio::test]
async fn otlp_http_does_not_follow_a_collector_redirect() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let target = TcpListener::bind("127.0.0.1:0").expect("bind the redirect target");
    target
        .set_nonblocking(true)
        .expect("poll the redirect target without blocking");
    let target_addr = target.local_addr().expect("target address");

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local collector");
    let addr = listener.local_addr().expect("collector address");
    let (asked, asked_rx) = mpsc::sync_channel(1);
    let collector = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept the export");
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("read timeout");
        let mut request = Vec::new();
        let mut buf = [0_u8; 4096];
        loop {
            let read = stream.read(&mut buf).expect("read the export");
            assert!(read > 0, "the exporter closed before sending a request");
            request.extend_from_slice(&buf[..read]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        asked.send(()).expect("report the request");
        let response = format!(
            "HTTP/1.1 307 Temporary Redirect\r\nlocation: http://{target_addr}/stolen\r\ncontent-length: 0\r\n\r\n"
        );
        stream
            .write_all(response.as_bytes())
            .expect("send the redirect");
    });

    let telemetry = Telemetry::from_config(&OtlpConfig {
        endpoint: format!("http://{addr}/v1/traces"),
        protocol: OtlpProtocol::Http,
        include_content: true,
    })
    .expect("the local endpoint builds");
    let session = telemetry.session(SessionId::from("redirect-session"));
    {
        let mut trace = session.lock().unwrap();
        trace.observe(&EventPayload::from(session_created("redirect-session")));
        trace.finish("completed", false);
    }
    telemetry.flush().await;

    asked_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("the configured collector received the export");
    assert!(
        telemetry.has_failed(),
        "a redirect is an export failure, not a second destination"
    );
    // Give a followed redirect ample time to arrive; nothing may reach it.
    thread::sleep(Duration::from_millis(200));
    assert!(
        target.accept().is_err(),
        "span content reached a collector the config never named"
    );
    collector.join().expect("collector thread");
    telemetry.shutdown(Duration::from_secs(1));
}

#[test]
fn shutdown_flushes_spans_still_in_the_batch() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let trace = telemetry.session(SessionId::from("sess-1"));
    let mut trace = trace.lock().unwrap();
    trace.observe(&EventPayload::from(session_created("sess-1")));
    trace.finish("completed", false);
    drop(trace);
    telemetry.shutdown(Duration::from_secs(1));
    assert_eq!(collector.spans().len(), 1);
    assert_eq!(collector.spans()[0].name, "servo.session");
}

fn resumed() -> EventPayload {
    EventPayload::SessionResumed {
        system_prompt_layout: None,
        schema_version: 1,
        recovered_events: 3,
        dropped_bytes: 0,
        servo_version: "1.2.3".into(),
        system_prompt_sha256: sha(),
        system_prompt_blob: blob(),
        model: Some("model-a".into()),
        provider: Some("provider-a".into()),
        reasoning_effort: None,
        executor: None,
    }
}

fn reloaded(reasoning_effort_cleared: bool) -> EventPayload {
    EventPayload::SessionReloaded {
        system_prompt_layout: None,
        system_prompt_sha256: sha(),
        system_prompt_blob: blob(),
        plugins: vec![],
        api: None,
        executor: None,
        reasoning_effort_cleared,
    }
}

fn status_text(span: &SpanData) -> String {
    match &span.status {
        Status::Error { description } => description.to_string(),
        other => format!("{other:?}"),
    }
}

async fn exported(telemetry: &Telemetry, collector: &Collector) -> Vec<SpanData> {
    telemetry.flush().await;
    collector.spans()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_session_is_traced_with_its_id_and_reload_events() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-9"));
    {
        let mut trace = session.lock().expect("trace");
        trace.observe(&resumed());
        trace.observe(&reloaded(false));
        trace.observe(&reloaded(true));
        trace.finish("completed", false);
    }

    let spans = exported(&telemetry, &collector).await;

    let session_span = spans
        .iter()
        .find(|span| attr(span, "session.id").as_deref() == Some("sess-9"))
        .expect("a session span");
    let events: Vec<&str> = session_span
        .events
        .events
        .iter()
        .map(|event| event.name.as_ref())
        .collect();
    assert_eq!(
        events,
        ["session.reloaded", "session.reloaded", "reasoning.changed"]
    );
    assert_eq!(
        attr(session_span, "session.end").as_deref(),
        Some("completed")
    );
    assert_eq!(session_span.status, Status::Ok);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_session_record_closes_the_first_span_as_replaced() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().expect("trace");
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&EventPayload::from(session_created("sess-2")));
        trace.finish("failed", true);
    }

    let spans = exported(&telemetry, &collector).await;

    assert_eq!(spans.len(), 2);
    let statuses: Vec<String> = spans.iter().map(status_text).collect();
    assert!(
        statuses.contains(&"session replaced".to_owned()),
        "{statuses:?}"
    );
    assert!(
        statuses.contains(&"session failed".to_owned()),
        "{statuses:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn finishing_a_session_closes_undrained_work_with_the_reason_it_was_cut() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().expect("trace");
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&model_request("req-1"));
        trace.observe(&tool_started("run", "sleep 9"));
        trace.observe(&command_invoked("slow"));
        trace.finish("completed", false);
    }

    let spans = exported(&telemetry, &collector).await;

    let statuses: Vec<String> = spans.iter().map(status_text).collect();
    for reason in [
        "model request undrained",
        "tool call undrained",
        "command undrained",
        "turn interrupted",
    ] {
        assert!(
            statuses.contains(&reason.to_owned()),
            "{reason}: {statuses:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_that_timed_out_is_exported_as_a_timeout_failure() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().expect("trace");
        trace.observe(&EventPayload::from(session_created("sess-1")));
        trace.observe(&tool_started("run", "sleep 9"));
        let mut finished = tool_finished("", 124);
        if let EventPayload::ToolFinished { outcome, .. } = &mut finished {
            outcome.timed_out = true;
        }
        trace.observe(&finished);
        trace.finish("completed", false);
    }

    let spans = exported(&telemetry, &collector).await;

    let statuses: Vec<String> = spans.iter().map(status_text).collect();
    assert!(
        statuses.contains(&"tool timed out".to_owned()),
        "{statuses:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_parent_span_delegates_every_change_to_the_span_it_wraps() {
    use opentelemetry::trace::{Span as _, TraceContextExt, Tracer as _};

    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let inner = telemetry.inner.tracer.start("original");
    let context_id = inner.span_context().clone();
    let mut shared = SharedSpan {
        span: Arc::new(Mutex::new(inner)),
        context_id: context_id.clone(),
    };
    let linked = telemetry
        .inner
        .tracer
        .start("linked")
        .span_context()
        .clone();
    let at = std::time::SystemTime::now();

    assert!(shared.is_recording());
    assert_eq!(shared.span_context(), &context_id);
    shared.add_event("first", vec![KeyValue::new("k", "v")]);
    shared.add_event_with_timestamp("second", at, vec![]);
    shared.set_attribute(KeyValue::new("colour", "red"));
    shared.set_status(Status::error("nope"));
    shared.update_name("renamed");
    shared.add_link(linked, vec![]);
    shared.end_with_timestamp(at);
    assert!(!shared.is_recording());
    shared.end();
    let _ = Context::new().with_remote_span_context(context_id);

    let spans = exported(&telemetry, &collector).await;

    let span = find(&spans, "renamed");
    assert_eq!(span.events.events.len(), 2);
    assert_eq!(span.events.events[1].timestamp, at);
    assert_eq!(
        attr_event(&span.events.events[0], "k").as_deref(),
        Some("v")
    );
    assert_eq!(attr(span, "colour").as_deref(), Some("red"));
    assert_eq!(status_text(span), "nope");
    assert_eq!(span.links.links.len(), 1);
    assert_eq!(span.end_time, at);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_content_permission_shares_the_exporter_and_its_failure_latch() {
    let telemetry = telemetry(Collector::failing(), false);
    let with_content = telemetry.with_include_content(true);
    assert!(!telemetry.includes_content());
    assert!(with_content.includes_content());
    assert!(!telemetry.with_include_content(false).includes_content());
    assert!(!telemetry.has_failed());

    let session = with_content.session(SessionId::from("sess-1"));
    session
        .lock()
        .expect("trace")
        .observe(&EventPayload::from(session_created("sess-1")));
    session.lock().expect("trace").finish("completed", false);
    with_content.flush().await;

    assert!(telemetry.has_failed(), "one latch for the one exporter");
    let debug = format!("{telemetry:?}");
    assert!(debug.contains("include_content: false"), "{debug}");
    assert!(debug.contains("failed: true"), "{debug}");
}

#[tokio::test(flavor = "multi_thread")]
async fn flushing_after_shutdown_returns_at_once_instead_of_waiting_out_the_bound() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    session
        .lock()
        .expect("trace")
        .observe(&EventPayload::from(session_created("sess-1")));
    session.lock().expect("trace").finish("completed", false);
    telemetry.shutdown(Duration::from_secs(5));
    assert_eq!(collector.spans().len(), 1, "shutdown delivers queued spans");

    let started = Instant::now();
    telemetry.flush().await;
    telemetry.shutdown(Duration::from_secs(1));
    assert!(started.elapsed() < SESSION_FLUSH_TIMEOUT);
}

#[cfg(feature = "otlp")]
#[test]
fn an_unbuildable_exporter_is_reported_with_fixed_text() {
    let config = OtlpConfig {
        endpoint: "not a url with TOKEN_SECRET".into(),
        protocol: OtlpProtocol::Http,
        include_content: false,
    };

    let error = Telemetry::from_config(&config).expect_err("an unusable endpoint");

    assert_eq!(error.to_string(), error.reason());
    assert!(error.reason().contains("OTLP"), "{error}");
    assert!(!format!("{error:?}").contains("TOKEN_SECRET"));
}

/// A hook span hangs under whatever work is innermost when it runs, so a slow
/// hook is charged to the step that waited on it.
#[tokio::test(flavor = "multi_thread")]
async fn a_hook_is_traced_under_the_innermost_work_in_progress() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    {
        let mut trace = session.lock().expect("trace");
        let outside = trace.start_hook(HookPoint::SessionStart, "before-session");
        drop(outside);
        for (hook, event) in [
            ("in-session", EventPayload::from(session_created("sess-1"))),
            (
                "in-turn",
                EventPayload::TurnStarted {
                    turn_id: TurnId::from("turn-1"),
                },
            ),
            ("in-model", model_request("req-1")),
            ("in-tool", tool_started("run", "ls")),
            ("in-command", command_invoked("probe")),
        ] {
            trace.observe(&event);
            drop(trace.start_hook(HookPoint::ToolBefore, hook));
        }
        assert!(format!("{trace:?}").contains("commands: 1"), "{trace:?}");
        trace.finish("completed", false);
    }

    let spans = exported(&telemetry, &collector).await;

    let hook = |plugin: &str| {
        spans
            .iter()
            .find(|span| attr(span, "servo.plugin").as_deref() == Some(plugin))
            .unwrap_or_else(|| panic!("no hook span for {plugin}: {spans:?}"))
    };
    let parent_of = |plugin: &str| {
        let parent = hook(plugin).parent_span_id;
        spans
            .iter()
            .find(|span| span.span_context.span_id() == parent)
    };
    assert!(parent_of("before-session").is_none());
    let parents: Vec<&str> = ["in-session", "in-turn", "in-model", "in-tool", "in-command"]
        .into_iter()
        .map(|plugin| parent_of(plugin).expect("a parent").name.as_ref())
        .collect();
    let mut distinct = parents.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        5,
        "each step has its own parent: {parents:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forced_flush_delivers_queued_spans_before_it_returns() {
    let collector = Collector::default();
    let telemetry = telemetry(collector.clone(), false);
    let session = telemetry.session(SessionId::from("sess-1"));
    session
        .lock()
        .expect("trace")
        .observe(&EventPayload::from(session_created("sess-1")));
    session.lock().expect("trace").finish("completed", false);

    telemetry.inner.provider.force_flush().expect("flushes");

    assert_eq!(collector.spans().len(), 1);
}
