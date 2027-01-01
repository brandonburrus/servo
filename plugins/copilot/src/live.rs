//! The conversations a runtime holds, and one reply of one.
//!
//! The runtime keeps a conversation where the other providers' endpoints are sent the
//! whole of it each time. Servo's transcript stays the one that counts: a request whose
//! turns begin with exactly what a live conversation has seen goes on with that one, and
//! any other request, such as the first after a resume or a compaction, starts a new
//! conversation that is given the history first.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use copilot_sdk::rpc::HandlePendingToolCallRequest;
use copilot_sdk::session::Session;
use copilot_sdk::types::{
    Attachment, CapiSessionOptions, DeliveryMode, FusionTier, InfiniteSessionConfig,
    MemoryConfiguration, MessageOptions, RequestId, SessionEvent, SystemMessageConfig, Tool,
    ToolResultExpanded,
};
use copilot_sdk::{CreateSessionOptions, EventSubscription};
use futures::StreamExt as _;
use futures::stream::BoxStream;
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::protocol::ModelDelta;
use servo_agent_plugin_sdk::{CancellationToken, Error, Result};

use crate::body::{Body, File, Mark, TIERS, Turn};
use crate::decode::{End, Reply, Step};
use crate::runtime::{Runtime, gone};

/// How many conversations are kept for a next request. One that is dropped costs its
/// next request the prompt cache and the model's own notes, and nothing else.
const MAX_LIVE: usize = 32;

/// How long the runtime may say nothing during a reply. It repeats a failed model
/// request by itself, so this only catches a runtime that hangs.
const SILENCE: Duration = Duration::from_secs(15 * 60);

/// What the ids of messages that Servo wrote into a conversation start with.
const IMPORTED: &str = "servo-";

/// A filter that no tool has the name of.
pub(crate) const NO_TOOL: &str = "custom:servo-has-no-tool-here";

/// The conversations that wait for their next request, the least recent first.
#[derive(Default)]
pub(crate) struct Lives(Mutex<Vec<Live>>);

/// One conversation in the runtime.
struct Live {
    session: Session,
    setup: Mark,
    /// Every turn it holds, Servo's and the model's.
    seen: Vec<Mark>,
    /// The calls Servo was given and has not answered.
    open: BTreeSet<String>,
    /// What the runtime names a call it waits for, by the call's id.
    requests: HashMap<String, RequestId>,
    /// Results that came before the runtime asked for them, by the call's id.
    answers: HashMap<String, ToolResultExpanded>,
    /// Calls the runtime asked for that Servo has not been given.
    unasked: VecDeque<crate::body::Call>,
    events: EventSubscription,
    /// Billionths of a credit that the current turn was charged.
    turn_credits: f64,
    /// Whether the current turn went to the model that answers when Fusion cannot choose.
    fell_back: bool,
}

impl Lives {
    fn lock(&self) -> MutexGuard<'_, Vec<Live>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The conversation that `body` goes on with, which is the caller's from here.
    fn claim(&self, body: &Body, marks: &[Mark]) -> Option<Live> {
        let setup = body.setup_mark();
        let mut lives = self.lock();
        let at = lives
            .iter()
            .rposition(|live| live.setup == setup && live.is_followed_by(&body.turns, marks))?;
        Some(lives.remove(at))
    }

    /// Keep `live` for its next request, and hand back the one it takes the place of.
    fn keep(&self, live: Live) -> Option<Live> {
        let mut lives = self.lock();
        lives.push(live);
        // Also one that waits for a command's result: when a request began a new conversation
        // in the middle of a turn, that result never comes.
        (lives.len() > MAX_LIVE).then(|| lives.remove(0))
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().len()
    }
}

