//! What one committed event, or one hook boundary, says to an observer.
//!
//! The diagnostic log and the trace both read this and neither decides what is
//! content. A value goes in through [`Observation::content`] or it is safe to
//! record at any setting, so a sink that did not ask for content is never
//! handed any.

use std::borrow::Cow;
use std::cell::LazyCell;

use servo_agent_plugin_sdk::json::sorted;
use servo_agent_plugin_sdk::{
    AssistantBlock, CallId, ChildKind, ContentPart, ContextEdit, EventPayload, HookPoint, Message,
    PermissionAccess, PermissionKind, ReapOutcome, SessionId, ToolCall, TurnId, TurnReason,
};

use crate::config::LogLevel;
use crate::redact::Redactions;

/// One thing that happened: what to call it, how much it matters, and the
/// values it carries.
pub(crate) struct Observation<'a> {
    pub(crate) name: &'static str,
    pub(crate) level: LogLevel,
    include_content: bool,
    safe: Vec<Field<'a>>,
    content: Vec<Field<'a>>,
}

/// One value and the key each sink records it under. A sink with no key for it
/// leaves it out.
pub(crate) struct Field<'a> {
    pub(crate) log: Option<&'static str>,
    pub(crate) trace: Option<&'static str>,
    pub(crate) value: FieldValue<'a>,
    /// Whether it is words of a person, a model, a tool, or a plugin, which are redacted.
    pub(crate) is_content: bool,
}

/// A value before either sink has written it, so each redacts and encodes it
/// its own way.
pub(crate) enum FieldValue<'a> {
    Text(Cow<'a, str>),
    /// Text that a span records as a list of one.
    List(&'a str),
    Uint(u64),
    Int(i64),
    Bool(bool),
    Argv(&'a [String]),
    ToolCalls(Vec<ToolCall>),
}

impl FieldValue<'_> {
    /// A value of several parts as JSON, or `None` for one that is plain.
    ///
    /// Each text in it is redacted before it is encoded, because a quote or a line break in a
    /// secret is written differently in JSON, and nothing would find it there.
    pub(crate) fn json(&self, redactions: &Redactions) -> Option<String> {
        let value: serde_json::Value = match self {
            Self::Argv(argv) => argv.iter().map(|arg| redactions.sanitize(arg)).collect(),
            Self::ToolCalls(calls) => calls
                .iter()
                .map(|call| tool_call(call, redactions))
                .collect(),
            _ => return None,
        };
        Some(sorted(value).to_string())
    }
}

/// A call without what its provider keeps in it. Arguments that do not parse are left out, since
/// nothing can be told of what is in them.
fn tool_call(call: &ToolCall, redactions: &Redactions) -> serde_json::Value {
    let arguments = match serde_json::from_str::<serde_json::Value>(&call.arguments_raw) {
        Ok(value) => redactions.sanitize(&redactions.sanitize_json(value).to_string()),
        Err(_) => "[unparseable]".to_owned(),
    };
    serde_json::json!({
        "call_id": redactions.sanitize(call.call_id.as_str()),
        "name": redactions.sanitize(&call.name),
        "arguments_raw": arguments,
    })
}

/// What a field can be made from. `None` records nothing.
trait IntoField<'a> {
    fn into_field(self) -> Option<FieldValue<'a>>;
}

impl<'a> IntoField<'a> for FieldValue<'a> {
    fn into_field(self) -> Option<FieldValue<'a>> {
        Some(self)
    }
}

impl<'a> IntoField<'a> for &'a str {
    fn into_field(self) -> Option<FieldValue<'a>> {
        Some(FieldValue::Text(Cow::Borrowed(self)))
    }
}

impl<'a> IntoField<'a> for String {
    fn into_field(self) -> Option<FieldValue<'a>> {
        Some(FieldValue::Text(Cow::Owned(self)))
    }
}

impl<'a> IntoField<'a> for u64 {
    fn into_field(self) -> Option<FieldValue<'a>> {
        Some(FieldValue::Uint(self))
    }
}

impl<'a> IntoField<'a> for i64 {
    fn into_field(self) -> Option<FieldValue<'a>> {
        Some(FieldValue::Int(self))
    }
}

impl<'a> IntoField<'a> for bool {
    fn into_field(self) -> Option<FieldValue<'a>> {
        Some(FieldValue::Bool(self))
    }
}

impl<'a, T: IntoField<'a>> IntoField<'a> for Option<T> {
    fn into_field(self) -> Option<FieldValue<'a>> {
        self.and_then(IntoField::into_field)
    }
}

