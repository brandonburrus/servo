//! Models that a plugin answers for.
//!
//! An entry of the owner's config names the plugin's `api`. Servo writes down the whole request
//! in a form of its own, which the log has the hash of, and the program sends it on and hands
//! back the answer piece by piece. One that speaks a format of Servo's is only asked where each
//! request goes, so that the plugin can sign in.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures::stream::{self, BoxStream, StreamExt as _};
use serde_json::{Map, Value, json};
use servo_agent_core::{
    ChatCompletionsFactory, GenerateContentFactory, InteractionsFactory, MessagesFactory,
    ResponsesFactory,
};
use servo_agent_plugin_sdk::json::sorted;
use servo_agent_plugin_sdk::protocol::plugins::{
    AskProvider, CANCEL, ConnectProvider, ListProviderModels, OfferedProvider, ProviderAt,
    ProviderEnd, ProviderMessage, ProviderPart, ProviderProblem, ProviderRequest, ProviderSaid,
    ProviderTold, ProviderTool, ProviderUsage,
};
use servo_agent_plugin_sdk::protocol::{
    AssistantBlock, CallId, ContentPart, FinishReason, Message, ModelDelta, ModelRequest,
    ProviderOpaque, ReasoningDelta, ReasoningEffort, TextDelta, Usage,
};
use servo_agent_plugin_sdk::{
    Error, ListedModel, ModelListFormat, Provider, ProviderEndpoint, ProviderError,
    ProviderFactory, Registry, Result, WireRequest,
};
use tokio::sync::mpsc as tasks;
use tokio_util::sync::CancellationToken;

use super::program::Running;
use super::{Held, locked};

/// Bumped with any change to the bytes that [`encode`] makes.
const ENCODER_VERSION: u32 = 1;

/// The formats that a plugin can have Servo speak for it.
fn formats() -> [Arc<dyn ProviderFactory>; 5] {
    [
        Arc::new(ChatCompletionsFactory),
        Arc::new(ResponsesFactory),
        Arc::new(MessagesFactory),
        Arc::new(GenerateContentFactory),
        Arc::new(InteractionsFactory),
    ]
}

/// Offer what `held` answers for.
pub(super) fn register(
    registry: &mut Registry,
    held: &Arc<Held>,
    offered: &[OfferedProvider],
) -> Result<()> {
    for offered in offered {
        let api = &offered.api;
        let is_name =
            |it: char| it.is_ascii_lowercase() || it.is_ascii_digit() || "-_".contains(it);
        if api.is_empty() || !api.chars().all(is_name) {
            return Err(held.fail(format!(
                "has a provider with the api {api:?}, and one has lower-case letters, digits, \
                 hyphens, and underscores"
            )));
        }
        let ours = formats();
        if ours.iter().any(|it| it.api() == api) {
            return Err(held.fail(format!(
                "cannot have a provider with the api {api}, which is one of Servo's"
            )));
        }
        let speaks = match &offered.speaks {
            None => None,
            Some(named) => match ours.iter().find(|it| it.api() == named) {
                Some(found) => Some(Arc::clone(found)),
                None => {
                    let known: Vec<&str> = ours.iter().map(|it| it.api()).collect();
                    return Err(held.fail(format!(
                        "has a provider that speaks {named:?}, and Servo speaks {}",
                        known.join(", ")
                    )));
                }
            },
        };
        registry.provider(Arc::new(Factory {
            line: Line {
                held: Arc::downgrade(held),
                api: api.clone(),
            },
            speaks,
            lists: offered.lists,
        }));
    }
    Ok(())
}

/// The way to the program for one of its providers.
#[derive(Clone)]
struct Line {
    held: Weak<Held>,
    api: String,
}

/// A call that the program is told about when nobody waits for it any more.
struct Call {
    held: Arc<Held>,
    running: Arc<Running>,
    number: u64,
    is_over: bool,
}