impl Live {
    /// Whether `turns` are what this conversation holds and then what it waits for: the
    /// result of every open call, or something new to answer.
    fn is_followed_by(&self, turns: &[Turn], marks: &[Mark]) -> bool {
        let Some(rest) = marks.strip_prefix(self.seen.as_slice()) else {
            return false;
        };
        let rest = &turns[turns.len() - rest.len()..];
        let results = rest
            .iter()
            .take_while(|turn| matches!(turn, Turn::Tool { .. }))
            .count();
        let (results, said) = rest.split_at(results);
        let answered: BTreeSet<&str> = results
            .iter()
            .filter_map(|turn| match turn {
                Turn::Tool { call_id, .. } => Some(call_id.as_str()),
                _ => None,
            })
            .collect();
        !rest.is_empty()
            && answered.len() == results.len()
            && answered
                .iter()
                .copied()
                .eq(self.open.iter().map(String::as_str))
            && said.iter().all(|turn| matches!(turn, Turn::User { .. }))
    }
}

/// A conversation in use. Dropped before it is kept, it is stopped and forgotten: the
/// runtime may be anywhere in a reply that nobody reads.
struct Going {
    runtime: Arc<Runtime>,
    live: Option<Live>,
}

impl Drop for Going {
    fn drop(&mut self) {
        if let Some(live) = self.live.take() {
            let session = json!({ "sessionId": live.session.id() });
            self.runtime.tell("session.abort", session);
            forget(&self.runtime, &live);
        }
    }
}

fn forget(runtime: &Runtime, live: &Live) {
    let session = json!({ "sessionId": live.session.id() });
    runtime.tell("session.delete", session);
}

/// Send `body` and stream its reply.
pub(crate) async fn send(
    runtime: Arc<Runtime>,
    body: Body,
    cancel: CancellationToken,
) -> Result<BoxStream<'static, Result<ModelDelta>>> {
    let marks: Vec<Mark> = body.turns.iter().map(Turn::mark).collect();
    let starting = async {
        match runtime.lives.claim(&body, &marks) {
            Some(live) => {
                let held = live.seen.len();
                let mut going = Going {
                    runtime: Arc::clone(&runtime),
                    live: Some(live),
                };
                going.go_on(&body, &body.turns[held..]).await?;
                Ok(going)
            }
            None => Going::begin(Arc::clone(&runtime), &body).await,
        }
    };
    let mut going = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(cancelled()),
        going = starting => going?,
    };
    if let Some(live) = &mut going.live {
        live.seen = marks;
        live.open.clear();
    }
    let one_off = body.tools.is_empty();
    let fell_back = going.live.as_ref().is_some_and(|live| live.fell_back);
    let router = body.router().filter(|_| !fell_back);
    let tools = body.tools.into_iter().map(|tool| tool.name).collect();
    let reading = Reading {
        going,
        reply: Reply::new(tools, router),
        ready: VecDeque::new(),
        cancel,
        one_off,
        started: false,
        over: false,
    };
    Ok(futures::stream::unfold(reading, Reading::next).boxed())
}

fn cancelled() -> Error {
    Error::Other("request cancelled".to_owned())
}

impl Going {
    /// Start a conversation with the history of `body`, and send its last words.
    async fn begin(runtime: Arc<Runtime>, body: &Body) -> Result<Self> {
        let made = runtime.client.create_session(setup(body, &runtime)?);
        let session = runtime.answers("session.create", made).await?;
        let going = Self {
            live: Some(Live {
                events: session.subscribe(),
                session,
                setup: body.setup_mark(),
                seen: Vec::new(),
                open: BTreeSet::new(),
                requests: HashMap::new(),
                answers: HashMap::new(),
                unasked: VecDeque::new(),
                turn_credits: 0.0,
                fell_back: false,
            }),
            runtime,
        };
        let said = body
            .turns
            .iter()
            .rev()
            .take_while(|turn| matches!(turn, Turn::User { .. }))
            .count();
        let (history, said) = body.turns.split_at(body.turns.len() - said);
        if let Some(live) = going.live.as_ref().filter(|_| !history.is_empty()) {
            let history = json!({ "sessionId": live.session.id(), "events": imported(history) });
            going
                .runtime
                .call("session.history.importConversation", history)
                .await?;
        }
        going.say(body, said).await?;
        Ok(going)
    }

