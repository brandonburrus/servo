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
    CallId, CommittedPayload, ElicitationOutcome, ElicitationRequest, HookPayload, HookPoint,
    QuestionId, QuestionOutcome, QuestionReply, QuestionRequest,
};

use servo_agent_sdk::host::SessionState;

use super::owner::{Nobody, Waiting};
use super::{Approvals, Ids};
use crate::events::Emitter;
use crate::hooks::{ElicitationHandler, HookChain, Verdict};
use crate::shell::CallClocks;

/// The outcome of one owner question.
enum Asked {
    Answered(QuestionReply),
    Declined,
    /// Nobody was there to answer.
    Unattended,
    Cancelled(String),
}

/// Why a request is declined that no owner could be asked about.
const NO_OWNER: &str = "no_owner";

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

    fn no_owner() -> Self {
        Self::decline("policy", Some(NO_OWNER.to_owned()))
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
        self.emitter
            .commit(CommittedPayload::McpElicitationResolved {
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
                let _ = chain.observe(payload, None).await;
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
        let (mut receiver, mut attempt) = match self.approvals.begin_question_with_choices(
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
        self.emitter.commit(CommittedPayload::QuestionRequested {
            question_id: question_id.clone(),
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
        let request = Waiting::Question(&question_id);
        match self.approvals.wait(request, &mut receiver).await {
            Ok(Ok(
                reply @ (QuestionReply::Answered(_) | QuestionReply::AnsweredChoices { .. }),
            )) => {
                attempt.finish(QuestionOutcome::Answered);
                Asked::Answered(reply)
            }
            Ok(Err(Nobody)) => {
                attempt.finish(QuestionOutcome::Declined);
                Asked::Unattended
            }
            // A reply kind this build does not know answers nothing the server
            // asked for, so it is a decline rather than an accept.
            Ok(Ok(_)) => {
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
            Asked::Unattended => Resolution::no_owner(),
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
                Asked::Unattended => Resolution::no_owner(),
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
                // Of the whole form, optional or not: the next field would find nobody either.
                Asked::Unattended => return Err(FieldAnswer::Policy(NO_OWNER.to_owned())),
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
        let verdict = chain.observe(payload, None).await;
        match verdict {
            Verdict::Deny { reason, .. } | Verdict::Block { reason, .. } => {
                return Resolution::decline("hook", Some(reason));
            }
            _ => {}
        }
        if !self.approvals.asks_now() {
            return Resolution::no_owner();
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
        let _ = chain.observe(payload, None).await;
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
        self.emitter
            .commit(CommittedPayload::McpElicitationRequested {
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
    names.sort_unstable();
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
mod tests;
