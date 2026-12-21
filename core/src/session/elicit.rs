//! The core's reentrant MCP elicitation service.
//!
//! A server asks a client to fill a form or confirm a URL. The request is logged
//! first, offered to the `mcp_elicitation` hooks, then to the owner when one is
//! attached, and finally resolved as an owner answer, a hook decision, or the
//! no-owner policy. Every request, including one refused by policy or resolved
//! by cancellation, logs `mcp_elicitation.requested` and
//! `mcp_elicitation.resolved` and fires `mcp_elicitation_result`.

use std::sync::Arc;

use serde_json::{Map, Number, Value};
use servo_agent_sdk::{
    CallId, ElicitationOutcome, ElicitationRequest, EventPayload, HookEvent, HookPayload,
    HookPoint, QuestionId, QuestionOutcome, QuestionReply, QuestionRequest, SessionState,
};

use super::{Approvals, Ids};
use crate::events::Emitter;
use crate::hooks::{ElicitationHandler, HookChain, Verdict};
use crate::shell::CallClocks;

/// The outcome of one owner question.
enum Asked {
    Answered(QuestionReply),
    Declined,
    Cancelled(String),
}

/// The decision before it is logged and observed.
struct Resolution {
    action: &'static str,
    source: &'static str,
    content: Option<Value>,
    reason: Option<String>,
    accepted_fields: Option<Vec<String>>,
}

impl Resolution {
    fn accept(
        source: &'static str,
        content: Option<Value>,
        accepted_fields: Option<Vec<String>>,
    ) -> Self {
        Self {
            action: "accept",
            source,
            content,
            reason: None,
            accepted_fields,
        }
    }

    fn decline(source: &'static str, reason: Option<String>) -> Self {
        Self {
            action: "decline",
            source,
            content: None,
            reason,
            accepted_fields: None,
        }
    }

    fn cancel(reason: impl Into<String>) -> Self {
        Self {
            action: "cancel",
            source: "cancel",
            content: None,
            reason: Some(reason.into()),
            accepted_fields: None,
        }
    }
}

/// Resolves one pending request exactly once, even when the future is dropped
/// because the transport or session went away.
struct ResolutionGuard {
    emitter: Emitter,
    chain: HookChain,
    state: SessionState,
    server: String,
    request_id: String,
    mode: String,
    finished: bool,
}

impl ResolutionGuard {
    fn new(
        emitter: Emitter,
        chain: HookChain,
        state: SessionState,
        server: String,
        request_id: String,
        mode: String,
    ) -> Self {
        Self {
            emitter,
            chain,
            state,
            server,
            request_id,
            mode,
            finished: false,
        }
    }

    fn finish(&mut self, resolution: &Resolution) {
        if self.finished {
            return;
        }
        self.finished = true;
        let reason = resolution.reason.as_deref().map(|r| self.state.redact(r));
        self.emitter.commit(EventPayload::McpElicitationResolved {
            server: self.server.clone(),
            request_id: self.request_id.clone(),
            mode: self.mode.clone(),
            action: resolution.action.to_owned(),
            source: resolution.source.to_owned(),
            reason,
        });
    }

    fn result_payload(&self, resolution: &Resolution) -> HookPayload {
        let mut payload = HookPayload::new(HookPoint::McpElicitationResult);
        payload.server = Some(self.server.clone());
        payload.request_id = Some(self.request_id.clone());
        payload.mode = Some(self.mode.clone());
        payload.action = Some(resolution.action.to_owned());
        payload.source = Some(resolution.source.to_owned());
        if let Some(fields) = &resolution.accepted_fields {
            let fields: Vec<String> = fields.iter().map(|f| self.state.redact(f)).collect();
            if !fields.is_empty() {
                payload.accepted_fields = Some(fields);
            }
        }
        payload
    }
}