impl Drop for Call {
    fn drop(&mut self) {
        locked(&self.held.answers).remove(&self.number);
        if !self.is_over {
            self.running.tell(CANCEL, &json!({"call": self.number}));
        }
    }
}

impl Line {
    fn begin(&self) -> Result<Call> {
        let gone = || Error::Other(format!("the plugin with the provider {} is gone", self.api));
        let held = self.held.upgrade().ok_or_else(gone)?;
        let running = held.running().ok_or_else(|| held.fail("is not running"))?;
        Ok(Call {
            number: held.link.number(),
            running,
            held,
            is_over: false,
        })
    }

    /// Where the next request goes, and how it is signed in.
    async fn connect(&self, endpoint: &ProviderEndpoint) -> Result<ProviderEndpoint> {
        let mut call = self.begin()?;
        let mut ask = ConnectProvider::default();
        ask.call = call.number;
        ask.api.clone_from(&self.api);
        ask.at = at(endpoint);
        let said = call.running.call(&ask).await;
        call.is_over = true;
        let said = said?;
        let mut there = endpoint.clone();
        there.base_url = said.base_url.or(there.base_url);
        there.api_key = said.api_key.or(there.api_key);
        there.headers.extend(said.headers);
        if there.base_url.as_ref().is_none_or(String::is_empty) {
            return Err(call.held.fail(format!(
                "does not say where its provider {} is, and the config has no base_url for it",
                self.api
            )));
        }
        Ok(there)
    }
}

fn at(endpoint: &ProviderEndpoint) -> ProviderAt {
    let mut at = ProviderAt::default();
    at.base_url = endpoint.base_url.clone().filter(|url| !url.is_empty());
    at.api_key = endpoint.api_key.clone().filter(|key| !key.is_empty());
    at.headers.clone_from(&endpoint.headers);
    at
}

struct Factory {
    line: Line,
    /// The format of Servo's that it speaks.
    speaks: Option<Arc<dyn ProviderFactory>>,
    lists: bool,
}

#[async_trait]
impl ProviderFactory for Factory {
    fn api(&self) -> &str {
        &self.line.api
    }

    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>> {
        let (line, endpoint, model) = (self.line.clone(), endpoint.clone(), model.to_owned());
        Ok(match &self.speaks {
            Some(format) => Arc::new(SignedIn {
                ours: format.create(&endpoint, &model)?,
                format: Arc::clone(format),
                line,
                endpoint,
                model,
            }),
            None => Arc::new(Whole {
                line,
                endpoint,
                model,
            }),
        })
    }

    fn known_encoder_version(&self) -> Option<u32> {
        match &self.speaks {
            Some(format) => format.known_encoder_version(),
            None => Some(ENCODER_VERSION),
        }
    }

    fn accepts_reasoning_effort(&self, effort: &ReasoningEffort) -> Result<()> {
        match &self.speaks {
            Some(format) => format.accepts_reasoning_effort(effort),
            None => Ok(()),
        }
    }

    async fn list_models(
        &self,
        endpoint: &ProviderEndpoint,
        format: ModelListFormat,
    ) -> Result<Option<Vec<ListedModel>>> {
        if !self.lists {
            return match &self.speaks {
                Some(ours) => {
                    let there = self.line.connect(endpoint).await?;
                    ours.list_models(&there, format).await
                }
                None => Ok(None),
            };
        }
        let mut call = self.line.begin()?;
        let mut ask = ListProviderModels::default();
        ask.call = call.number;
        ask.api.clone_from(&self.line.api);
        ask.at = at(endpoint);
        let said = call.running.call(&ask).await;
        call.is_over = true;
        let models = said?.models.into_iter().map(|model| {
            let efforts = model
                .efforts
                .map(|all| all.iter().map(|it| it.parse()).collect::<Result<_, _>>())
                .transpose()?;
            Ok(ListedModel::new(model.id)
                .with_name(model.name)
                .with_context_window(model.context_window)
                .with_max_output_tokens(model.max_output_tokens)
                .with_efforts(efforts)
                .with_image_input(model.images))
        });
        models.collect::<Result<_>>().map(Some)
    }
}

