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

use futures::StreamExt as _;
use futures::stream::BoxStream;
use serde_json::{Map, Value, json};
use servo_agent_sdk::protocol::ModelDelta;
use servo_agent_sdk::{CancellationToken, Error, Result};
use tokio::sync::mpsc;

use crate::body::{Body, File, Mark, TIERS, Turn};
use crate::decode::{End, Reply, Step};
use crate::rpc::Event;
use crate::runtime::Runtime;

/// How many conversations are kept for a next request. One that is dropped costs its
/// next request the prompt cache and the model's own notes, and nothing else.
const MAX_LIVE: usize = 32;

/// How long the runtime may say nothing during a reply. It repeats a failed model
/// request by itself, so this only catches a runtime that hangs.
const SILENCE: Duration = Duration::from_secs(15 * 60);

/// What the ids of messages that Servo wrote into a conversation start with.
const IMPORTED: &str = "servo-";

/// The conversations that wait for their next request, the least recent first.
#[derive(Default)]
pub(crate) struct Lives(Mutex<Vec<Live>>);

/// One conversation in the runtime.
struct Live {
    id: String,
    setup: Mark,
    /// Every turn it holds, Servo's and the model's.
    seen: Vec<Mark>,
    /// The calls Servo was given and has not answered.
    open: BTreeSet<String>,
    /// What the runtime names a call it waits for, by the call's id.
    requests: HashMap<String, String>,
    /// Results that came before the runtime asked for them, by the call's id.
    answers: HashMap<String, Value>,
    /// Calls the runtime asked for that Servo has not been given.
    unasked: VecDeque<crate::body::Call>,
    events: mpsc::UnboundedReceiver<Event>,
    /// Billionths of a credit that the current turn was charged.
    turn_credits: f64,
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
        (lives.len() > MAX_LIVE).then(|| {
            // One that waits for a command's result is in the middle of a turn.
            let at = lives.iter().position(|live| live.open.is_empty());
            lives.remove(at.unwrap_or(0))
        })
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
            self.runtime
                .connection
                .tell("session.abort", json!({ "sessionId": live.id }));
            forget(&self.runtime, &live);
        }
    }
}