impl<'a> Observation<'a> {
    fn new(name: &'static str, level: LogLevel, include_content: bool) -> Self {
        Self {
            name,
            level,
            include_content,
            safe: Vec::new(),
            content: Vec::new(),
        }
    }

    /// Every value this observation holds, content last.
    pub(crate) fn fields(&self) -> impl Iterator<Item = &Field<'a>> {
        self.safe.iter().chain(&self.content)
    }

    pub(crate) fn has_content(&self) -> bool {
        !self.content.is_empty()
    }

    fn safe(
        mut self,
        log: Option<&'static str>,
        trace: Option<&'static str>,
        value: impl IntoField<'a>,
    ) -> Self {
        if let Some(value) = value.into_field() {
            self.safe.push(Field {
                log,
                trace,
                value,
                is_content: false,
            });
        }
        self
    }

    fn log(self, key: &'static str, value: impl IntoField<'a>) -> Self {
        self.safe(Some(key), None, value)
    }

    fn trace(self, key: &'static str, value: impl IntoField<'a>) -> Self {
        self.safe(None, Some(key), value)
    }

    fn both(self, log: &'static str, trace: &'static str, value: impl IntoField<'a>) -> Self {
        self.safe(Some(log), Some(trace), value)
    }

    /// Words a person, a model, a tool, or a plugin wrote. The only gate: the
    /// value is not even built unless this observation was asked for content.
    fn content<V: IntoField<'a>>(
        mut self,
        log: Option<&'static str>,
        trace: Option<&'static str>,
        value: impl FnOnce() -> V,
    ) -> Self {
        if self.include_content
            && let Some(value) = value().into_field()
        {
            self.content.push(Field {
                log,
                trace,
                value,
                is_content: true,
            });
        }
        self
    }

    pub(crate) fn hook_started(point: HookPoint, plugin: &'a str) -> Self {
        Self::new("hook.started", LogLevel::Debug, false)
            .log("hook.point", point.as_str())
            .log("plugin", plugin)
    }

    pub(crate) fn panicked(at: &'a str) -> Self {
        Self::new("process.panicked", LogLevel::Error, false).log("at", at)
    }

    pub(crate) fn unread(method: &'a str) -> Self {
        Self::new("connection.unread", LogLevel::Warn, false).log("method", method)
    }

    /// `boundary` is the hook point and plugin, which only the log repeats at
    /// the end of a hook: the span has carried both since it started.
    pub(crate) fn hook_finished(
        boundary: Option<(HookPoint, &'a str)>,
        outcome: &'a str,
        failed: bool,
        reason: Option<&'a str>,
        include_content: bool,
    ) -> Self {
        let level = if failed {
            LogLevel::Error
        } else {
            LogLevel::Debug
        };
        Self::new("hook.finished", level, include_content)
            .log("hook.point", boundary.map(|(point, _)| point.as_str()))
            .log("plugin", boundary.map(|(_, plugin)| plugin))
            .both("outcome", "hook.outcome", outcome)
            .log("failed", failed.then_some(true))
            .trace("servo.outcome", failed.then_some("error"))
            .content(Some("reason"), Some("servo.content.hook_reason"), || reason)
    }

    /// The observation of one committed event, or `None` for one that nothing
    /// records.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn of(payload: &'a EventPayload, include_content: bool) -> Option<Self> {
        let new = |name, level| Self::new(name, level, include_content);
        let observation = match payload {
            EventPayload::SessionCreated {
                schema_version,
                session_id,
                parent_id,
                depth,
                model,
                provider,
                api,
                executor,
                servo_version,
                reasoning_effort,
                ..
            } => new("session.created", LogLevel::Info)
                .both("session_id", "session.id", session_id.as_str())
                .trace("session.trigger", "created")
                .both(
                    "parent_id",
                    "session.parent_id",
                    parent_id.as_ref().map(SessionId::as_str),
                )
                .both("depth", "session.depth", u64::from(*depth))
                .trace("servo.schema_version", u64::from(*schema_version))
                .log("model", model.as_str())
                .both("provider", "servo.provider", provider.as_str())
                .both("api", "servo.api", api.as_str())
                .both("executor", "servo.executor", executor.as_str())
                .both("version", "servo.version", servo_version.as_str())
                .both(
                    "reasoning_effort",
                    "servo.reasoning_effort",
                    reasoning_effort.as_ref().map(|effort| effort.as_str()),
                ),
            EventPayload::SessionResumed {
                recovered_events,
                dropped_bytes,
                servo_version,
                model,
                provider,
                reasoning_effort,
                ..
            } => new("session.resumed", LogLevel::Info)
                .trace("session.trigger", "resumed")
                .trace("servo.version", servo_version.as_str())
                .both(
                    "recovered_events",
                    "servo.recovered_events",
                    *recovered_events,
                )
                .both("dropped_bytes", "servo.dropped_bytes", *dropped_bytes)
                .both("model", "servo.model", model.as_deref())
                .both("provider", "servo.provider", provider.as_deref())
                .both(
                    "reasoning_effort",
                    "servo.reasoning_effort",
                    reasoning_effort.as_ref().map(|effort| effort.as_str()),
                ),
            EventPayload::SessionReloaded {
                system_prompt_sha256,
                plugins,
                reasoning_effort_cleared,
                ..
            } => new("session.reloaded", LogLevel::Info)
                .log("system_prompt_sha256", system_prompt_sha256.as_str())
                .both("plugins", "servo.plugins", plugins.len() as u64)
                .log(
                    "reasoning_effort_cleared",
                    reasoning_effort_cleared.then_some(true),
                ),
            EventPayload::PromptRenewed {
                system_prompt_sha256,
                ..
            } => new("prompt.renewed", LogLevel::Info)
                .log("system_prompt_sha256", system_prompt_sha256.as_str()),
            EventPayload::ModelChanged {
                provider,
                model,
                api,
                error_kind,
                ..
            } => new("model.changed", LogLevel::Info)
                .log("provider", provider.as_str())
                .log("model", model.as_str())
                .log("api", api.as_str())
                .log("backup_for", error_kind.as_ref().map(|kind| kind.as_str())),
            EventPayload::ModelBackupSkipped {
                provider,
                model,
                reason,
            } => new("model.backup_skipped", LogLevel::Warn)
                .log("provider", provider.as_str())
                .log("model", model.as_str())
                .log("reason", reason.as_str()),
            EventPayload::ReasoningChanged { reasoning_effort } => {
                new("reasoning.changed", LogLevel::Info).both(
                    "reasoning_effort",
                    "servo.reasoning_effort",
                    reasoning_effort.as_ref().map(|effort| effort.as_str()),
                )
            }
            EventPayload::UserMessage {
                msg_id, content, ..
            } => new("user.message", LogLevel::Info)
                .log("msg_id", msg_id.as_str())
                .log("parts", content.len() as u64)
                .content(Some("content"), Some("servo.content.user"), || {
                    texts(content).join("\n")
                }),
            // Where it came from is in its text, so it is told only with that.
            EventPayload::OutsideMessage {
                msg_id, content, ..
            } => new("outside.message", LogLevel::Info)
                .log("msg_id", msg_id.as_str())
                .log("parts", content.len() as u64)
                .content(Some("content"), Some("servo.content.outside"), || {
                    texts(content).concat()
                }),
            EventPayload::MessageQueued {
                queue_id,
                text,
                attachments,
                excerpts,
                steering,
                ..
            } => new("message.queued", LogLevel::Info)
                .log("queue_id", queue_id.as_str())
                .log("chars", text.chars().count() as u64)
                .log("files", attachments.len() as u64)
                .log(
                    "excerpts",
                    (!excerpts.is_empty()).then_some(excerpts.len() as u64),
                )
                .log("steering", steering.then_some(true))
                .content(Some("text"), None, || text.as_str()),
            EventPayload::MessageWithdrawn { queue_id, why } => {
                new("message.withdrawn", LogLevel::Info)
                    .log("queue_id", queue_id.as_str())
                    .log("why", why.as_str())
            }
            EventPayload::DeveloperMessage {
                msg_id, content, ..
            } => new("developer.message", LogLevel::Info)
                .log("msg_id", msg_id.as_str())
                .log("chars", content.chars().count() as u64)
                .content(Some("content"), Some("servo.content.developer"), || {
                    content.as_str()
                }),
            EventPayload::AgentReport {
                msg_id,
                content,
                agents,
            } => new("agent.report", LogLevel::Info)
                .log("msg_id", msg_id.as_str())
                .log("agent_count", agents.len() as u64)
                .log("chars", content.chars().count() as u64)
                .content(Some("content"), Some("servo.content.agent_report"), || {
                    content.as_str()
                }),
            EventPayload::HookContext {
                msg_id,
                event,
                handler,
                name,
                content,
                quiet: _,
            } => new("hook.context", LogLevel::Info)
                .log("msg_id", msg_id.as_str())
                .log("event", event.as_str())
                .log("handler", handler.as_str())
                .log("name", name.as_str())
                .log("chars", content.chars().count() as u64)
                .content(Some("content"), Some("servo.content.hook_context"), || {
                    content.as_str()
                }),
            EventPayload::AgentDirected {
                id,
                label,
                started,
                text,
            } => new("agent.directed", LogLevel::Info)
                .log("agent_id", id.as_str())
                .content(Some("label"), None, || label.as_str())
                .log("started", *started)
                .log("chars", text.chars().count() as u64)
                .content(Some("text"), None, || text.as_str()),
            EventPayload::AgentDirections {
                msg_id, directed, ..
            } => new("agent.directions", LogLevel::Info)
                .log("msg_id", msg_id.as_str())
                .log("directed", directed.len() as u64),
            EventPayload::AgentQueued { id, label, spec } => new("agent.queued", LogLevel::Info)
                .log("agent_id", id.as_str())
                .content(Some("label"), None, || label.as_str())
                .log("read_only", spec.read_only)
                .log("fork", spec.fork)
                .log("worktree", spec.worktree.is_some())
                .content(Some("task"), None, || spec.task.as_str()),
            EventPayload::AgentEnded {
                id,
                state,
                child_id,
                turn,
                reported,
            } => new("agent.ended", LogLevel::Info)
                .log("agent_id", id.as_str())
                .log("state", state.as_str())
                .log("child_id", child_id.as_ref().map(|id| id.as_str()))
                .log("turn_id", turn.as_ref().map(|id| id.as_str()))
                .log("reported", *reported),
            // A name is something a person typed, so it is a count unless content
            // is allowed, as a user message is.
            EventPayload::SessionRenamed { title, .. } => new("session.renamed", LogLevel::Info)
                .log("chars", title.chars().count() as u64)
                .content(Some("title"), None, || title.as_str()),
            EventPayload::SessionAsked {
                from,
                question,
                duration_ms,
                problem,
                ..
            } => new("session.asked", LogLevel::Info)
                .log("from", from.as_str())
                .log("duration_ms", *duration_ms)
                .log("answered", problem.is_none())
                .content(Some("question"), None, || question.as_str()),
            EventPayload::SessionQuestioned { to } => {
                new("session.questioned", LogLevel::Info).log("to", to.as_str())
            }
            EventPayload::SessionHeld { from, limits, .. } => new("session.held", LogLevel::Info)
                .log("from", from.as_str())
                .log("mode", limits.mode.as_str())
                .log("offline", limits.offline),
            EventPayload::SessionSent { to } => {
                new("session.sent", LogLevel::Info).log("to", to.as_str())
            }
            EventPayload::SessionReleased { mode } => {
                new("session.released", LogLevel::Info).log("mode", mode.as_str())
            }
            EventPayload::ContextEdit {
                edit: ContextEdit { op, msg_ids, .. },
                ..
            } => new("context.edit", LogLevel::Info)
                .log("op", op.as_str())
                .log("message_count", msg_ids.len() as u64),
            EventPayload::ModelSideRequest {
                req_id,
                purpose,
                provider,
                model,
                finish_reason,
                usage,
                latency_ms,
                cache_ttl: _,
            } => new("model.side_request", LogLevel::Info)
                .log("req_id", req_id.as_str())
                .log("purpose", purpose.as_str())
                .log("provider", provider.as_str())
                .log("model", model.as_str())
                .log("finish_reason", finish_reason.as_str())
                .log("input_tokens", usage.input_tokens)
                .log("output_tokens", usage.output_tokens)
                .log("latency_ms", *latency_ms),
            EventPayload::ModelUnfinished {
                req_id,
                purpose,
                provider,
                model,
                usage,
                cache_ttl: _,
            } => new("model.unfinished", LogLevel::Info)
                .log("req_id", req_id.as_str())
                .log("purpose", purpose.as_deref())
                .log("provider", provider.as_str())
                .log("model", model.as_str())
                .log("input_tokens", usage.input_tokens)
                .log("output_tokens", usage.output_tokens),
            EventPayload::TurnStarted { turn_id } => new("turn.started", LogLevel::Info)
                .both("turn_id", "turn.id", turn_id.as_str())
                .trace(
                    "turn.index",
                    turn_id
                        .as_str()
                        .rsplit('-')
                        .next()
                        .and_then(|part| part.parse::<i64>().ok()),
                ),
            EventPayload::TurnFinished {
                turn_id,
                reason,
                stopped_by,
            } => {
                let (level, outcome) = ending(*reason);
                new("turn.finished", level)
                    .both("turn_id", "turn.id", turn_id.as_str())
                    .both("outcome", "turn.reason", outcome)
                    .both(
                        "plugin",
                        "servo.stopped_by_plugin",
                        stopped_by.as_ref().map(|stopped| stopped.plugin.as_str()),
                    )
                    .content(Some("reason"), Some("servo.content.stop_reason"), || {
                        stopped_by.as_ref().map(|stopped| stopped.reason.as_str())
                    })
            }
            EventPayload::ModelRequest {
                turn_id,
                req_id,
                attempt,
                provider,
                api,
                encoder_version,
                model,
                reasoning_effort,
                message_ids,
                body_len,
                ..
            } => new("model.request", LogLevel::Info)
                .both("turn_id", "turn.id", turn_id.as_str())
                .both("req_id", "request.id", req_id.as_str())
                .both("attempt", "gen_ai.request.attempt", u64::from(*attempt))
                .trace("gen_ai.system", provider.as_str())
                .both("provider", "servo.provider", provider.as_str())
                .both("api", "servo.api", api.as_str())
                .both("model", "gen_ai.request.model", model.as_str())
                .both(
                    "encoder_version",
                    "servo.encoder_version",
                    u64::from(*encoder_version),
                )
                .both(
                    "reasoning_effort",
                    "servo.reasoning_effort",
                    reasoning_effort.as_ref().map(|effort| effort.as_str()),
                )
                .log("message_count", message_ids.len() as u64)
                .both("body_len", "servo.body_len", *body_len),
            EventPayload::ModelResponse {
                req_id,
                msg_id,
                blocks,
                finish_reason,
                usage,
                latency_ms,
                interrupted,
                thought_ms,
                ..
            } => {
                let level = if finish_reason.as_str() == "error" {
                    LogLevel::Error
                } else if *interrupted {
                    LogLevel::Warn
                } else {
                    LogLevel::Info
                };
                let tool_calls = blocks
                    .iter()
                    .filter(|block| matches!(block, AssistantBlock::ToolCall(_)))
                    .count();
                // Copied only if some content is asked for.
                let message = LazyCell::new(|| Message::assistant_blocks(blocks.clone()));
                new("model.response", level)
                    .log("req_id", req_id.as_str())
                    .log("msg_id", msg_id.as_str())
                    .safe(
                        Some("finish_reason"),
                        Some("gen_ai.response.finish_reasons"),
                        FieldValue::List(finish_reason.as_str()),
                    )
                    .both(
                        "input_tokens",
                        "gen_ai.usage.input_tokens",
                        usage.input_tokens,
                    )
                    .both(
                        "output_tokens",
                        "gen_ai.usage.output_tokens",
                        usage.output_tokens,
                    )
                    .both("latency_ms", "servo.latency_ms", *latency_ms)
                    .both("interrupted", "servo.interrupted", *interrupted)
                    .log("tool_call_count", tool_calls as u64)
                    .both(
                        "cached_tokens",
                        "gen_ai.usage.cached_tokens",
                        usage.cached_tokens,
                    )
                    .both(
                        "reasoning_tokens",
                        "gen_ai.usage.reasoning_tokens",
                        usage.reasoning_tokens,
                    )
                    .both("thought_ms", "servo.thought_ms", *thought_ms)
                    .content(Some("text"), Some("servo.content.assistant"), || {
                        message.text()
                    })
                    .content(Some("reasoning"), Some("servo.content.reasoning"), || {
                        message.reasoning()
                    })
                    .content(Some("calls"), Some("servo.content.tool_calls"), || {
                        FieldValue::ToolCalls(message.tool_calls())
                    })
            }
            EventPayload::ModelError {
                req_id,
                error_kind,
                status,
                message,
            } => new("model.error", LogLevel::Error)
                .log("req_id", req_id.as_str())
                .both("error_kind", "error.kind", error_kind.as_str())
                .trace("servo.outcome", "error")
                .both("status", "http.response.status_code", status.map(u64::from))
                .content(Some("message"), Some("servo.content.error_message"), || {
                    message.as_str()
                }),
            EventPayload::ModelRetry {
                req_id,
                attempt,
                max_attempts: _,
                error_kind,
                status,
                retry_in_ms,
                message,
            } => new("model.retry", LogLevel::Warn)
                .log("req_id", req_id.as_str())
                .log("attempt", u64::from(*attempt))
                .both("error_kind", "error.kind", error_kind.as_str())
                .trace("servo.outcome", "retry")
                .log("retry_in_ms", *retry_in_ms)
                .both("status", "http.response.status_code", status.map(u64::from))
                .content(Some("message"), Some("servo.content.error_message"), || {
                    message.as_deref().unwrap_or_default()
                }),
            EventPayload::ThinkingDropped { req_id, through } => {
                new("thinking.dropped", LogLevel::Warn)
                    .log("req_id", req_id.as_str())
                    .log("through", through.as_str())
            }
            EventPayload::ToolStarted {
                call_id,
                description,
                command,
                timeout_s,
                shell,
                // The log has it, and the entry in it is the owner's own text.
                allowed: _,
            } => new("tool.started", LogLevel::Info)
                .trace("tool.name", "bash")
                .both("call_id", "tool.call.id", call_id.as_str())
                .both("timeout_s", "servo.timeout_s", *timeout_s)
                .both("shell", "servo.shell", shell.as_deref())
                .content(
                    Some("description"),
                    Some("servo.content.tool_description"),
                    || description.as_str(),
                )
                .content(Some("command"), Some("servo.content.tool_command"), || {
                    command.as_str()
                }),
            EventPayload::ToolFinished {
                call_id,
                shell_reset,
                outcome,
                shell,
                ..
            } => new("tool.finished", exit_level(outcome.is_error()))
                .both("call_id", "tool.call.id", call_id.as_str())
                .both(
                    "exit_code",
                    "tool.exit_code",
                    outcome.exit_code.map(i64::from),
                )
                .both("signal", "tool.signal", outcome.signal.map(i64::from))
                .both("timed_out", "servo.timed_out", outcome.timed_out)
                .both("interrupted", "servo.interrupted", outcome.interrupted)
                .both("job", "servo.job", outcome.job.as_deref())
                .both("shell", "servo.shell", shell.shell.as_deref())
                .both("shell_reset", "servo.shell_reset", *shell_reset)
                .both(
                    "shell_unsaved",
                    "servo.shell_unsaved",
                    shell.shell_unsaved.as_deref(),
                )
                .both("duration_ms", "servo.duration_ms", outcome.duration_ms)
                .both("output_bytes", "servo.output_bytes", outcome.output_bytes)
                .both("output_lines", "servo.output_lines", outcome.output_lines)
                .both("binary", "servo.binary", outcome.binary)
                .content(Some("output"), Some("servo.content.tool_output"), || {
                    outcome.output_inline.as_str()
                }),
            EventPayload::ShellStarted {
                shell_id,
                command,
                timeout_s,
            } => new("shell.started", LogLevel::Info)
                .log("shell_id", shell_id.as_str())
                .log("timeout_s", *timeout_s)
                .content(Some("command"), None, || command.as_str()),
            EventPayload::ShellFinished {
                shell_id,
                command,
                outcome,
                ..
            } => new("shell.finished", exit_level(outcome.is_error()))
                .log("shell_id", shell_id.as_str())
                .log("exit_code", outcome.exit_code.map(i64::from))
                .log("signal", outcome.signal.map(i64::from))
                .log("timed_out", outcome.timed_out)
                .log("interrupted", outcome.interrupted)
                .log("duration_ms", outcome.duration_ms)
                .log("output_bytes", outcome.output_bytes)
                .log("output_lines", outcome.output_lines)
                .log("binary", outcome.binary)
                .content(Some("command"), None, || command.as_str())
                .content(Some("output"), None, || outcome.output_inline.as_str()),
            EventPayload::ToolVetoed {
                call_id,
                plugin,
                reason,
                ..
            } => new("tool.vetoed", LogLevel::Warn)
                .trace("tool.name", "bash")
                .both("call_id", "tool.call.id", call_id.as_str())
                .trace("servo.outcome", "vetoed")
                .both("plugin", "servo.plugin", plugin.as_str())
                .content(Some("reason"), Some("servo.content.veto_reason"), || {
                    reason.as_str()
                }),
            EventPayload::PluginError {
                plugin,
                point,
                message,
            } => new("plugin.error", LogLevel::Error)
                .both("plugin", "servo.plugin", plugin.as_str())
                .both("point", "hook.point", point.as_str())
                .content(Some("message"), Some("servo.content.error_message"), || {
                    message.as_str()
                }),
            EventPayload::ChildSpawned { child_id, kind, .. } => {
                let kind = match kind {
                    ChildKind::Child => "child",
                    ChildKind::Fork => "fork",
                    _ => "unknown",
                };
                new("child.spawned", LogLevel::Info)
                    .log("child_id", child_id.as_str())
                    .log("kind", kind)
            }
            EventPayload::CommandInvoked {
                call_id,
                invocation_id,
                name,
                argv,
            } => new("command.invoked", LogLevel::Info)
                .both(
                    "call_id",
                    "tool.call.id",
                    call_id.as_ref().map(|id| id.as_str()),
                )
                .both(
                    "invocation_id",
                    "command.invocation.id",
                    invocation_id.as_str(),
                )
                .both("name", "servo.command.name", name.as_str())
                .content(Some("argv"), Some("servo.content.command.argv"), || {
                    FieldValue::Argv(argv)
                }),
            EventPayload::CommandFinished {
                invocation_id,
                exit_code,
                duration_ms,
            } => new("command.finished", exit_level(*exit_code != 0))
                .both(
                    "invocation_id",
                    "command.invocation.id",
                    invocation_id.as_str(),
                )
                .both("exit_code", "command.exit_code", i64::from(*exit_code))
                .both("duration_ms", "servo.duration_ms", *duration_ms),
            EventPayload::CommandReaped {
                pid,
                outcome,
                reason,
                session_id,
            } => {
                let (level, outcome) = match outcome {
                    ReapOutcome::Stopped => (LogLevel::Debug, "stopped"),
                    ReapOutcome::Unverified => (LogLevel::Warn, "unverified"),
                    _ => (LogLevel::Warn, "unknown"),
                };
                new("command.reaped", level)
                    .log("pid", i64::from(*pid))
                    .log("outcome", outcome)
                    // Not `session_id`: that key on every line is the session
                    // that wrote it, and a field of the same name would stand in
                    // for it.
                    .log("descendant_id", session_id.as_ref().map(SessionId::as_str))
                    .content(Some("reason"), None, || reason.as_deref())
            }
            EventPayload::PluginEvent { plugin, kind, .. } => new("plugin.event", LogLevel::Info)
                .log("plugin", plugin.as_str())
                .log("kind", kind.as_str()),
            EventPayload::ApprovalRequested {
                approval_id,
                call_id,
                detail,
            } => new("approval.requested", LogLevel::Info)
                .log("approval_id", approval_id.as_str())
                .log("call_id", call_id.as_str())
                .log("kind", servo_agent_plugin_sdk::ESCALATION_KIND)
                .content(Some("detail"), None, || serde_json::to_string(detail).ok()),
            EventPayload::ApprovalResolved {
                approval_id,
                decision,
                by,
            } => new("approval.resolved", LogLevel::Info)
                .log("approval_id", approval_id.as_str())
                .log("decision", decision.as_str())
                .log("by", by.as_str()),
            EventPayload::PermissionRequested {
                permission_id,
                call_id,
                line,
                items,
                unreadable,
                rerun,
                agent,
                shell,
                view,
            } => new("permission.requested", LogLevel::Info)
                .log("permission_id", permission_id.as_str())
                .log("call_id", call_id.as_ref().map(CallId::as_str))
                .log("agent", agent.as_ref().map(|agent| agent.id.as_str()))
                .log("shell", shell.as_ref().map(|shell| shell.name.as_str()))
                .log("view", view.as_ref().map(|view| view.server.as_str()))
                .log("items", items.len() as u64)
                .log("unreadable", unreadable.is_some().then_some(true))
                .log("rerun", rerun.then_some(true))
                .content(Some("line"), None, || line.as_str())
                .content(Some("detail"), None, || serde_json::to_string(items).ok()),
            EventPayload::PermissionResolved {
                permission_id,
                answer,
                by,
                reason,
                keyed: _,
            } => new("permission.resolved", LogLevel::Info)
                .log("permission_id", permission_id.as_str())
                .log("answer", answer.as_str())
                .log("by", by.as_str())
                .content(Some("reason"), None, || reason.as_deref()),
            EventPayload::PermissionRemembered {
                kind,
                pattern,
                access,
            } => new("permission.remembered", LogLevel::Info)
                .log("kind", kind.as_str())
                .log("access", access.map(PermissionAccess::as_str))
                .content(Some("pattern"), None, || pattern.as_str()),
            EventPayload::PermissionForgotten {
                kind,
                pattern,
                access,
            } => new("permission.forgotten", LogLevel::Info)
                .log("kind", kind.map(PermissionKind::as_str))
                .log("access", access.map(PermissionAccess::as_str))
                .content(Some("pattern"), None, || pattern.as_deref()),
            EventPayload::PermissionModeChanged { mode } => {
                new("permission.mode_changed", LogLevel::Info).log("mode", mode.as_str())
            }
            EventPayload::BudgetChanged { cost_micros } => {
                new("budget.changed", LogLevel::Info).log("cost_micros", *cost_micros)
            }
            EventPayload::QuestionRequested {
                question_id,
                call_id,
                question,
                title,
                choices,
                multiple,
                agent,
                ..
            } => new("question.requested", LogLevel::Info)
                .log("question_id", question_id.as_str())
                .log("call_id", call_id.as_str())
                .log("agent", agent.as_ref().map(|agent| agent.id.as_str()))
                .log("multiple", multiple.then_some(true))
                .content(Some("question"), None, || question.as_str())
                .content(Some("title"), None, || title.as_deref())
                .content(Some("choices"), None, || {
                    (!choices.is_empty()).then(|| choices.join("\n"))
                }),
            EventPayload::QuestionAnswered {
                msg_id,
                question_id,
                said,
            } => new("question.answered", LogLevel::Info)
                .log("msg_id", msg_id.as_str())
                .log("question_id", question_id.as_str())
                .log("chars", said.content.chars().count() as u64)
                .content(
                    Some("content"),
                    Some("servo.content.question_answer"),
                    || said.content.as_str(),
                ),
            EventPayload::QuestionResolved {
                question_id,
                outcome,
                ..
            } => new("question.resolved", LogLevel::Info)
                .log("question_id", question_id.as_str())
                .log("outcome", outcome.as_str()),
            EventPayload::SteerRefused { turn_id } => {
                new("steer.refused", LogLevel::Info).log("turn_id", turn_id.as_str())
            }
            EventPayload::HookCompleted {
                event,
                handler,
                outcome,
                duration_ms,
                reason,
            } => new("hook.completed", LogLevel::Info)
                .log("event", event.as_str())
                .log("handler", handler.as_str())
                .log("outcome", outcome.as_str())
                .log("duration_ms", *duration_ms)
                .content(Some("reason"), None, || reason.as_deref()),
            EventPayload::McpElicitationRequested {
                server,
                request_id,
                mode,
                message,
            } => new("mcp.elicitation.requested", LogLevel::Info)
                .log("server", server.as_str())
                .log("request_id", request_id.as_str())
                .log("mode", mode.as_str())
                .content(Some("message"), None, || message.as_str()),
            EventPayload::McpElicitationResolved {
                server,
                request_id,
                mode,
                action,
                source,
                reason,
            } => new("mcp.elicitation.resolved", LogLevel::Info)
                .log("server", server.as_str())
                .log("request_id", request_id.as_str())
                .log("mode", mode.as_str())
                .log("action", action.as_str())
                .log("source", source.as_str())
                .content(Some("reason"), None, || reason.as_deref()),
            EventPayload::Notice { kind, message, .. } => new("session.notice", LogLevel::Info)
                .log("kind", kind.as_str())
                .content(Some("message"), None, || message.as_str()),
            EventPayload::Warning {
                code,
                message,
                hint,
            } => new("warning", LogLevel::Warn)
                .log("code", code.as_str())
                .content(Some("message"), Some("servo.content.message"), || {
                    message.as_str()
                })
                .content(Some("hint"), None, || hint.as_deref()),
            EventPayload::RunResult { result } => new("run.result", LogLevel::Info)
                .log("valid", result.valid)
                .log("error_count", result.errors.len() as u64),
            EventPayload::RunStarted { terms } => new("run.started", LogLevel::Info)
                .log("max_requests", terms.limits.requests)
                .log("max_tokens", terms.limits.tokens)
                .log("max_cost_micros", terms.limits.cost_micros)
                .log("max_time_ms", terms.max_time_ms)
                .log("output_schema", terms.output_schema.is_some()),
            EventPayload::RunEnded {
                turn_id,
                reason,
                stopped_by,
                result,
            } => {
                let (level, outcome) = ending(*reason);
                new("run.ended", level)
                    .log("turn_id", turn_id.as_ref().map(TurnId::as_str))
                    .log("outcome", outcome)
                    .log(
                        "plugin",
                        stopped_by.as_ref().map(|stopped| stopped.plugin.as_str()),
                    )
                    .content(Some("reason"), None, || {
                        stopped_by.as_ref().map(|stopped| stopped.reason.as_str())
                    })
                    .log("valid", result.as_ref().map(|result| result.valid))
            }
            _ => return None,
        };
        Some(observation)
    }
}

/// How much the end of a turn or of a run matters, and what it is called.
fn ending(reason: TurnReason) -> (LogLevel, &'static str) {
    match reason {
        TurnReason::Completed => (LogLevel::Info, "completed"),
        TurnReason::Interrupted => (LogLevel::Warn, "interrupted"),
        TurnReason::Stopped => (LogLevel::Warn, "stopped"),
        TurnReason::Error => (LogLevel::Error, "error"),
        _ => (LogLevel::Warn, "unknown"),
    }
}

/// The texts of a message, without the files in it.
fn texts(content: &[ContentPart]) -> Vec<&str> {
    let texts = content.iter().filter_map(|part| match part {
        ContentPart::Text { text } => Some(text.as_str()),
        _ => None,
    });
    texts.collect()
}

/// An exit that did not succeed is an error.
fn exit_level(failed: bool) -> LogLevel {
    if failed {
        LogLevel::Error
    } else {
        LogLevel::Info
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::every_event;