/// A provider in one of Servo's formats, which the plugin signs in to.
struct SignedIn {
    /// Encodes, which depends on no address and no key.
    ours: Arc<dyn Provider>,
    format: Arc<dyn ProviderFactory>,
    line: Line,
    endpoint: ProviderEndpoint,
    model: String,
}

#[async_trait]
impl Provider for SignedIn {
    fn id(&self) -> &str {
        &self.line.api
    }

    fn encode(&self, req: &ModelRequest) -> Result<WireRequest> {
        self.ours.encode(req)
    }

    fn encoder_version(&self) -> u32 {
        self.ours.encoder_version()
    }

    fn accepts_reasoning_effort(&self, effort: &ReasoningEffort) -> Result<()> {
        self.ours.accepts_reasoning_effort(effort)
    }

    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let there = cancel.run_until_cancelled(self.line.connect(&self.endpoint));
        let there = there.await.unwrap_or_else(|| Err(cancelled()))?;
        let provider = self.format.create(&there, &self.model)?;
        provider.send(wire, cancel).await
    }
}

fn cancelled() -> Error {
    Error::Other("request cancelled".to_owned())
}

/// A provider that the plugin sends each request to.
struct Whole {
    line: Line,
    endpoint: ProviderEndpoint,
    model: String,
}

#[async_trait]
impl Provider for Whole {
    fn id(&self) -> &str {
        &self.line.api
    }

    fn encode(&self, req: &ModelRequest) -> Result<WireRequest> {
        let request = encode(&self.model, &self.endpoint.extra_body, req)?;
        // The address is not in it.
        let body = serde_json::to_vec(&request).map_err(|error| {
            Error::Invalid(format!("the request could not be encoded: {error}"))
        })?;
        Ok(WireRequest::new(body).with_stream(true))
    }

    fn encoder_version(&self) -> u32 {
        ENCODER_VERSION
    }

    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let request: ProviderRequest = serde_json::from_slice(&wire.body)
            .map_err(|error| Error::Invalid(format!("the request could not be read: {error}")))?;
        let call = self.line.begin()?;
        let mut ask = AskProvider::default();
        ask.call = call.number;
        ask.api.clone_from(&self.line.api);
        ask.at = at(&self.endpoint);
        ask.request = request;
        let (tell, parts) = tasks::unbounded_channel();
        locked(&call.held.answers).insert(call.number, tell);
        let running = Arc::clone(&call.running);
        let answer = Box::pin(async move { running.call(&ask).await });
        let reply = Reply {
            call,
            parts,
            answer,
            cancel,
            calls: 0,
            ready: VecDeque::new(),
            is_over: false,
        };
        Ok(stream::unfold(reply, Reply::next).boxed())
    }
}

/// An answer that comes in.
struct Reply {
    call: Call,
    parts: tasks::UnboundedReceiver<ProviderPart>,
    answer: Pin<Box<dyn Future<Output = Result<ProviderSaid>> + Send>>,
    cancel: CancellationToken,
    /// How many calls of tools it has so far.
    calls: u32,
    ready: VecDeque<Result<ModelDelta>>,
    is_over: bool,
}

impl Reply {
    async fn next(mut self) -> Option<(Result<ModelDelta>, Self)> {
        loop {
            if let Some(ready) = self.ready.pop_front() {
                return Some((ready, self));
            }
            if self.is_over {
                return None;
            }
            tokio::select! {
                // What it said before it was done comes first.
                biased;
                () = self.cancel.cancelled() => {
                    self.is_over = true;
                    self.ready.push_back(Err(cancelled()));
                }
                Some(part) = self.parts.recv() => {
                    let delta = self.delta(part);
                    self.ready.push_back(delta);
                }
                said = &mut self.answer => {
                    self.call.is_over = true;
                    self.is_over = true;
                    // What came while this looked at the answer is before it all the same.
                    while let Ok(part) = self.parts.try_recv() {
                        let delta = self.delta(part);
                        self.ready.push_back(delta);
                    }
                    self.ready.push_back(said.and_then(|said| self.finish(said)));
                }
            }
        }
    }

