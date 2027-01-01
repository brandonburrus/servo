//! Reading a runtime's events as one reply.

use std::collections::{BTreeSet, HashMap, VecDeque};

use serde_json::Value;
use servo_agent_plugin_sdk::protocol::{
    CallId, ErrorKind, FinishReason, ModelDelta, ReasoningDelta, Routed, ServedBy, TextDelta, Usage,
};
use servo_agent_plugin_sdk::{ApiError, Error};

use crate::body::{AUTO, Call, FUSION};
use crate::runtime::signed_out;
use copilot_sdk::types::SessionEvent;

/// One AI credit is a cent, and the runtime counts in billionths of a credit.
const NANO_CREDITS_PER_NANO_USD: f64 = 100.0;

/// How a reply ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    /// It wants commands run.
    Calls,
    /// It is the turn's last.
    Answer,
}

/// What an event came to.
#[derive(Debug)]
pub(crate) enum Step {
    /// The reply goes on.
    On,
    /// The runtime waits for the result of `call`, which it names `request`.
    Asked {
        call: Call,
        request: String,
    },
    Over(End),
    Failed(Error),
}

/// The reply being read.
#[derive(Debug, Default)]
pub(crate) struct Reply {
    /// The tools a call may name.
    tools: BTreeSet<String>,
    /// What was given to Servo as the answer.
    pub(crate) text: String,
    pub(crate) calls: Vec<Call>,
    /// How much of each message has been given out as it streamed, by its id.
    streamed: HashMap<String, usize>,
    /// The last whole answer of a Fusion step that was shown as thinking only.
    staged: Option<String>,
    /// What each step of a Fusion turn answered, by its id.
    steps: HashMap<String, String>,
    usage: Usage,
    finish: Option<String>,
    served: Option<String>,
    /// What was asked to choose the models that answer, so that one of another name is what
    /// was asked for.
    router: Option<&'static str>,
    /// Whether it could not choose, so that the runtime did.
    pub(crate) fell_back: bool,
    /// The models it used, each once.
    used: Vec<String>,
    /// Billionths of a credit that this reply was charged, when any call said.
    credits: Option<f64>,
}

/// Whether `event` is a sub-agent's and not the conversation's own.
fn is_agents(event: &SessionEvent) -> bool {
    event.agent_id.as_deref().is_some_and(|id| !id.is_empty())
}

impl Reply {
    pub(crate) fn new(tools: BTreeSet<String>, router: Option<&'static str>) -> Self {
        Self {
            tools,
            router,
            ..Self::default()
        }
    }

    /// Read `event`, adding what it says to `out`. `turn_credits` is what the turn has
    /// been charged so far, over all of its replies.
    pub(crate) fn take(
        &mut self,
        event: &SessionEvent,
        turn_credits: &mut f64,
        out: &mut VecDeque<ModelDelta>,
    ) -> Step {
        let data = &event.data;
        match event.event_type.as_str() {
            "assistant.usage" => self.count(event, turn_credits),
            // Wherever it comes from, the runtime waits for its answer.
            "external_tool.requested" => return asked(data),
            "session.error" => return Step::Failed(failure(data)),
            "session.idle" => return self.idle(out),
            _ if is_agents(event) => {}
            "assistant.reasoning_delta" => think(out, text_of(data, "deltaContent")),
            "assistant.message_delta" if is_staged(data) => {
                think(out, text_of(data, "deltaContent"));
            }
            "assistant.message_delta" => {
                let piece = text_of(data, "deltaContent");
                let id = text_of(data, "messageId").to_owned();
                *self.streamed.entry(id).or_default() += piece.len();
                self.say(out, piece);
            }
            "assistant.message" => return self.message(data, out),
            "session.fusion_resolved" => {
                let pattern = text_of(data, "pattern");
                out.push_back(notice(strategy(pattern, text_of(data, "hint")), Vec::new()));
                out.extend(picked(pattern, data));
                // The other patterns tell of each step as it starts.
                if pattern == "single" {
                    self.uses(text_of(data, "primaryModel"));
                }
            }
            "session.fusion_route_failed" => {
                self.router = None;
                self.fell_back = true;
                let model = text_of(data, "fallbackModel");
                let message = format!("Fusion could not choose a model, so {model} answers");
                out.push_back(notice(message, vec![model.to_owned()]));
            }
            "assistant.fusion_phase_started" => {
                let model = text_of(data, "model");
                self.uses(model);
                let kind = text_of(data, "phaseKind");
                think(out, &format!("\n\n{kind}: {model}\n\n"));
            }
            "assistant.fusion_phase_completed" => {
                let content = text_of(data, "content");
                // A review is not streamed.
                if data["conversationScope"] == "review" {
                    think(out, content);
                }
                self.steps
                    .insert(text_of(data, "phaseId").to_owned(), content.to_owned());
            }
            "session.fusion_completed" => self.fused(data, turn_credits),
            _ => {}
        }
        Step::On
    }