impl Drop for ResolutionGuard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let resolution = Resolution::cancel("cancelled");
        self.finish(&resolution);
        let payload = self.result_payload(&resolution);
        let chain = self.chain.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let payload = chain.with_common(&payload);
                let _ = chain
                    .run_payload(
                        HookEvent::Observed { payload: &payload },
                        payload.clone(),
                        None,
                    )
                    .await;
            });
        }
    }
}

/// The session's elicitation service, held by the hook chain.
pub(crate) struct ElicitationService {
    approvals: Arc<Approvals>,
    call_clocks: Arc<CallClocks>,
    emitter: Emitter,
    ids: Ids,
    state: SessionState,
}

impl ElicitationService {
    pub(crate) fn new(
        approvals: Arc<Approvals>,
        call_clocks: Arc<CallClocks>,
        emitter: Emitter,
        ids: Ids,
        state: SessionState,
    ) -> Self {
        Self {
            approvals,
            call_clocks,
            emitter,
            ids,
            state,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn ask(
        &self,
        call_id: &CallId,
        title: &str,
        question: &str,
        choices: Vec<String>,
        allow_blank: bool,
    ) -> Asked {
        let request = match QuestionRequest::new(question)
            .with_title(title)
            .with_choices(choices, false)
            .with_allow_blank(allow_blank)
            .validate()
        {
            Ok(request) => request,
            Err(error) => {
                return Asked::Cancelled(format!("the request could not be shown: {error}"));
            }
        };
        let question_id = QuestionId::new(self.ids.next("q"));
        let _pauses = self.call_clocks.pause_all();
        let (receiver, mut attempt) = match self.approvals.begin_question_with_choices(
            question_id.clone(),
            call_id.clone(),
            request.choices.clone(),
            false,
            request.allow_blank,
            self.emitter.clone(),
            None,
        ) {
            Ok(pair) => pair,
            Err(error) => {
                return Asked::Cancelled(format!("the question could not be recorded: {error}"));
            }
        };
        if self.emitter.failure().is_some() {
            return Asked::Cancelled("the session log cannot record a question".to_owned());
        }
        self.emitter.commit(EventPayload::QuestionRequested {
            question_id,
            call_id: call_id.clone(),
            question: request.question,
            title: request.title,
            choices: request.choices,
            multiple: request.multiple,
            allow_blank: request.allow_blank,
        });
        if self.emitter.failure().is_some() {
            return Asked::Cancelled("the session log cannot record a question".to_owned());
        }
        attempt.mark_requested();
        match receiver.await {
            Ok(reply @ QuestionReply::Answered(_))
            | Ok(reply @ QuestionReply::AnsweredChoices { .. }) => {
                attempt.finish(QuestionOutcome::Answered);
                Asked::Answered(reply)
            }
            Ok(QuestionReply::Declined) => {
                attempt.finish(QuestionOutcome::Declined);
                Asked::Declined
            }
            Err(_) => {
                attempt.finish(QuestionOutcome::Cancelled);
                Asked::Cancelled("the question was cancelled".to_owned())
            }
        }
    }

    async fn url_mode(
        &self,
        call_id: &CallId,
        server: &str,
        message: &str,
        url: Option<&str>,
    ) -> Resolution {
        let Some(url) = url.filter(|url| !url.trim().is_empty()) else {
            return Resolution::decline("policy", Some("missing_url".to_owned()));
        };
        let title = one_line(&format!("MCP {server} asks to open a URL"));
        let mut question = String::new();
        if !message.trim().is_empty() {
            question.push_str(message.trim());
            question.push_str("\n\n");
        }
        question.push_str(&format!("MCP server {server} asks to open:\n\n{url}"));
        let reply = self
            .ask(
                call_id,
                &title,
                &question,
                vec!["Accept".to_owned(), "Decline".to_owned()],
                false,
            )
            .await;
        match reply {
            Asked::Answered(QuestionReply::AnsweredChoices { choices, .. }) => {
                match choices.first().map(String::as_str) {
                    Some("Accept") => Resolution::accept("user", None, None),
                    Some("Decline") => Resolution::decline("user", None),
                    _ => Resolution::decline("user", None),
                }
            }
            Asked::Answered(_) => Resolution::decline("user", None),
            Asked::Declined => Resolution::decline("user", None),
            Asked::Cancelled(reason) => Resolution::cancel(reason),
        }
    }

    async fn form_mode(
        &self,
        call_id: &CallId,
        server: &str,
        message: &str,
        schema: Option<&Value>,
    ) -> Resolution {
        let fields = match parse_form(schema) {
            Ok(fields) => fields
                .into_iter()
                .map(|mut field| -> Result<FieldSpec, FormError> {
                    field.title = one_line(&self.state.redact(&field.title));
                    let redacted = self.state.redact(&field.question_hint);
                    field.question_hint = redacted.trim().to_owned();
                    if let FieldKind::Enum { choices } = &mut field.kind {
                        for (label, _) in choices.iter_mut() {
                            *label = one_line(&self.state.redact(label));
                        }
                        let mut seen = std::collections::BTreeSet::new();
                        if choices
                            .iter()
                            .any(|(label, _)| label.is_empty() || !seen.insert(label.clone()))
                        {
                            return Err(FormError::Unsupported("unsupported_schema".to_owned()));
                        }
                    }
                    Ok(field)
                })
                .collect::<Result<Vec<_>, _>>(),
            Err(FormError::Invalid(reason)) | Err(FormError::Unsupported(reason)) => {
                return Resolution::decline("policy", Some(reason));
            }
        };
        let fields = match fields {
            Ok(fields) => fields,
            Err(FormError::Invalid(reason)) | Err(FormError::Unsupported(reason)) => {
                return Resolution::decline("policy", Some(reason));
            }
        };
        if fields.is_empty() {
            let title = one_line(&format!("MCP {server} requests input"));
            let question = if message.trim().is_empty() {
                format!("MCP server {server} asks you to accept this request.")
            } else {
                message.trim().to_owned()
            };
            let reply = self
                .ask(
                    call_id,
                    &title,
                    &question,
                    vec!["Accept".to_owned(), "Decline".to_owned()],
                    false,
                )
                .await;
            return match reply {
                Asked::Answered(QuestionReply::AnsweredChoices { choices, .. }) => {
                    if choices.first().map(String::as_str) == Some("Accept") {
                        Resolution::accept("user", Some(Value::Object(Map::new())), None)
                    } else {
                        Resolution::decline("user", None)
                    }
                }
                Asked::Answered(_) | Asked::Declined => Resolution::decline("user", None),
                Asked::Cancelled(reason) => Resolution::cancel(reason),
            };
        }
        let mut content = Map::new();
        let mut accepted_fields = Vec::with_capacity(fields.len());
        for field in fields {
            let answer = self.ask_field(call_id, server, message, &field).await;
            match answer {
                Ok(value) => {
                    accepted_fields.push(field.name.clone());
                    content.insert(field.name, value);
                }
                Err(FieldAnswer::Decline(_)) if !field.required => continue,
                Err(FieldAnswer::Decline(reason)) => return Resolution::decline("user", reason),
                Err(FieldAnswer::Policy(reason)) => {
                    return Resolution::decline("policy", Some(reason));
                }
                Err(FieldAnswer::Cancel(reason)) => return Resolution::cancel(reason),
            }
        }
        Resolution::accept("user", Some(Value::Object(content)), Some(accepted_fields))
    }

    async fn ask_field(
        &self,
        call_id: &CallId,
        server: &str,
        message: &str,
        field: &FieldSpec,
    ) -> std::result::Result<Value, FieldAnswer> {
        let title = field.title.clone();
        let base_question = field_question(server, message, field);
        for attempt in 0..3 {
            let question = if attempt == 0 {
                base_question.clone()
            } else {
                format!("That answer was not valid for this field. Try again.\n\n{base_question}")
            };
            let choices = field.choices();
            let reply = self
                .ask(call_id, &title, &question, choices, field.allow_blank())
                .await;
            match reply {
                Asked::Declined => return Err(FieldAnswer::Decline(None)),
                Asked::Cancelled(reason) => return Err(FieldAnswer::Cancel(reason)),
                Asked::Answered(reply) => match field.parse(reply) {
                    Some(value) => return Ok(value),
                    None => continue,
                },
            }
        }
        Err(FieldAnswer::Policy("invalid_answer".to_owned()))
    }

    async fn route(
        &self,
        chain: &HookChain,
        request: &ElicitationRequest,
        message_redacted: &str,
        url_redacted: Option<&str>,
        schema_redacted: Option<&Value>,
    ) -> Resolution {
        let mut payload = HookPayload::new(HookPoint::McpElicitation);
        payload.server = Some(request.server.clone());
        payload.request_id = Some(request.request_id.clone());
        payload.mode = Some(request.mode.clone());
        payload.message = Some(message_redacted.to_owned());
        payload.requested_schema = schema_redacted.cloned();
        payload.url = url_redacted.map(str::to_owned);
        let payload = chain.with_common(&payload);
        let verdict = chain
            .run_payload(
                HookEvent::Observed { payload: &payload },
                payload.clone(),
                None,
            )
            .await;
        match verdict {
            Verdict::Deny { reason, .. } | Verdict::Block { reason, .. } => {
                return Resolution::decline("hook", Some(reason));
            }
            _ => {}
        }
        if !self.approvals.report().asks {
            return Resolution::decline("policy", Some("no_owner".to_owned()));
        }
        match request.mode.as_str() {
            "url" => {
                self.url_mode(
                    &CallId::new(self.ids.next("elicit")),
                    &request.server,
                    message_redacted,
                    url_redacted,
                )
                .await
            }
            "form" => {
                self.form_mode(
                    &CallId::new(self.ids.next("elicit")),
                    &request.server,
                    message_redacted,
                    request.requested_schema.as_ref(),
                )
                .await
            }
            _ => Resolution::decline("policy", Some("unsupported_mode".to_owned())),
        }
    }

    async fn observe(&self, chain: &HookChain, guard: &ResolutionGuard, resolution: &Resolution) {
        let payload = guard.result_payload(resolution);
        let payload = chain.with_common(&payload);
        let _ = chain
            .run_payload(
                HookEvent::Observed { payload: &payload },
                payload.clone(),
                None,
            )
            .await;
    }
}

enum FieldAnswer {
    Decline(Option<String>),
    Policy(String),
    Cancel(String),
}

#[async_trait::async_trait]
impl ElicitationHandler for ElicitationService {
    async fn handle(&self, chain: &HookChain, request: ElicitationRequest) -> ElicitationOutcome {
        let message_redacted = self.state.redact(&request.message);
        let url_redacted = request.url.as_deref().map(|url| self.state.redact(url));
        let schema_redacted = request
            .requested_schema
            .as_ref()
            .map(|schema| redact_json(schema, &|text| self.state.redact(text)));
        self.emitter.commit(EventPayload::McpElicitationRequested {
            server: request.server.clone(),
            request_id: request.request_id.clone(),
            mode: request.mode.clone(),
            message: message_redacted.clone(),
        });
        let mut guard = ResolutionGuard::new(
            self.emitter.clone(),
            chain.clone(),
            self.state.clone(),
            request.server.clone(),
            request.request_id.clone(),
            request.mode.clone(),
        );
        let mut resolution = if self.emitter.failure().is_some() {
            Resolution::cancel("the session log cannot record the request")
        } else {
            self.route(
                chain,
                &request,
                &message_redacted,
                url_redacted.as_deref(),
                schema_redacted.as_ref(),
            )
            .await
        };
        if self.emitter.failure().is_some() {
            resolution = Resolution::cancel("the session log cannot record the answer");
        }
        guard.finish(&resolution);
        if self.emitter.failure().is_some() {
            resolution = Resolution::cancel("the session log cannot record the answer");
        }
        self.observe(chain, &guard, &resolution).await;
        if self.emitter.failure().is_some() {
            return ElicitationOutcome::cancelled(
                "cancel",
                Some("the session log cannot record the answer".to_owned()),
            );
        }
        let reason = resolution
            .reason
            .as_deref()
            .map(|reason| self.state.redact(reason));
        match resolution.action {
            "accept" => ElicitationOutcome::accepted(resolution.source, resolution.content),
            "decline" => ElicitationOutcome::declined(resolution.source, reason),
            _ => ElicitationOutcome::cancelled("cancel", reason),
        }
    }
}

fn redact_json(value: &Value, redact: &impl Fn(&str) -> String) -> Value {
    match value {
        Value::String(text) => Value::String(redact(text)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| redact_json(item, redact)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (redact(key), redact_json(value, redact)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn one_line(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(120).collect()
}

#[derive(Debug)]
enum FormError {
    Invalid(String),
    Unsupported(String),
}

struct FieldSpec {
    name: String,
    title: String,
    question_hint: String,
    kind: FieldKind,
    required: bool,
}

impl FieldSpec {
    fn allow_blank(&self) -> bool {
        matches!(&self.kind, FieldKind::String { min, .. } if min.unwrap_or(0) == 0)
    }

    fn choices(&self) -> Vec<String> {
        match &self.kind {
            FieldKind::Enum { choices, .. } => {
                choices.iter().map(|(label, _)| label.clone()).collect()
            }
            FieldKind::Boolean => vec!["true".to_owned(), "false".to_owned()],
            FieldKind::String { .. } | FieldKind::Number { .. } | FieldKind::Integer { .. } => {
                Vec::new()
            }
        }
    }

    fn parse(&self, reply: QuestionReply) -> Option<Value> {
        match &self.kind {
            FieldKind::Enum { choices, .. } => {
                let QuestionReply::AnsweredChoices {
                    choices: selected, ..
                } = reply
                else {
                    return None;
                };
                let label = selected.first()?;
                let (_, value) = choices.iter().find(|(candidate, _)| candidate == label)?;
                Some(value.clone())
            }
            FieldKind::Boolean => {
                let QuestionReply::AnsweredChoices { choices, .. } = reply else {
                    return None;
                };
                match choices.first().map(String::as_str) {
                    Some("true") => Some(Value::Bool(true)),
                    Some("false") => Some(Value::Bool(false)),
                    _ => None,
                }
            }
            FieldKind::String { min, max } => {
                let QuestionReply::Answered(answer) = reply else {
                    return None;
                };
                let length = answer.chars().count() as u64;
                if min.is_some_and(|min| length < min) || max.is_some_and(|max| length > max) {
                    return None;
                }
                Some(Value::String(answer))
            }
            FieldKind::Number { min, max } => {
                let QuestionReply::Answered(answer) = reply else {
                    return None;
                };
                let value: f64 = answer.trim().parse().ok()?;
                if !value.is_finite() {
                    return None;
                }
                if min.is_some_and(|min| value < min) || max.is_some_and(|max| value > max) {
                    return None;
                }
                Some(Value::Number(Number::from_f64(value)?))
            }
            FieldKind::Integer { min, max } => {
                let QuestionReply::Answered(answer) = reply else {
                    return None;
                };
                let value: i64 = answer.trim().parse().ok()?;
                let numeric = value as f64;
                if min.is_some_and(|min| numeric < min) || max.is_some_and(|max| numeric > max) {
                    return None;
                }
                Some(Value::Number(Number::from(value)))
            }
        }
    }
}

enum FieldKind {
    String { min: Option<u64>, max: Option<u64> },
    Number { min: Option<f64>, max: Option<f64> },
    Integer { min: Option<f64>, max: Option<f64> },
    Boolean,
    Enum { choices: Vec<(String, Value)> },
}

fn field_question(server: &str, message: &str, field: &FieldSpec) -> String {
    let detail = if field.question_hint.trim().is_empty() {
        field.name.as_str()
    } else {
        field.question_hint.as_str()
    };
    let detail = one_line(detail);
    if message.trim().is_empty() {
        format!("MCP server {server} asks for {detail}")
    } else {
        format!("{}\n\n{detail}", message.trim())
    }
}

fn parse_form(schema: Option<&Value>) -> Result<Vec<FieldSpec>, FormError> {
    let Some(schema) = schema else {
        return Ok(Vec::new());
    };
    let Value::Object(root) = schema else {
        return Err(FormError::Invalid("invalid_schema".to_owned()));
    };
    if let Some(kind) = root.get("type") {
        match kind.as_str() {
            Some("object") => {}
            _ => return Err(FormError::Unsupported("unsupported_schema".to_owned())),
        }
    }
    for unsupported in ["$ref", "oneOf", "anyOf", "allOf", "not"] {
        if root.contains_key(unsupported) {
            return Err(FormError::Unsupported("unsupported_schema".to_owned()));
        }
    }
    let required: std::collections::BTreeSet<String> = match root.get("required") {
        None => std::collections::BTreeSet::new(),
        Some(required) => {
            let Some(required) = required.as_array() else {
                return Err(FormError::Invalid("invalid_schema".to_owned()));
            };
            let Some(required) = required
                .iter()
                .map(|name| name.as_str().map(str::to_owned))
                .collect::<Option<std::collections::BTreeSet<_>>>()
            else {
                return Err(FormError::Invalid("invalid_schema".to_owned()));
            };
            required
        }
    };
    let properties = match root.get("properties") {
        None => {
            if !required.is_empty() {
                return Err(FormError::Unsupported("unsupported_schema".to_owned()));
            }
            return Ok(Vec::new());
        }
        Some(Value::Object(properties)) => properties,
        Some(_) => return Err(FormError::Invalid("invalid_schema".to_owned())),
    };
    if required.iter().any(|name| !properties.contains_key(name)) {
        return Err(FormError::Unsupported("unsupported_schema".to_owned()));
    }
    let order = root
        .get("propertyOrder")
        .and_then(Value::as_array)
        .map(|order| {
            order
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        });
    let mut names: Vec<String> = properties.keys().cloned().collect();
    if let Some(order) = order {
        let mut ordered = Vec::new();
        for name in &order {
            if let Some(index) = names.iter().position(|candidate| candidate == name) {
                ordered.push(names.remove(index));
            }
        }
        ordered.extend(names);
        names = ordered;
    }
    let mut fields = Vec::with_capacity(names.len());
    for name in names {
        let value = properties
            .get(&name)
            .expect("property name came from the map");
        let required = required.contains(&name);
        fields.push(parse_field(&name, value, required)?);
    }
    Ok(fields)
}

fn parse_field(name: &str, schema: &Value, required: bool) -> Result<FieldSpec, FormError> {
    let Value::Object(map) = schema else {
        return Err(FormError::Invalid("invalid_schema".to_owned()));
    };
    for unsupported in ["$ref", "anyOf", "allOf", "not"] {
        if map.contains_key(unsupported) {
            return Err(FormError::Unsupported("unsupported_schema".to_owned()));
        }
    }
    let title = match map.get("title") {
        Some(Value::String(title)) => one_line(title),
        Some(_) => return Err(FormError::Invalid("invalid_schema".to_owned())),
        None => one_line(name),
    };
    let title = if title.is_empty() {
        one_line(name).chars().take(80).collect()
    } else {
        title
    };
    let title = if title.is_empty() {
        "MCP field".to_owned()
    } else {
        title
    };
    let description = match map.get("description") {
        Some(Value::String(description)) => description.clone(),
        Some(_) => return Err(FormError::Invalid("invalid_schema".to_owned())),
        None => String::new(),
    };
    let kind =
        if map.contains_key("enum") || map.contains_key("enumNames") || map.contains_key("oneOf") {
            parse_enum(map)?
        } else {
            match map.get("type").and_then(Value::as_str) {
                Some("string") => FieldKind::String {
                    min: optional_u64(map, "minLength")?,
                    max: optional_u64(map, "maxLength")?,
                },
                Some("number") => FieldKind::Number {
                    min: optional_f64(map, "minimum")?,
                    max: optional_f64(map, "maximum")?,
                },
                Some("integer") => FieldKind::Integer {
                    min: optional_f64(map, "minimum")?,
                    max: optional_f64(map, "maximum")?,
                },
                Some("boolean") => FieldKind::Boolean,
                Some(_) => return Err(FormError::Unsupported("unsupported_schema".to_owned())),
                None => return Err(FormError::Unsupported("unsupported_schema".to_owned())),
            }
        };
    Ok(FieldSpec {
        name: name.to_owned(),
        title,
        question_hint: if description.trim().is_empty() {
            name.to_owned()
        } else {
            description
        },
        kind,
        required,
    })
}

fn optional_u64(map: &Map<String, Value>, key: &str) -> Result<Option<u64>, FormError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Number(number)) if number.as_u64().is_some() => Ok(number.as_u64()),
        Some(_) => Err(FormError::Invalid("invalid_schema".to_owned())),
    }
}

fn optional_f64(map: &Map<String, Value>, key: &str) -> Result<Option<f64>, FormError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Number(number)) => match number.as_f64() {
            Some(value) if value.is_finite() => Ok(Some(value)),
            _ => Err(FormError::Invalid("invalid_schema".to_owned())),
        },
        Some(_) => Err(FormError::Invalid("invalid_schema".to_owned())),
    }
}