    fn delta(&mut self, part: ProviderPart) -> Result<ModelDelta> {
        let kept = |keep: Option<Value>| keep.map(ProviderOpaque::new);
        Ok(match part {
            ProviderPart::Text { text, keep } => {
                ModelDelta::Text(TextDelta::new(text).with_opaque(kept(keep)))
            }
            ProviderPart::Thinking { text, keep } => {
                ModelDelta::Reasoning(ReasoningDelta::new(text).with_opaque(kept(keep)))
            }
            ProviderPart::Call {
                id,
                name,
                arguments,
                keep,
            } => {
                let index = self.calls;
                self.calls += 1;
                ModelDelta::ToolCall {
                    index,
                    id: Some(CallId::new(id)),
                    name: Some(name),
                    arguments: Some(arguments),
                    opaque: kept(keep),
                }
            }
            _ => {
                return Err(Error::Invalid(
                    "a model of a plugin answered with something else than text and calls"
                        .to_owned(),
                ));
            }
        })
    }

    fn finish(&self, said: ProviderSaid) -> Result<ModelDelta> {
        if let Some(problem) = said.problem {
            return Err(problem_of(problem).into());
        }
        let reason = match said.end {
            ProviderEnd::Length => FinishReason::LENGTH,
            ProviderEnd::Refused => FinishReason::REFUSAL,
            _ if self.calls > 0 => FinishReason::TOOL_CALLS,
            _ => FinishReason::STOP,
        };
        Ok(ModelDelta::Finish {
            finish_reason: FinishReason::new(reason),
            usage: usage_of(&said.usage),
        })
    }
}

fn usage_of(said: &ProviderUsage) -> Usage {
    let mut usage = Usage::new(said.input, said.output, said.cached, said.cache_written);
    usage.reasoning_tokens = said.thinking;
    usage.charged_nano_usd = said.cost_micros.map(|cost| cost.saturating_mul(1000));
    usage
}

fn problem_of(problem: ProviderProblem) -> ProviderError {
    match (problem.status, problem.code) {
        (Some(status), code) => ProviderError::Status {
            status,
            message: problem.message,
            retry_after_ms: problem.retry_after_s.map(|wait| wait.saturating_mul(1000)),
            error_type: None,
            code,
            param: None,
        },
        (None, Some(code)) => ProviderError::Refused {
            code,
            message: problem.message,
        },
        (None, None) => ProviderError::Stream(problem.message),
    }
}