    /// Give a live conversation `turns`, which it has not seen.
    async fn go_on(&mut self, body: &Body, turns: &[Turn]) -> Result<()> {
        let Some(live) = &mut self.live else {
            return Err(cancelled());
        };
        if live.open.is_empty() {
            live.turn_credits = 0.0;
            live.fell_back = false;
            return self.say(body, turns).await;
        }
        // First what was said meanwhile, while the runtime still waits: it joins the
        // turn after the results. Said after them, it could come a reply too late.
        for turn in turns {
            if let Turn::User { text, files } = turn {
                let mut message = MessageOptions::new(text).with_mode(DeliveryMode::Immediate);
                message.attachments = (!files.is_empty()).then(|| attachments(files));
                self.runtime
                    .answers("session.send", live.session.send(message))
                    .await?;
            }
        }
        for turn in turns {
            if let Turn::Tool {
                call_id,
                text,
                failed,
            } = turn
            {
                let kind = if *failed { "failure" } else { "success" };
                let mut result = ToolResultExpanded::new(text, kind);
                // Servo has cut the result to size already.
                result.skip_large_output_processing = Some(true);
                match live.requests.remove(call_id) {
                    Some(request) => {
                        let tools = live.session.rpc();
                        let tools = tools.tools();
                        let answered = tools.handle_pending_tool_call(answer(request, &result)?);
                        self.runtime
                            .answers("session.tools.handlePendingToolCall", answered)
                            .await?;
                    }
                    None => {
                        live.answers.insert(call_id.clone(), result);
                    }
                }
            }
        }
        Ok(())
    }

    /// Open a turn with `turns`, or with what the conversation already ends in.
    async fn say(&self, body: &Body, turns: &[Turn]) -> Result<()> {
        let Some(live) = &self.live else {
            return Err(cancelled());
        };
        let messages: Vec<Value> = turns
            .iter()
            .filter_map(|turn| match turn {
                Turn::User { text, files } => Some(Value::Object(message(text, files))),
                _ => None,
            })
            .collect();
        let mut params = json!({ "sessionId": live.session.id(), "messages": messages });
        if let Some(format) = &body.response_format {
            params["responseFormat"] = format.clone();
        }
        self.runtime
            .call("session.sendMessages", params)
            .await
            .map(drop)
    }
}

fn answer(request: RequestId, result: &ToolResultExpanded) -> Result<HandlePendingToolCallRequest> {
    Ok(HandlePendingToolCallRequest {
        request_id: request,
        result: Some(serde_json::to_value(result).map_err(unwritable)?),
        error: None,
    })
}

fn unwritable(error: serde_json::Error) -> Error {
    Error::Other(format!("copilot could not be asked: {error}"))
}

fn message(text: &str, files: &[File]) -> Map<String, Value> {
    let mut message = Map::new();
    message.insert("prompt".to_owned(), json!(text));
    if !files.is_empty() {
        message.insert("attachments".to_owned(), json!(attachments(files)));
    }
    message
}

fn attachments(files: &[File]) -> Vec<Attachment> {
    files
        .iter()
        .map(|file| Attachment::Blob {
            data: file.data.clone(),
            mime_type: file.media_type.clone(),
            display_name: Some(file.name.clone()),
        })
        .collect()
}