    /// Note that the router used `model`.
    fn uses(&mut self, model: &str) {
        let known = self.used.iter().any(|used| used == model);
        if !known && !model.is_empty() && model != FUSION && model != AUTO {
            self.used.push(model.to_owned());
        }
    }

    fn say(&mut self, out: &mut VecDeque<ModelDelta>, text: &str) {
        if !text.is_empty() {
            self.text.push_str(text);
            out.push_back(ModelDelta::Text(TextDelta::new(text)));
        }
    }

    fn message(&mut self, data: &Value, out: &mut VecDeque<ModelDelta>) -> Step {
        let content = text_of(data, "content");
        if is_staged(data) {
            self.staged = Some(content.to_owned());
        } else {
            let given = self
                .streamed
                .remove(text_of(data, "messageId"))
                .unwrap_or_default();
            // What streamed is the start of the whole, so only the rest is new.
            let rest = content.get(given..).unwrap_or_default().to_owned();
            self.say(out, &rest);
        }
        for request in data["toolRequests"].as_array().into_iter().flatten() {
            let call = call_of(request, "name");
            // The runtime answers a call of a tool that does not exist by itself.
            if self.tools.contains(&call.name) {
                self.calls.push(call);
            }
        }
        // One reply can come as several messages, the last of which ends it.
        let more = match (data["chunkIndex"].as_u64(), data["chunkCount"].as_u64()) {
            (Some(index), Some(count)) => index + 1 < count,
            _ => false,
        };
        if self.calls.is_empty() || more {
            Step::On
        } else {
            Step::Over(End::Calls)
        }
    }

    fn idle(&mut self, out: &mut VecDeque<ModelDelta>) -> Step {
        // A Fusion turn states its answer once more when it is settled. Without that,
        // what its last step said is the answer.
        if self.text.is_empty()
            && let Some(staged) = self.staged.take()
        {
            self.say(out, &staged);
        }
        Step::Over(End::Answer)
    }

    fn count(&mut self, event: &SessionEvent, turn_credits: &mut f64) {
        let data = &event.data;
        if let Some(credits) = data["copilotUsage"]["totalNanoAiu"].as_f64() {
            *turn_credits += credits;
            *self.credits.get_or_insert(0.0) += credits;
        }
        if !is_agents(event) {
            // The one asked for reads better than its dated name, unless it is the router.
            let model = match text_of(data, "model") {
                "" | FUSION | AUTO => text_of(data, "responseModel"),
                model => model,
            };
            self.uses(model);
        }
        // The token counts say how large the conversation is, so they are those of the
        // call that read it last, and not of a reviewer or a helper beside it.
        if is_agents(event) || data["fusion"]["conversationScope"] == "review" {
            return;
        }
        let tokens = |name: &str| data[name].as_u64();
        self.usage = Usage::new(
            tokens("inputTokens").unwrap_or_default(),
            tokens("outputTokens").unwrap_or_default(),
            tokens("cacheReadTokens"),
            tokens("cacheWriteTokens"),
        )
        .with_reasoning_tokens(tokens("reasoningTokens"));
        self.finish = data["finishReason"].as_str().map(str::to_owned);
        self.served = data["responseModel"]
            .as_str()
            .or(data["model"].as_str())
            .map(str::to_owned);
    }