fn parse_enum(map: &Map<String, Value>) -> Result<FieldKind, FormError> {
    if map.contains_key("enum") && map.contains_key("oneOf") {
        return Err(FormError::Unsupported("unsupported_schema".to_owned()));
    }
    let mut entries: Vec<(String, Value)> = Vec::new();
    if let Some(enum_values) = map.get("enum") {
        let Some(values) = enum_values.as_array() else {
            return Err(FormError::Invalid("invalid_schema".to_owned()));
        };
        if values.is_empty() {
            return Err(FormError::Unsupported("unsupported_schema".to_owned()));
        }
        let names = match map.get("enumNames") {
            None => None,
            Some(Value::Array(names)) => {
                if names.len() != values.len() || !names.iter().all(Value::is_string) {
                    return Err(FormError::Invalid("invalid_schema".to_owned()));
                }
                Some(
                    names
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>(),
                )
            }
            Some(_) => return Err(FormError::Invalid("invalid_schema".to_owned())),
        };
        for (index, value) in values.iter().enumerate() {
            let label = names
                .as_ref()
                .map(|names| names[index].clone())
                .unwrap_or_else(|| match value {
                    Value::String(text) => text.clone(),
                    Value::Bool(flag) => flag.to_string(),
                    Value::Number(number) => number.to_string(),
                    _ => String::new(),
                });
            let label = one_line(&label);
            if label.is_empty() {
                return Err(FormError::Unsupported("unsupported_schema".to_owned()));
            }
            if !matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_)) {
                return Err(FormError::Unsupported("unsupported_schema".to_owned()));
            }
            entries.push((label, value.clone()));
        }
    } else if let Some(one_of) = map.get("oneOf") {
        let Some(options) = one_of.as_array() else {
            return Err(FormError::Invalid("invalid_schema".to_owned()));
        };
        if options.is_empty() {
            return Err(FormError::Unsupported("unsupported_schema".to_owned()));
        }
        for option in options {
            let Value::Object(option) = option else {
                return Err(FormError::Invalid("invalid_schema".to_owned()));
            };
            let Some(constant) = option.get("const") else {
                return Err(FormError::Unsupported("unsupported_schema".to_owned()));
            };
            if !matches!(
                constant,
                Value::String(_) | Value::Number(_) | Value::Bool(_)
            ) {
                return Err(FormError::Unsupported("unsupported_schema".to_owned()));
            }
            let label = match option.get("title") {
                Some(Value::String(title)) => title.clone(),
                Some(_) => return Err(FormError::Invalid("invalid_schema".to_owned())),
                None => match constant {
                    Value::String(text) => text.clone(),
                    Value::Bool(flag) => flag.to_string(),
                    Value::Number(number) => number.to_string(),
                    _ => String::new(),
                },
            };
            let label = one_line(&label);
            if label.is_empty() {
                return Err(FormError::Unsupported("unsupported_schema".to_owned()));
            }
            entries.push((label, constant.clone()));
        }
    } else {
        return Err(FormError::Invalid("invalid_schema".to_owned()));
    }
    let mut seen = std::collections::BTreeSet::new();
    for (label, _) in &entries {
        if !seen.insert(label.clone()) {
            return Err(FormError::Unsupported("unsupported_schema".to_owned()));
        }
    }
    Ok(FieldKind::Enum { choices: entries })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use async_trait::async_trait;
    use serde_json::json;
    use servo_agent_sdk::{
        ApprovalPolicy, ApprovalReport, Event, Hook, HookOutcome, RegisteredHook,
        Result as PluginResult, SessionCtx, SessionId,
    };

    use super::*;
    use crate::EventSink;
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
        let requests = Arc::new(OwnerRequests::new(ApprovalReport {
            asks,
            headless: ApprovalPolicy::Never,
        }));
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
        ElicitationRequest {
            server: "github".to_owned(),
            request_id: "req_1".to_owned(),
            mode: "form".to_owned(),
            message: "Please answer".to_owned(),
            requested_schema: Some(schema),
            url: None,
        }
    }

    fn url_request(url: Option<&str>) -> ElicitationRequest {
        ElicitationRequest {
            server: "github".to_owned(),
            request_id: "req_1".to_owned(),
            mode: "url".to_owned(),
            message: "Open this to sign in".to_owned(),
            requested_schema: None,
            url: url.map(str::to_owned),
        }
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
    impl Hook for Fixed {
        fn point(&self) -> HookPoint {
            self.point
        }

        async fn call(&self, _: &mut HookEvent<'_>, _: &SessionCtx) -> PluginResult<HookOutcome> {
            Ok(self.outcome.clone())
        }
    }

    struct Seer {
        point: HookPoint,
        seen: Arc<Mutex<Vec<HookPayload>>>,
    }

    #[async_trait]
    impl Hook for Seer {
        fn point(&self) -> HookPoint {
            self.point
        }

        async fn call(
            &self,
            event: &mut HookEvent<'_>,
            _: &SessionCtx,
        ) -> PluginResult<HookOutcome> {
            if let HookEvent::Observed { payload } = event {
                self.seen.lock().expect("seen").push((*payload).clone());
            }
            Ok(HookOutcome::Continue)
        }
    }

    fn seer(point: HookPoint) -> (Arc<Mutex<Vec<HookPayload>>>, RegisteredHook) {
        let seen = Arc::default();
        let hook = Seer {
            point,
            seen: Arc::clone(&seen),
        };
        (seen, RegisteredHook::new("seer", Arc::new(hook)))
    }

    fn fixed(plugin: &str, point: HookPoint, outcome: HookOutcome) -> RegisteredHook {
        RegisteredHook::new(plugin, Arc::new(Fixed { point, outcome }))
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
            ElicitationRequest {
                server: "github".to_owned(),
                request_id: "req_1".to_owned(),
                mode: "form".to_owned(),
                message: "hunter2 please".to_owned(),
                requested_schema: Some(schema),
                url: None,
            },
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
}