/// The conversation `body` asks for: its own prompt and tools, and none of the
/// runtime's, nor anything the runtime would find on this machine by itself.
fn setup(body: &Body, runtime: &Runtime) -> Result<CreateSessionOptions> {
    let tools = body.tools.iter().map(|tool| {
        // Without a handler, so that the SDK leaves each call to be answered here.
        let mut offered = Tool::new(&tool.name)
            .with_description(&tool.description)
            .with_overrides_built_in_tool(true)
            // Servo asks before it runs a command.
            .with_skip_permission(true);
        offered.parameters = tool
            .parameters
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        offered
    });
    let mut capi = CapiSessionOptions::new().with_enable_web_socket_responses(false);
    let folder = runtime.folder();
    let mut setup = CreateSessionOptions::default()
        .with_model(&body.model)
        .with_client_name("servo")
        .with_system_message(
            SystemMessageConfig::new()
                .with_mode("replace")
                .with_content(&body.system),
        )
        .with_working_directory(folder);
    if body.is_fusion() {
        // Stated also when nobody chose one, as for a title, so that it is the smallest.
        let tier = body.effort.as_deref().unwrap_or(TIERS[0]);
        let tier = serde_json::from_value::<FusionTier>(json!(tier)).map_err(unwritable)?;
        capi = capi.with_fusion_tier(tier);
    } else {
        setup.inference.reasoning_effort.clone_from(&body.effort);
    }
    setup.config_directory = Some(folder.to_owned());
    setup.enable_config_discovery = Some(false);
    setup.events.streaming = Some(true);
    setup.tools.definitions = Some(tools.collect());
    let mut available: Vec<String> = body
        .tools
        .iter()
        .map(|tool| format!("custom:{}", tool.name))
        .collect();
    if available.is_empty() {
        // Whether an empty list means none or all is not written down.
        available.push(NO_TOOL.to_owned());
    }
    setup.tools.available_tools = Some(available);
    setup.agents.included_builtin_agents = Some(Vec::new());
    setup.mcp.enable_apps = Some(false);
    setup.state.skip_embedding_retrieval = Some(true);
    setup.state.infinite_sessions = Some(InfiniteSessionConfig::new().with_enabled(false));
    setup.state.memory = Some(MemoryConfiguration::disabled());
    setup.instructions.on_demand_discovery = Some(false);
    setup.instructions.skip_custom_instructions = Some(true);
    setup.hooks.enable_repository_hooks = Some(false);
    setup.hooks.enable_host_hooks = Some(false);
    setup.git.enable_host_git_operations = Some(false);
    setup.skills.enabled = Some(false);
    setup.skills.included_builtin_skills = Some(Vec::new());
    setup.github.capi = Some(capi);
    setup.github.telemetry_enabled = Some(false);
    #[cfg(test)]
    crate::tests::redirect(&mut setup);
    Ok(setup)
}

/// `turns` as the runtime takes a conversation that happened elsewhere.
fn imported(turns: &[Turn]) -> Vec<Value> {
    let mut events = Vec::new();
    let mut called: HashMap<&str, &crate::body::Call> = HashMap::new();
    for (index, turn) in turns.iter().enumerate() {
        match turn {
            Turn::User { text, files } => events.push(json!({
                "type": "user.message",
                "data": { "content": text, "attachments": attachments(files) },
            })),
            Turn::Assistant { text, calls } => {
                called.extend(calls.iter().map(|call| (call.id.as_str(), call)));
                let requests: Vec<Value> = calls
                    .iter()
                    .map(|call| {
                        json!({
                            "toolCallId": call.id,
                            "name": call.name,
                            "arguments": call.read_arguments(),
                        })
                    })
                    .collect();
                events.push(json!({
                    "type": "assistant.message",
                    "data": {
                        "messageId": format!("{IMPORTED}{index}"),
                        "content": text,
                        "toolRequests": requests,
                    },
                }));
            }
            Turn::Tool {
                call_id,
                text,
                failed,
            } => {
                let call = called.get(call_id.as_str());
                events.push(json!({
                    "type": "tool.execution_start",
                    "data": {
                        "toolCallId": call_id,
                        "toolName": call.map_or("bash", |call| call.name.as_str()),
                        "arguments": call.map_or(Value::Null, |call| call.read_arguments()),
                    },
                }));
                let mut done = json!({ "toolCallId": call_id, "success": !failed });
                if *failed {
                    done["error"] = json!({ "message": text });
                } else {
                    done["result"] = json!({ "content": text });
                }
                events.push(json!({ "type": "tool.execution_complete", "data": done }));
            }
        }
    }
    events
}

/// A reply being streamed.
struct Reading {
    going: Going,
    reply: Reply,
    ready: VecDeque<Result<ModelDelta>>,
    cancel: CancellationToken,
    /// Whether nothing will follow in this conversation, as after a title or a summary.
    one_off: bool,
    /// Whether anything of the reply was handed out, after which it cannot be repeated.
    started: bool,
    over: bool,
}