    fn fused(&mut self, data: &Value, turn_credits: &mut f64) {
        if let Some(step) = data["finalSourcePhaseId"].as_str()
            && let Some(answer) = self.steps.remove(step)
        {
            self.staged = Some(answer);
        }
        // The turn's own total is what is charged. What the single calls did not say
        // of it is added here.
        if let Some(total) = data["totalNanoAiu"].as_f64()
            && total > *turn_credits
        {
            *self.credits.get_or_insert(0.0) += total - *turn_credits;
            *turn_credits = total;
        }
    }

    /// What ends the reply for Servo, once it ended as `end`.
    pub(crate) fn finish(&self, end: End, out: &mut VecDeque<ModelDelta>) {
        for (index, call) in self.calls.iter().enumerate() {
            out.push_back(ModelDelta::ToolCall {
                index: u32::try_from(index).unwrap_or(u32::MAX),
                id: Some(CallId::from(call.id.as_str())),
                name: Some(call.name.clone()),
                arguments: Some(call.arguments.clone()),
                opaque: None,
            });
        }
        let served = match self.router {
            Some(router) => {
                let used = (!self.used.is_empty()).then(|| Routed::new(router, self.used.clone()));
                ServedBy::default().with_routed(used)
            }
            None => ServedBy::new(self.served.clone(), None, None),
        };
        if served != ServedBy::default() {
            out.push_back(ModelDelta::Served(served));
        }
        let reason = match (end, self.finish.as_deref()) {
            (End::Calls, _) => FinishReason::TOOL_CALLS,
            (End::Answer, Some(FinishReason::TOOL_CALLS) | None) => FinishReason::STOP,
            (End::Answer, Some(reason)) => reason,
        };
        let charged = self
            .credits
            .map(|credits| (credits / NANO_CREDITS_PER_NANO_USD).round() as u64);
        out.push_back(ModelDelta::Finish {
            finish_reason: FinishReason::new(reason),
            usage: self.usage.with_charged_nano_usd(charged),
        });
    }
}

/// Whether an event belongs to a step of a Fusion turn whose answer is not settled.
fn is_staged(data: &Value) -> bool {
    let fusion = &data["fusion"];
    fusion.is_object() && fusion["pattern"] != "single" && !fusion["commitId"].is_string()
}

fn think(out: &mut VecDeque<ModelDelta>, text: &str) {
    if !text.is_empty() {
        out.push_back(ModelDelta::Reasoning(ReasoningDelta::new(text)));
    }
}

fn notice(message: String, models: Vec<String>) -> ModelDelta {
    ModelDelta::Notice { message, models }
}

/// What Fusion says of how it goes about the request.
fn strategy(pattern: &str, hint: &str) -> String {
    let mut letters = pattern.chars();
    let name: String = letters
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .chain(letters)
        .collect();
    let hint = hint.trim();
    match hint.strip_prefix("Using ") {
        Some(rest) => format!("Fusion is using {rest}"),
        None if hint.is_empty() => format!("Fusion is using {name}"),
        None => format!("Fusion is using {name}: {hint}"),
    }
}

