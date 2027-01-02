//! What both observers make of one session that commits every event once. The
//! snapshots pin each sink's output, and the sweep fails on any content that
//! reaches a sink which did not ask for it.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::trace::{SpanData, SpanExporter as SdkSpanExporter};
use serde_json::{Value, json};
use servo_agent_plugin_sdk::{CommittedPayload, Event, HookPoint, SessionId};

use crate::config::LogLevel;
use crate::logging::LocalLog;
use crate::telemetry::Telemetry;
use crate::{Emitter, EventSink};

#[derive(Clone, Debug, Default)]
struct Collector(Arc<Mutex<Vec<SpanData>>>);

impl SdkSpanExporter for Collector {
    fn export(&self, batch: Vec<SpanData>) -> impl Future<Output = OTelSdkResult> + Send {
        let spans = self.0.clone();
        async move {
            spans.lock().expect("collector").extend(batch);
            Ok(())
        }
    }

    fn shutdown_with_timeout(&self, _timeout: Duration) -> OTelSdkResult {
        Ok(())
    }
}

struct NullSink;

impl EventSink for NullSink {
    fn write(&self, _event: Event) -> std::io::Result<()> {
        Ok(())
    }
}

/// Every committed event, in an order that drives each span's life. A string
/// starting `C_` is content; one starting `NEVER_` is recorded by neither sink.
pub(crate) fn every_event() -> Vec<Value> {
    let blob = "sha256:abc";
    let outcome = |content: &str, exit: i32| {
        json!({
            "exit_code": exit, "timed_out": false, "interrupted": false,
            "duration_ms": 120, "output_inline": content, "output_bytes": 15,
            "output_lines": 2, "binary": false,
        })
    };
    let merged = |mut base: Value, extra: Value| {
        base.as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("object").clone());
        base
    };
    let request = |req: &str, effort: Option<&str>| {
        let mut request = json!({
            "type": "model.request", "turn_id": "turn-1", "req_id": req, "attempt": 1,
            "provider": "provider-a", "api": "chat", "encoder_version": 2,
            "model": "model-a", "message_ids": ["msg-1"], "params": {},
            "system_prompt_sha256": "abc", "body_sha256": "abc", "body_len": 12,
        });
        if let Some(effort) = effort {
            request["reasoning_effort"] = json!(effort);
        }
        request
    };
    let response = |req: &str, finish: &str, interrupted: bool| {
        json!({
            "type": "model.response", "req_id": req, "msg_id": "msg-2",
            "blocks": [
                {"type": "reasoning", "text": "C_REASONING"},
                {"type": "text", "text": "C_ASSISTANT"},
                {"type": "tool_call", "call_id": "call-1", "name": "bash",
                 "arguments_raw": "{\"command\":\"C_CALL\"}"},
            ],
            "thought_ms": 25, "finish_reason": finish,
            "usage": {"input_tokens": 7, "output_tokens": 5, "cached_tokens": 3,
                      "reasoning_tokens": 2},
            "latency_ms": 40, "interrupted": interrupted,
        })
    };

    vec![
        json!({
            "type": "session.created", "schema_version": 4, "session_id": "sess-1",
            "parent_id": "sess-0", "depth": 1, "cwd": "NEVER_CWD", "model": "model-a",
            "provider": "provider-a", "api": "chat", "executor": "local",
            "servo_version": "1.2.3", "plugins": [], "system_prompt_sha256": "abc",
            "system_prompt_blob": blob, "reasoning_effort": "high",
        }),
        json!({"type": "user.message", "msg_id": "msg-0",
               "content": [{"type": "text", "text": "C_USER"}]}),
        json!({"type": "developer.message", "msg_id": "msg-d", "content": "C_DEVELOPER"}),
        // Neither carries text: the log records that, the trace does not.
        json!({"type": "user.message", "msg_id": "msg-i",
               "content": [{"type": "image", "media_type": "image/png", "blob": blob}]}),
        json!({"type": "developer.message", "msg_id": "msg-e", "content": ""}),
        json!({"type": "outside.message", "msg_id": "msg-o", "from": "NEVER_FROM",
               "content": [{"type": "text", "text": "C_OUTSIDE"}]}),
        json!({"type": "turn.started", "turn_id": "turn-1"}),
        json!({"type": "user.message", "msg_id": "msg-s", "steered": true,
               "content": [{"type": "text", "text": "C_STEERED"}]}),
        json!({"type": "outside.message", "msg_id": "msg-t", "steered": true,
               "from": "NEVER_FROM",
               "content": [{"type": "text", "text": "C_OUTSIDE_STEERED"}]}),
        request("req-1", Some("low")),
        json!({"type": "model.retry", "req_id": "req-1", "attempt": 1,
               "max_attempts": 6, "error_kind": "rate_limit", "status": 429,
               "retry_in_ms": 500, "message": "C_RETRY"}),
        json!({"type": "thinking.dropped", "req_id": "req-1", "through": "msg-1"}),
        request("req-2", None),
        json!({"type": "model.error", "req_id": "req-2", "error_kind": "server",
               "status": 500, "message": "C_MODEL_ERROR"}),
        response("req-2", "error", true),
        request("req-3", None),
        response("req-3", "tool_calls", false),
        json!({"type": "tool.started", "call_id": "call-1", "description": "C_DESC",
               "command": "C_COMMAND", "timeout_s": 30, "shell": "zsh"}),
        json!({"type": "command.invoked", "call_id": "call-1", "invocation_id": "inv-1",
               "name": "plugin", "argv": ["plugin", "C_ARGV"]}),
        json!({"type": "command.finished", "invocation_id": "inv-1", "exit_code": 2,
               "duration_ms": 80}),
        merged(
            json!({"type": "tool.finished", "call_id": "call-1", "shell_reset": false,
                   "cwd": "NEVER_CWD"}),
            outcome("C_OUTPUT", 0),
        ),
        json!({"type": "tool.vetoed", "call_id": "call-2", "plugin": "guard",
               "reason": "C_VETO"}),
        merged(
            json!({"type": "tool.finished", "call_id": "call-3", "shell_reset": true}),
            outcome("C_ORPHAN", 1),
        ),
        json!({"type": "shell.started", "shell_id": "sh-1", "command": "C_SHELL",
               "timeout_s": 10}),
        merged(
            json!({"type": "shell.finished", "shell_id": "sh-1", "msg_id": "msg-sh",
                   "command": "C_SHELL"}),
            outcome("C_SHELL_OUTPUT", 1),
        ),
        json!({"type": "session.warning", "code": "warn.code", "message": "C_WARNING",
               "hint": "C_HINT"}),
        json!({"type": "session.notice", "kind": "compaction", "message": "C_NOTICE"}),
        json!({"type": "plugin.error", "plugin": "guard", "point": "tool_before",
               "message": "C_PLUGIN_ERROR"}),
        json!({"type": "hook.completed", "event": "tool_before", "handler": "guard",
               "outcome": "continue", "duration_ms": 3, "reason": "C_HOOK_DONE"}),
        json!({"type": "mcp.elicitation.requested", "server": "srv",
               "request_id": "r1", "mode": "form", "message": "C_ELICIT"}),
        json!({"type": "mcp.elicitation.resolved", "server": "srv", "request_id": "r1",
               "mode": "form", "action": "accept", "source": "user",
               "reason": "C_ELICIT_REASON"}),
        json!({"type": "child.spawned", "child_id": "sess-2", "kind": "child",
               "spec": {"task": "NEVER_TASK"}}),
        json!({"type": "agent.queued", "id": "1", "label": "C_LABEL",
               "spec": {"task": "C_TASK", "read_only": true}}),
        json!({"type": "agent.directed", "id": "1", "label": "C_LABEL", "started": false,
               "text": "C_DIRECTED"}),
        json!({"type": "agent.directions", "msg_id": "msg-a", "directed": [4],
               "content": [{"type": "text", "text": "NEVER_DIRECTIONS"}]}),
        json!({"type": "agent.ended", "id": "1", "state": "finished", "child_id": "sess-2",
               "reported": true}),
        json!({"type": "agent.report", "msg_id": "msg-r", "content": "C_REPORT",
               "agents": [{"id": "1"}]}),
        json!({"type": "hook.context", "msg_id": "msg-h", "event": "tool_after",
               "handler": "command#0", "name": "a.sh", "content": "C_HOOK_CONTEXT"}),
        json!({"type": "model.unfinished", "req_id": "req-4", "purpose": "title",
               "provider": "provider-a", "model": "model-a",
               "usage": {"input_tokens": 7, "output_tokens": 5}}),
        json!({"type": "context.edit", "op": "summarize", "msg_ids": ["msg-1", "msg-2"],
               "text": "NEVER_SUMMARY"}),
        json!({"type": "command.reaped", "pid": 41, "outcome": "unverified",
               "reason": "C_REAP", "session_id": "sess-2"}),
        json!({"type": "approval.requested", "approval_id": "apr-1", "call_id": "call-1",
               "detail": {"denials": [], "grant": {"write": ["C_DETAIL"]}}}),
        json!({"type": "approval.resolved", "approval_id": "apr-1",
               "decision": "allow_once", "by": "user"}),
        json!({"type": "permission.requested", "permission_id": "perm-1", "call_id": "call-1",
               "line": "C_LINE", "items": [{"kind": "command", "words": ["C_WORD"],
               "verdict": "ask", "cause": {"type": "entry", "entry": "C_ENTRY"},
               "suggested": "C_SUGGESTED"}], "unreadable": "C_UNREADABLE", "rerun": true}),
        json!({"type": "permission.resolved", "permission_id": "perm-1", "answer": "deny",
               "by": "user", "reason": "C_REASON"}),
        json!({"type": "permission.remembered", "kind": "file", "pattern": "C_PATTERN",
               "access": "write"}),
        json!({"type": "permission.forgotten", "kind": "file", "pattern": "C_FORGOTTEN",
               "access": "write"}),
        json!({"type": "permission.mode_changed", "mode": "manual"}),
        json!({"type": "question.requested", "question_id": "q-1", "call_id": "call-1",
               "question": "C_QUESTION", "title": "C_QUESTION_TITLE",
               "choices": ["C_CHOICE_A", "C_CHOICE_B"], "multiple": true}),
        json!({"type": "question.resolved", "question_id": "q-1", "outcome": "answered"}),
        json!({"type": "grant.requested", "grant_id": "grant-1", "call_id": "call-1",
               "request": {"type": "listen", "ports": [3000], "command": "NEVER_LISTENS"}}),
        json!({"type": "grant.resolved", "grant_id": "grant-1", "decision": "deny",
               "by": "user"}),
        json!({"type": "steer.refused", "turn_id": "turn-1"}),
        json!({"type": "message.queued", "queue_id": "queue_1", "text": "C_QUEUED",
               "attachments": [{"type": "image", "media_type": "image/png", "blob": blob,
                                "name": "NEVER_NAME"}], "steering": true}),
        json!({"type": "message.withdrawn", "queue_id": "queue_1", "why": "taken"}),
        json!({"type": "plugin.event", "plugin": "p", "kind": "k",
               "data": {"v": "NEVER_DATA"}}),
        json!({"type": "session.renamed", "title": "C_TITLE"}),
        json!({"type": "session.asked", "from": "sess-2", "question": "C_QUESTION",
               "duration_ms": 7}),
        json!({"type": "session.questioned", "to": "sess-2"}),
        json!({"type": "session.sent", "to": "sess-2"}),
        json!({"type": "session.held", "from": "sess-2", "title": "NEVER_NAME",
               "limits": {"mode": "manual", "checkout": "/NEVER_FOLDER"}}),
        json!({"type": "session.released", "mode": "auto"}),
        json!({"type": "model.changed", "provider": "provider-b", "model": "model-b",
               "api": "chat"}),
        json!({"type": "reasoning.changed", "reasoning_effort": "medium"}),
        json!({"type": "session.reloaded", "system_prompt_sha256": "abc",
               "system_prompt_blob": blob, "plugins": [{"id": "a", "version": "1"}],
               "reasoning_effort_cleared": true}),
        json!({"type": "turn.finished", "turn_id": "turn-1", "reason": "stopped",
               "stopped_by": {"plugin": "guard", "reason": "C_STOP"}}),
        json!({"type": "session.resumed", "recovered_events": 3, "dropped_bytes": 4,
               "servo_version": "1.2.4", "system_prompt_sha256": "abc",
               "system_prompt_blob": blob, "model": "model-b", "provider": "provider-b",
               "reasoning_effort": "low"}),
    ]
}