impl Reading {
    async fn next(mut self) -> Option<(Result<ModelDelta>, Self)> {
        loop {
            if let Some(delta) = self.ready.pop_front() {
                self.started = true;
                return Some((delta, self));
            }
            if self.over {
                return None;
            }
            let step = match self.waiting_call() {
                Some(step) => step,
                None => {
                    let events = &mut self.going.live.as_mut()?.events;
                    let event = tokio::select! {
                        biased;
                        () = self.cancel.cancelled() => return None,
                        event = tokio::time::timeout(SILENCE, events.recv()) => event,
                    };
                    match event {
                        Ok(Ok(event)) => self.read(&event),
                        Ok(Err(_)) => Step::Failed(gone()),
                        Err(_) => {
                            self.going.runtime.gave_no_answer();
                            Step::Failed(Error::Timeout(
                                "the copilot program said nothing for 15 minutes".to_owned(),
                            ))
                        }
                    }
                }
            };
            match step {
                Step::On => {}
                Step::Asked { call, request } => self.asked(call, request),
                Step::Over(end) => self.end(end),
                Step::Failed(error) => {
                    self.over = true;
                    let error = if self.started || !self.ready.is_empty() {
                        Error::Other(format!("the reply broke off: {error}"))
                    } else {
                        error
                    };
                    self.ready.push_back(Err(error));
                }
            }
        }
    }

    /// End the reply with a call that the runtime asked for beside the last one, if any.
    fn waiting_call(&mut self) -> Option<Step> {
        let call = self.going.live.as_mut()?.unasked.pop_front()?;
        self.reply.calls.push(call);
        Some(Step::Over(End::Calls))
    }

    fn read(&mut self, event: &SessionEvent) -> Step {
        // Told as it is written into the conversation, and Servo's already.
        let imported = event.data["messageId"]
            .as_str()
            .is_some_and(|id| id.starts_with(IMPORTED));
        let Some(live) = self.going.live.as_mut().filter(|_| !imported) else {
            return Step::On;
        };
        let mut out = VecDeque::new();
        let step = self.reply.take(event, &mut live.turn_credits, &mut out);
        live.fell_back |= self.reply.fell_back;
        self.ready.extend(out.into_iter().map(Ok));
        step
    }

    /// The runtime waits for the result of `call`. Servo may have it already, may be
    /// running it, or may not know of it: a Fusion step that reviews the work tells
    /// nobody what it is about to run.
    fn asked(&mut self, call: crate::body::Call, request: String) {
        let Some(live) = &mut self.going.live else {
            return;
        };
        if let Some(result) = live.answers.remove(&call.id) {
            let answer = json!({
                "sessionId": live.session.id(),
                "requestId": request,
                "result": result,
            });
            self.going
                .runtime
                .tell("session.tools.handlePendingToolCall", answer);
            return;
        }
        live.requests.insert(call.id.clone(), request.into());
        // A reply can come in parts, and a call of its first part be asked for already.
        if !self.reply.calls.iter().any(|known| known.id == call.id) {
            live.unasked.push_back(call);
        }
    }

    fn end(&mut self, end: End) {
        self.over = true;
        let mut out = VecDeque::new();
        self.reply.finish(end, &mut out);
        self.ready.extend(out.into_iter().map(Ok));
        let Some(mut live) = self.going.live.take() else {
            return;
        };
        let runtime = &self.going.runtime;
        if self.one_off {
            forget(runtime, &live);
            return;
        }
        live.open = self
            .reply
            .calls
            .iter()
            .map(|call| call.id.clone())
            .collect();
        live.seen.push(
            Turn::Assistant {
                text: std::mem::take(&mut self.reply.text),
                calls: std::mem::take(&mut self.reply.calls),
            }
            .mark(),
        );
        if let Some(replaced) = runtime.lives.keep(live) {
            forget(runtime, &replaced);
        }
    }
}