/// `req` for `model`, as the program reads it. The same request always comes out the same.
fn encode(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<ProviderRequest> {
    // What Servo says itself is told from the words of the owner.
    let req = &req.with_harness_tags();
    let mut request = ProviderRequest::default();
    model.clone_into(&mut request.model);
    request.system.clone_from(&req.system_prompt);
    let effort = req.reasoning_effort.as_ref();
    request.effort = effort.map(|effort| effort.as_str().to_owned());
    request.max_output_tokens = req.max_output_tokens;
    request.tools = req
        .tools
        .iter()
        .map(|tool| {
            let mut offered = ProviderTool::default();
            offered.name.clone_from(&tool.function.name);
            offered.about.clone_from(&tool.function.description);
            offered.input = tool.function.parameters.clone();
            offered
        })
        .collect();
    let mut settings: BTreeMap<String, Value> = BTreeMap::new();
    for (name, value) in extra_body.iter().chain(&req.params) {
        match name.as_str() {
            // It always streams, and a reply can have several calls.
            "stream" | "parallel_tool_calls" => {}
            "tool_choice" if value == "auto" => {}
            "response_format" if value["type"] == "text" => {}
            "response_format" if value["type"] == "json_schema" => {
                request.schema = Some(sorted(value["json_schema"]["schema"].clone()));
            }
            _ if value.is_null() => {}
            _ => {
                settings.insert(name.clone(), sorted(value.clone()));
            }
        }
    }
    request.settings = settings.into_iter().collect();
    let messages = req.messages.iter().map(|message| said(message, req));
    request.messages = messages.collect::<Result<_>>()?;
    Ok(request)
}

fn said(message: &Message, req: &ModelRequest) -> Result<ProviderMessage> {
    let text = |text: &str| ProviderPart::Text {
        text: text.to_owned(),
        keep: None,
    };
    let unknown = || {
        Error::Invalid("a provider of a plugin cannot be given a message of this kind".to_owned())
    };
    let mut out = ProviderMessage::default();
    "user".clone_into(&mut out.role);
    match message {
        Message::User { content, .. } | Message::Outside { content, .. } => {
            out.parts = parts(content, req)?;
        }
        Message::Developer { content } | Message::Report { content } => {
            out.parts.push(text(content));
        }
        Message::Assistant { blocks, .. } => {
            "assistant".clone_into(&mut out.role);
            let kept = |kept: &Option<ProviderOpaque>| kept.as_ref().map(|it| it.value().clone());
            for block in blocks {
                out.parts.push(match block {
                    AssistantBlock::Text(block) => ProviderPart::Text {
                        text: block.text.clone(),
                        keep: kept(&block.opaque),
                    },
                    AssistantBlock::Reasoning(block) => ProviderPart::Thinking {
                        text: block.text.clone(),
                        keep: kept(&block.opaque),
                    },
                    AssistantBlock::ToolCall(call) => ProviderPart::Call {
                        id: call.call_id.to_string(),
                        name: call.name.clone(),
                        arguments: call.arguments_raw.clone(),
                        keep: kept(&call.opaque),
                    },
                    _ => return Err(unknown()),
                });
            }
        }
        Message::Tool {
            tool_call_id,
            content,
            is_error,
            ..
        } => {
            "tool".clone_into(&mut out.role);
            out.call = Some(tool_call_id.to_string());
            out.failed = *is_error;
            out.parts = parts(content, req)?;
        }
        _ => return Err(unknown()),
    }
    Ok(out)
}

fn parts(content: &[ContentPart], req: &ModelRequest) -> Result<Vec<ProviderPart>> {
    let part = |part: &ContentPart| {
        let (media_type, blob, name) = match part {
            ContentPart::Text { text } => {
                return Ok(ProviderPart::Text {
                    text: text.clone(),
                    keep: None,
                });
            }
            ContentPart::Image {
                media_type,
                blob,
                name,
            } => (media_type, blob, name.as_deref().unwrap_or("image")),
            ContentPart::Document {
                media_type,
                blob,
                name,
            }
            | ContentPart::Audio {
                media_type,
                blob,
                name,
            } => (media_type, blob, name.as_str()),
            _ => {
                return Err(Error::Invalid(
                    "a provider of a plugin cannot be given an attachment of this kind".to_owned(),
                ));
            }
        };
        let bytes = req.media.get(blob).ok_or_else(|| {
            Error::Invalid(format!("the contents of {name} were not in the request"))
        })?;
        Ok(ProviderPart::File {
            media_type: media_type.clone(),
            name: name.to_owned(),
            data: STANDARD.encode(bytes),
        })
    };
    content.iter().map(part).collect()
}

/// Hand a piece of an answer to whoever waits for it.
pub(super) fn told(held: &Held, told: Value) {
    let Ok(told) = serde_json::from_value::<ProviderTold>(told) else {
        return;
    };
    let answers = locked(&held.answers);
    if let (Some(answer), Some(part)) = (answers.get(&told.call), told.part) {
        let _ = answer.send(part);
    }
}

#[cfg(test)]
mod tests;