fn render_spans(spans: &[SpanData]) -> String {
    let mut out = String::new();
    for span in spans {
        let parent = spans
            .iter()
            .find(|other| other.span_context.span_id() == span.parent_span_id)
            .map_or("-", |other| other.name.as_ref());
        writeln!(
            out,
            "{} kind={:?} parent={parent} status={:?}",
            span.name, span.span_kind, span.status
        )
        .expect("write");
        let mut attrs: Vec<_> = span
            .attributes
            .iter()
            .map(|kv| format!("  {}={}", kv.key, kv.value))
            .collect();
        attrs.sort();
        for attr in attrs {
            writeln!(out, "{attr}").expect("write");
        }
        for event in span.events.iter() {
            let mut attrs: Vec<_> = event
                .attributes
                .iter()
                .map(|kv| format!("{}={}", kv.key, kv.value))
                .collect();
            attrs.sort();
            writeln!(out, "  event {} [{}]", event.name, attrs.join(", ")).expect("write");
        }
    }
    out
}

/// Commit every event and finish a hook three ways, with both sinks attached.
/// Returns the diagnostic log and the exported spans.
async fn observe_every_event(include_content: bool) -> (String, String) {
    let home = tempfile::tempdir().expect("temp");
    let now = UNIX_EPOCH + Duration::from_secs(1_780_000_000);
    let log = LocalLog::with_clock(home.path(), Arc::new(move || now));
    let collector = Collector::default();
    let telemetry = Telemetry::with_exporter(collector.clone(), include_content);
    let session = SessionId::from("sess-1");

    let emitter = Emitter::new(Arc::new(NullSink));
    emitter.attach_logging(
        &log.session(LogLevel::Debug, include_content, Vec::new()),
        &session,
    );
    emitter.attach_telemetry(&telemetry, &session);
    for value in every_event() {
        let payload: CommittedPayload =
            serde_json::from_value(value.clone()).unwrap_or_else(|error| {
                panic!("{error}: {value}");
            });
        emitter.commit(payload);
        if value["type"] == "tool.started" {
            emitter
                .start_hook_span(HookPoint::ToolBefore, "guard")
                .finish("continue", false, Some("C_HOOK_REASON"));
            emitter
                .start_hook_span(HookPoint::ToolBefore, "guard")
                .finish("panic", true, Some("C_HOOK_FAILURE"));
            emitter
                .start_hook_span(HookPoint::ToolBefore, "guard")
                .finish("deny", false, None);
        }
    }
    emitter.end_telemetry("completed", false).await;
    log.flush();

    let text = std::fs::read_to_string(home.path().join("logs/servo.log")).expect("log");
    let spans = collector.0.lock().expect("collector").clone();
    (text, render_spans(&spans))
}

#[tokio::test]
async fn both_sinks_are_pinned_without_content() {
    let (log, spans) = observe_every_event(false).await;

    insta::assert_snapshot!("log_without_content", log);
    insta::assert_snapshot!("trace_without_content", spans);
}

#[tokio::test]
async fn both_sinks_are_pinned_with_content() {
    let (log, spans) = observe_every_event(true).await;

    insta::assert_snapshot!("log_with_content", log);
    insta::assert_snapshot!("trace_with_content", spans);
}

#[tokio::test]
async fn no_content_reaches_a_sink_that_did_not_ask_for_it() {
    let (log, spans) = observe_every_event(false).await;

    for (sink, output) in [("log", &log), ("trace", &spans)] {
        assert!(!output.contains("C_"), "content in the {sink}:\n{output}");
        assert!(
            !output.contains("NEVER_"),
            "content in the {sink}:\n{output}"
        );
    }
}