fn forget(runtime: &Runtime, live: &Live) {
    runtime.connection.stop_listening(&live.id);
    runtime
        .connection
        .tell("session.delete", json!({ "sessionId": live.id }));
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
    let fusion = body.is_fusion();
    let tools = body.tools.into_iter().map(|tool| tool.name).collect();
    let reading = Reading {
        going,
        reply: Reply::new(tools, fusion),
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
        let made = runtime
            .connection
            .call("session.create", setup(body, &runtime))
            .await?;
        let id = made["sessionId"]
            .as_str()
            .ok_or_else(|| Error::Decode("copilot named no session".to_owned()))?
            .to_owned();
        let going = Self {
            live: Some(Live {
                events: runtime.connection.listen(&id),
                id: id.clone(),
                setup: body.setup_mark(),
                seen: Vec::new(),
                open: BTreeSet::new(),
                requests: HashMap::new(),
                answers: HashMap::new(),
                unasked: VecDeque::new(),
                turn_credits: 0.0,
            }),
            runtime,
        };
        let connection = &going.runtime.connection;
        connection
            .call(
                "session.options.update",
                json!({
                    "sessionId": id,
                    "instructions": { "skipCustomInstructions": true },
                    "skills": { "includedBuiltinSkills": [] },
                }),
            )
            .await?;
        let said = body
            .turns
            .iter()
            .rev()
            .take_while(|turn| matches!(turn, Turn::User { .. }))
            .count();
        let (history, said) = body.turns.split_at(body.turns.len() - said);
        if !history.is_empty() {
            connection
                .call(
                    "session.history.importConversation",
                    json!({ "sessionId": id, "events": imported(history) }),
                )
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
            return self.say(body, turns).await;
        }
        let connection = &self.runtime.connection;
        // First what was said meanwhile, while the runtime still waits: it joins the
        // turn after the results. Said after them, it could come a reply too late.
        for turn in turns {
            if let Turn::User { text, files } = turn {
                let mut message = message(text, files);
                message.insert("sessionId".to_owned(), json!(live.id));
                message.insert("mode".to_owned(), json!("immediate"));
                connection
                    .call("session.send", Value::Object(message))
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
                let result = json!({
                    "textResultForLlm": text,
                    "resultType": if *failed { "failure" } else { "success" },
                    // Servo has cut the result to size already.
                    "skipLargeOutputProcessing": true,
                });
                match live.requests.remove(call_id) {
                    Some(request) => {
                        connection
                            .call(
                                "session.tools.handlePendingToolCall",
                                answer(&live.id, &request, result),
                            )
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
        let mut params = json!({ "sessionId": live.id, "messages": messages });
        if let Some(format) = &body.response_format {
            params["responseFormat"] = format.clone();
        }
        self.runtime
            .connection
            .call("session.sendMessages", params)
            .await
            .map(drop)
    }
}

fn answer(session: &str, request: &str, result: Value) -> Value {
    json!({ "sessionId": session, "requestId": request, "result": result })
}

fn message(text: &str, files: &[File]) -> Map<String, Value> {
    let mut message = Map::new();
    message.insert("prompt".to_owned(), json!(text));
    if !files.is_empty() {
        message.insert("attachments".to_owned(), attachments(files));
    }
    message
}

fn attachments(files: &[File]) -> Value {
    files
        .iter()
        .map(|file| {
            json!({
                "type": "blob",
                "mimeType": file.media_type,
                "displayName": file.name,
                "data": file.data,
            })
        })
        .collect()
}

/// The conversation `body` asks for: its own prompt and tools, and none of the
/// runtime's, nor anything the runtime would find on this machine by itself.
fn setup(body: &Body, runtime: &Runtime) -> Value {
    let tools: Vec<Value> = body
        .tools
        .iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "parameters": tool.parameters,
                "overridesBuiltInTool": true,
                // Servo asks before it runs a command.
                "skipPermission": true,
                "hasHandler": true,
            })
        })
        .collect();
    let offered: Vec<String> = body
        .tools
        .iter()
        .map(|tool| format!("custom:{}", tool.name))
        .collect();
    let mut inference = json!({});
    let mut capi = json!({ "enableWebSocketResponses": false });
    if body.is_fusion() {
        // Stated also when nobody chose one, as for a title, so that it is the smallest.
        capi["fusionTier"] = json!(body.effort.as_deref().unwrap_or(TIERS[0]));
    } else if let Some(effort) = &body.effort {
        inference["reasoningEffort"] = json!(effort);
    }
    #[cfg_attr(not(test), allow(unused_mut))]
    let mut setup = json!({
        "model": body.model,
        "clientName": "servo",
        "systemMessage": { "mode": "replace", "content": body.system },
        "workingDirectory": runtime.folder(),
        "configDirectory": runtime.folder(),
        "enableConfigDiscovery": false,
        "inference": inference,
        "policy": {},
        "events": { "streaming": true },
        "interaction": {
            "requestUserInput": false,
            "requestExitPlanMode": false,
            "requestAutoModeSwitch": false,
            "requestElicitation": false,
        },
        "tools": { "definitions": tools, "availableTools": offered },
        "canvases": {},
        "extensions": {},
        "agents": { "includedBuiltinAgents": [] },
        "mcp": { "envValueMode": "direct", "enableApps": false },
        "state": {
            "skipEmbeddingRetrieval": true,
            "infiniteSessions": { "enabled": false },
            "memory": { "enabled": false },
        },
        "filesystem": {},
        "instructions": { "onDemandDiscovery": false },
        "hooks": {
            "enableRepositoryHooks": false,
            "enableHostHooks": false,
            "hasHandlers": false,
        },
        "git": { "enableHostGitOperations": false },
        "skills": { "enabled": false },
        "permissions": { "request": false },
        "github": { "capi": capi, "telemetryEnabled": false },
        "plugins": {},
        "execution": {},
        "experiments": {},
    });
    #[cfg(test)]
    crate::tests::redirect(&mut setup);
    setup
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
                        Ok(Some(event)) => self.read(&event),
                        Ok(None) => {
                            Step::Failed(Error::Connect("the copilot program stopped".to_owned()))
                        }
                        Err(_) => Step::Failed(Error::Timeout(
                            "the copilot program said nothing for 15 minutes".to_owned(),
                        )),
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

    fn read(&mut self, event: &Event) -> Step {
        // Told as it is written into the conversation, and Servo's already.
        let imported = event.data["messageId"]
            .as_str()
            .is_some_and(|id| id.starts_with(IMPORTED));
        let Some(live) = self.going.live.as_mut().filter(|_| !imported) else {
            return Step::On;
        };
        let mut out = VecDeque::new();
        let step = self.reply.take(event, &mut live.turn_credits, &mut out);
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
            self.going.runtime.connection.tell(
                "session.tools.handlePendingToolCall",
                answer(&live.id, &request, result),
            );
            return;
        }
        live.requests.insert(call.id.clone(), request);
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