/// Which models Fusion picked for the request, and what each is for. Not every one has to
/// be used in the end.
fn picked(pattern: &str, data: &Value) -> Option<ModelDelta> {
    let of = |name: &str| data[name].as_str().filter(|model| !model.is_empty());
    let other = of("secondaryModel");
    let first = of("primaryModel")?;
    // The models of each part, and what the part is.
    let mut parts = Vec::new();
    match pattern {
        "cascade" => {
            parts.push((vec![first], " to answer"));
            let judge = of("judgeModel").or(other);
            parts.extend(judge.map(|it| (vec![it], " to check it")));
            let repair = of("repairModel").or(other);
            parts.extend(repair.map(|it| (vec![it], " to repair it if needed")));
        }
        "critique" => {
            parts.push((vec![first], " to answer"));
            let mut critics: Vec<&str> = Vec::new();
            for critic in data["critics"].as_array().into_iter().flatten() {
                let model = text_of(critic, "model");
                if !model.is_empty() && !critics.contains(&model) {
                    critics.push(model);
                }
            }
            if critics.is_empty() {
                critics.extend(other);
            }
            if !critics.is_empty() {
                parts.push((critics, " to review it"));
            }
        }
        _ => parts.push((vec![first], "")),
    }
    let said = parts
        .iter()
        .map(|(models, part)| format!("{}{part}", listed(models)));
    let said = listed(&said.collect::<Vec<_>>());
    let models = parts.iter().flat_map(|(models, _)| models);
    let models = models.map(|&model| model.to_owned()).collect();
    Some(notice(format!("Fusion picked {said}"), models))
}

/// `a`, `a and b`, or `a, b and c`.
fn listed<S: std::borrow::Borrow<str>>(items: &[S]) -> String {
    match items {
        [] => String::new(),
        [only] => only.borrow().to_owned(),
        [before @ .., last] => format!("{} and {}", before.join(", "), last.borrow()),
    }
}

fn text_of<'a>(data: &'a Value, name: &str) -> &'a str {
    data[name].as_str().unwrap_or_default()
}

fn asked(data: &Value) -> Step {
    Step::Asked {
        call: call_of(data, "toolName"),
        request: text_of(data, "requestId").to_owned(),
    }
}

fn call_of(data: &Value, name: &str) -> Call {
    Call {
        id: text_of(data, "toolCallId").to_owned(),
        name: text_of(data, name).to_owned(),
        arguments: match &data["arguments"] {
            Value::Null => "{}".to_owned(),
            Value::String(raw) => raw.clone(),
            arguments => arguments.to_string(),
        },
    }
}

/// A `session.error` as the error a built-in provider reports for the same thing.
fn failure(data: &Value) -> Error {
    let message = text_of(data, "message").to_owned();
    let kind = text_of(data, "errorType");
    let status = data["statusCode"]
        .as_u64()
        .and_then(|status| u16::try_from(status).ok());
    if kind == "authentication" {
        return signed_out(&format!(" ({message})"));
    }
    let (status, stated) = match kind {
        "quota" => (status.unwrap_or(402), Some(ErrorKind::QUOTA)),
        "context_limit" => (400, Some(ErrorKind::CONTEXT_LENGTH)),
        "rate_limit" => (429, Some(ErrorKind::RATE_LIMIT)),
        "capacity" => (status.unwrap_or(503), Some(ErrorKind::OVERLOADED)),
        "authorization" | "policy" => (status.unwrap_or(403), Some(ErrorKind::INVALID_REQUEST)),
        _ => match status {
            Some(status) => (status, None),
            None => return Error::Other(format!("GitHub Copilot failed: {message}")),
        },
    };
    let mut api_error = ApiError::default();
    api_error.kind = Some(kind.to_owned());
    api_error.code = data["errorCode"]
        .as_str()
        .or(data["providerErrorCode"].as_str())
        .map(str::to_owned);
    api_error.error_kind = stated.map(ErrorKind::new);
    Error::Status {
        status,
        message,
        retry_after_ms: data["retryAfterSeconds"]
            .as_f64()
            .map(|seconds| (seconds * 1000.0).ceil() as u64),
        api_error: Some(Box::new(api_error)),
    }
}

#[cfg(test)]
mod tests;
