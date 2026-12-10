//! The loop: one `user.message` in, a turn of model calls and tool runs out.
//!
//! The shape is fixed by `spec/tech-spec.md`: the model is asked, its reply is
//! committed, every tool call it asked for runs in order, and the model is asked
//! again with the results in the transcript. Nothing here branches on the model,
//! the provider, or the frontend, and nothing runs a loop of its own.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use servo_plugin_api::{Error, Provider, Reaped, Result};
use servo_protocol::{
    BashArgs, BlobRef, CallId, ContentPart, EventPayload, FinishReason, Message, ModelDelta,
    ModelRequest, MsgId, PluginRef, ReapOutcome, ReqId, SessionId, Sha256Hex, ToolCall,
    ToolCallDelta, ToolDefinition, TurnId, TurnReason, Usage,
};
use tokio_util::sync::CancellationToken;

use crate::events::{Emitter, SinkError};
use crate::fold::{fold, tool_result_text};
use crate::hash::sha256_hex;
use crate::prompt::Prompt;
use crate::retry::{RetryPolicy, attempt_with_retry, error_kind};
use crate::shell::{Outcome, Shell, ShellCall, Stop};

/// The version of the `events.jsonl` shape this core writes.
pub const SCHEMA_VERSION: u32 = 1;

/// What a session is configured with once, when it is created.
#[derive(Clone, Debug)]
pub struct SessionSettings {
    pub session_id: SessionId,
    pub cwd: String,
    pub model: String,
    /// The configured endpoint name, e.g. `local`.
    pub provider: String,
    /// The encoder serving it, e.g. `chat-completions`.
    pub api: String,
    pub executor: String,
    pub servo_version: String,
    pub plugins: Vec<PluginRef>,
    /// Provider knobs passed through as-is, e.g. `temperature`.
    pub params: serde_json::Map<String, serde_json::Value>,
    pub retry: RetryPolicy,
}

/// How a turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    pub reason: TurnReason,
}

/// One running conversation.
///
/// Every message it sends, and every result it gets back, is in the event log;
/// the `transcript` here is the same log folded forward, kept so a round does not
/// re-read it.
pub struct Session {
    settings: SessionSettings,
    prompt: Prompt,
    prompt_sha256: Sha256Hex,
    provider: Arc<dyn Provider>,
    shell: Shell,
    emitter: Emitter,
    transcript: Vec<(MsgId, Message)>,
    /// The ids a `user.message` or `model.response` committed: the ones a reader
    /// of the log can resolve, and so the only ones a request may cite. A tool
    /// message carries its `tool_call_id` instead and is not among them.
    logged: Vec<MsgId>,
    next_id: AtomicU64,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("session_id", &self.settings.session_id)
            .field("model", &self.settings.model)
            .field("messages", &self.transcript.len())
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Open a session and commit its `session.created`.
    pub fn start(
        settings: SessionSettings,
        prompt: Prompt,
        provider: Arc<dyn Provider>,
        shell: Shell,
        emitter: Emitter,
    ) -> Self {
        let prompt_sha256 = sha256_hex(prompt.text().as_bytes());
        emitter.commit(EventPayload::SessionCreated {
            schema_version: SCHEMA_VERSION,
            session_id: settings.session_id.clone(),
            parent_id: None,
            cwd: settings.cwd.clone(),
            model: settings.model.clone(),
            provider: settings.provider.clone(),
            api: settings.api.clone(),
            executor: settings.executor.clone(),
            servo_version: settings.servo_version.clone(),
            plugins: settings.plugins.clone(),
            system_prompt_sha256: prompt_sha256.clone(),
            system_prompt_blob: blob_ref(&prompt_sha256),
        });
        Self {
            settings,
            prompt,
            prompt_sha256,
            provider,
            shell,
            emitter,
            transcript: Vec::new(),
            logged: Vec::new(),
            next_id: AtomicU64::new(1),
        }
    }

    /// Open a stored session again.
    ///
    /// Takes the log as it was found on disk, closes the turn a dead process left
    /// unfinished, and records the resume. The transcript, the ids a request may
    /// cite, and the id counter all come from the log rather than from a
    /// side-channel, so a session that was killed mid-turn continues exactly
    /// where the record says it stopped.
    ///
    /// The log is the one the store found on disk, together with what a torn tail
    /// cost, which is recorded so a reader can say a line was lost.
    ///
    /// A command the dead process left running is stopped first. The commands this
    /// session is about to run would otherwise race the previous one for the same
    /// files, and the log says the previous one is over.
    pub fn resume(
        settings: SessionSettings,
        prompt: Prompt,
        provider: Arc<dyn Provider>,
        shell: Shell,
        emitter: Emitter,
        log: &crate::recover::StoredLog,
    ) -> Self {
        let left_behind = shell.reconcile();
        let recovery = crate::recover::recovery_with(&log.events, leftover_of(&left_behind));
        let dropped_bytes = log.dropped_bytes;
        emitter.adopt_seq(recovery.last_seq);
        for payload in recovery.repair.iter().cloned() {
            emitter.commit(payload);
        }

        let prompt_sha256 = sha256_hex(prompt.text().as_bytes());
        let recorded = fold(log.events.iter().cloned()).session;
        // Only a choice the log did not record is worth saying again: the whole
        // point of each field is that this run differs from the one that was
        // stored, which is what `-m` or a different endpoint on a resume does.
        // Model and provider are compared on their own, so a provider-only
        // override is recorded too.
        let (model, provider_name) = match recorded.as_ref() {
            Some(info) => (
                (info.model != settings.model).then(|| settings.model.clone()),
                (info.provider != settings.provider).then(|| settings.provider.clone()),
            ),
            None => (None, None),
        };
        emitter.commit(EventPayload::SessionResumed {
            recovered_events: recovery.last_seq + recovery.repair.len() as u64,
            dropped_bytes,
            servo_version: settings.servo_version.clone(),
            system_prompt_sha256: prompt_sha256.clone(),
            system_prompt_blob: blob_ref(&prompt_sha256),
            model,
            provider: provider_name,
        });

        // A record can only belong to the call the log says was running, and the
        // group it named is a fact the transcript would otherwise lose: the
        // interrupted result claims nothing about the shell.
        for reaped in &left_behind {
            let (pid, outcome, reason) = match reaped {
                Reaped::Stopped { pid } => (*pid, ReapOutcome::Stopped, None),
                Reaped::Unverified { pid, reason } => {
                    (*pid, ReapOutcome::Unverified, Some(reason.clone()))
                }
                Reaped::Gone => continue,
            };
            emitter.commit(EventPayload::CommandReaped {
                pid,
                outcome,
                reason,
            });
        }

        // `fold` reads payloads only, so the repairs go in unnumbered rather than
        // through a second clock read to stamp them.
        let repaired: Vec<servo_protocol::Event> = log
            .events
            .iter()
            .cloned()
            .chain(
                recovery
                    .repair
                    .iter()
                    .cloned()
                    .map(servo_protocol::Event::transient),
            )
            .collect();
        let snapshot = fold(repaired);

        let mut session = Self {
            settings,
            prompt,
            prompt_sha256,
            provider,
            shell,
            emitter,
            transcript: Vec::new(),
            logged: Vec::new(),
            next_id: AtomicU64::new(recovery.last_counter + 1),
        };
        for (id, message) in snapshot.ids.into_iter().zip(snapshot.messages) {
            match id {
                Some(id) => {
                    session.logged.push(id.clone());
                    session.transcript.push((id, message));
                }
                // A tool result is cited by its `tool_call_id`, never by a message
                // id, so a fresh one is enough to keep the pair whole.
                None => {
                    let id = MsgId::from(session.mint("msg"));
                    session.transcript.push((id, message));
                }
            }
        }
        session
    }

    /// The transcript a provider would be sent next.
    #[must_use]
    pub fn messages(&self) -> Vec<Message> {
        self.transcript
            .iter()
            .map(|(_, message)| message.clone())
            .collect()
    }

    /// The system prompt, as the model reads it.
    #[must_use]
    pub fn prompt(&self) -> &Prompt {
        &self.prompt
    }

    /// Take one user message as far as it goes.
    ///
    /// A model failure ends the turn and is returned, because a caller has to
    /// decide what to tell a person; cancellation ends the turn as `Interrupted`
    /// and is not an error. A turn whose record lost an event is an error too,
    /// whatever else it did: the log is the session.
    pub async fn send(&mut self, input: &str, cancel: &CancellationToken) -> Result<Turn> {
        let outcome = self.run_turn(input, cancel).await;
        if let Some(error) = self.emitter.failure() {
            return Err(store_error(error));
        }
        outcome
    }

    async fn run_turn(&mut self, input: &str, cancel: &CancellationToken) -> Result<Turn> {
        let msg_id = MsgId::from(self.mint("msg"));
        self.emitter.commit(EventPayload::UserMessage {
            msg_id: msg_id.clone(),
            content: vec![ContentPart::Text {
                text: input.to_owned(),
            }],
        });
        self.logged.push(msg_id.clone());
        self.transcript.push((msg_id, Message::user(input)));

        let turn_id = TurnId::from(self.mint("turn"));
        self.emitter.commit(EventPayload::TurnStarted {
            turn_id: turn_id.clone(),
        });

        loop {
            // Before the model is asked again, not after: a log with a hole in it
            // must not be extended with a request built on top of the hole.
            if let Some(error) = self.emitter.failure() {
                return Err(store_error(error));
            }

            let reply = match self.round(&turn_id, cancel).await {
                Round::Reply(reply) => reply,
                Round::Interrupted(reply) => {
                    // A cancelled round that produced nothing is not a reply: the
                    // log records that the model was asked and nothing came back,
                    // not an empty message the transcript would have to carry.
                    let calls = reply.calls();
                    if !reply.text.is_empty() || !calls.is_empty() {
                        let finish = finish_of(&reply);
                        let msg_id = MsgId::from(self.mint("msg"));
                        self.logged.push(msg_id.clone());
                        self.emitter.commit(EventPayload::ModelResponse {
                            req_id: reply.req_id,
                            msg_id: msg_id.clone(),
                            text: reply.text.clone(),
                            tool_calls: calls.clone(),
                            finish_reason: finish,
                            usage: reply.usage,
                            latency_ms: reply.latency_ms,
                            raw_blob: reply.raw_blob,
                            interrupted: true,
                        });
                        self.transcript.push((
                            msg_id,
                            Message::Assistant {
                                content: reply.text,
                                tool_calls: calls.clone(),
                            },
                        ));
                    }
                    // A call that arrived in full but never ran still needs a
                    // result, or the next request would be an invalid conversation.
                    self.answer_unrun_calls(&calls);
                    self.emitter.commit(EventPayload::TurnFinished {
                        turn_id,
                        reason: TurnReason::Interrupted,
                        stopped_by: None,
                    });
                    return Ok(Turn {
                        reason: TurnReason::Interrupted,
                    });
                }
                Round::Failed(error) => {
                    self.emitter.commit(EventPayload::TurnFinished {
                        turn_id,
                        reason: TurnReason::Error,
                        stopped_by: None,
                    });
                    return Err(error);
                }
            };

            let calls = reply.calls();
            let finish = finish_of(&reply);
            let msg_id = MsgId::from(self.mint("msg"));
            self.logged.push(msg_id.clone());
            self.transcript.push((
                msg_id.clone(),
                Message::Assistant {
                    content: reply.text.clone(),
                    tool_calls: calls.clone(),
                },
            ));
            self.emitter.commit(EventPayload::ModelResponse {
                req_id: reply.req_id,
                msg_id,
                text: reply.text,
                tool_calls: calls.clone(),
                finish_reason: finish.clone(),
                usage: reply.usage,
                latency_ms: reply.latency_ms,
                raw_blob: reply.raw_blob,
                interrupted: false,
            });

            if calls.is_empty() {
                if finish.is_length() {
                    self.emitter.commit(EventPayload::Warning {
                        code: "truncated".to_owned(),
                        message: "the reply hit the output token limit".to_owned(),
                    });
                }
                self.emitter.commit(EventPayload::TurnFinished {
                    turn_id,
                    reason: TurnReason::Completed,
                    stopped_by: None,
                });
                return Ok(Turn {
                    reason: TurnReason::Completed,
                });
            }

            for call in &calls {
                if cancel.is_cancelled() || self.emitter.failure().is_some() {
                    break;
                }
                self.run_call(call, cancel).await;
            }
            if cancel.is_cancelled() {
                self.answer_unrun_calls(&calls);
                self.emitter.commit(EventPayload::TurnFinished {
                    turn_id,
                    reason: TurnReason::Interrupted,
                    stopped_by: None,
                });
                return Ok(Turn {
                    reason: TurnReason::Interrupted,
                });
            }
        }
    }

    /// One model round: encode, send with retries, and fold the stream back into
    /// a reply. The events it commits are the whole record of the attempt.
    async fn round(&self, turn_id: &TurnId, cancel: &CancellationToken) -> Round {
        let request = ModelRequest {
            system_prompt: self.prompt.text().to_owned(),
            messages: self.messages(),
            tools: ToolDefinition::bash(),
            params: self.settings.params.clone(),
        };
        let message_ids = self.logged.clone();
        let provider = Arc::clone(&self.provider);
        let partial: Mutex<Reply> = Mutex::new(Reply::default());
        let last: Mutex<Option<ReqId>> = Mutex::new(None);
        let attempts = AtomicU32::new(0);
        let (emitter, settings) = (&self.emitter, &self.settings);
        let prompt_sha256 = &self.prompt_sha256;

        let attempt = || {
            let n = attempts.fetch_add(1, Ordering::Relaxed) + 1;
            let req_id = ReqId::from(self.mint("req"));
            *last.lock().expect("the request slot is only locked here") = Some(req_id.clone());
            let request = request.clone();
            let message_ids = message_ids.clone();
            let provider = Arc::clone(&provider);
            let cancel = cancel.clone();
            let partial = &partial;
            async move {
                let wire = provider.encode(&request)?;
                let body_sha256 = sha256_hex(&wire.body);
                emitter.commit(EventPayload::ModelRequest {
                    turn_id: turn_id.clone(),
                    req_id: req_id.clone(),
                    attempt: n,
                    provider: settings.provider.clone(),
                    api: settings.api.clone(),
                    encoder_version: provider.encoder_version(),
                    model: settings.model.clone(),
                    message_ids,
                    params: request.params,
                    system_prompt_sha256: prompt_sha256.clone(),
                    body_sha256,
                    body_len: wire.body.len() as u64,
                });
                // A request the log could not take must not reach the network:
                // this runs on every attempt, so a retry cannot slip past it.
                if let Some(error) = emitter.failure() {
                    return Err(store_error(error));
                }

                *partial.lock().expect("the reply slot is only locked here") = Reply::default();
                let started = Instant::now();
                let mut stream = provider.send(wire, cancel).await?;
                while let Some(delta) = futures::StreamExt::next(&mut stream).await {
                    let delta = delta?;
                    if let Some(event) = delta_event(&req_id, &delta) {
                        emitter.transient(event);
                    }
                    partial
                        .lock()
                        .expect("the reply slot is only locked here")
                        .apply(delta);
                }
                let mut reply = Reply {
                    req_id: req_id.clone(),
                    latency_ms: started.elapsed().as_millis() as u64,
                    ..partial
                        .lock()
                        .expect("the reply slot is only locked here")
                        .clone()
                };
                if reply.finish.is_none() {
                    return Err(Error::Stream(
                        "the reply ended before saying why it stopped".to_owned(),
                    ));
                }
                reply.raw_blob = raw_blob(&reply);
                Ok(reply)
            }
        };

        let outcome = attempt_with_retry(&self.settings.retry, cancel, attempt, |notice| {
            emitter.commit(EventPayload::ModelRetry {
                req_id: last_req(&last),
                attempt: notice.attempt,
                error_kind: notice.kind(),
                status: notice.status(),
                retry_in_ms: notice.retry_in_ms(),
            });
        })
        .await;

        match outcome {
            Ok(Some(reply)) => Round::Reply(reply),
            Ok(None) => {
                let partial = partial
                    .lock()
                    .expect("the reply slot is only locked here")
                    .clone();
                let reply = Reply {
                    req_id: last_req(&last),
                    ..partial
                };
                let raw_blob = raw_blob(&reply);
                Round::Interrupted(Reply { raw_blob, ..reply })
            }
            Err(error) => {
                emitter.commit(EventPayload::ModelError {
                    req_id: last_req(&last),
                    error_kind: error_kind(&error),
                    status: error.status(),
                    message: error.to_string(),
                });
                Round::Failed(error)
            }
        }
    }

    /// Run one `bash` call and commit its record. A call whose arguments will not
    /// parse still gets exactly one result: the parse failure, verbatim.
    async fn run_call(&mut self, call: &ToolCall, cancel: &CancellationToken) {
        let parsed = serde_json::from_str::<BashArgs>(&call.arguments_raw);
        let args = match parsed {
            Ok(args) => args,
            Err(error) => {
                let note = format!("invalid arguments: {error}");
                self.finish_tool(
                    &call.call_id,
                    EventPayload::ToolFinished {
                        call_id: call.call_id.clone(),
                        exit_code: None,
                        signal: None,
                        timed_out: false,
                        interrupted: false,
                        shell_reset: false,
                        cwd: None,
                        duration_ms: 0,
                        output_inline: note.clone(),
                        output_path: None,
                        output_bytes: note.len() as u64,
                        output_lines: 1,
                        binary: false,
                    },
                    note,
                );
                return;
            }
        };

        self.emitter.commit(EventPayload::ToolStarted {
            call_id: call.call_id.clone(),
            description: args.description.clone(),
            command: args.command.clone(),
            timeout_s: self.shell.applied_timeout_s(args.timeout),
            shell: None,
        });
        // No command runs without its start in the log: the turn stops here and
        // recovery closes the call the next time the session is opened.
        if self.emitter.failure().is_some() {
            return;
        }

        let outcome = self
            .shell
            .run(
                ShellCall {
                    call_id: call.call_id.as_str(),
                    command: &args.command,
                    dir: args.dir.as_deref(),
                    timeout_s: args.timeout,
                },
                cancel,
            )
            .await;

        let (payload, content) = match outcome {
            Ok(outcome) => self.ran(&call.call_id, outcome),
            Err(error) => {
                let note = error.to_string();
                let payload = EventPayload::ToolFinished {
                    call_id: call.call_id.clone(),
                    exit_code: None,
                    signal: None,
                    timed_out: false,
                    interrupted: false,
                    shell_reset: false,
                    cwd: None,
                    duration_ms: 0,
                    output_inline: note.clone(),
                    output_path: None,
                    output_bytes: note.len() as u64,
                    output_lines: 1,
                    binary: false,
                };
                (payload, note)
            }
        };
        self.finish_tool(&call.call_id, payload, content);
    }

    /// The record of a command that ran, and the text the model reads for it.
    fn ran(&self, call_id: &CallId, outcome: Outcome) -> (EventPayload, String) {
        let exit_code = outcome.status.code;
        let signal = outcome.status.signal;
        let timed_out = outcome.stopped == Some(Stop::Timeout);
        let interrupted = outcome.stopped == Some(Stop::Cancelled);
        let duration_ms = outcome.duration.as_millis() as u64;
        let content = tool_result_text(
            exit_code,
            signal,
            timed_out,
            interrupted,
            duration_ms,
            &outcome.output,
        );
        let payload = EventPayload::ToolFinished {
            call_id: call_id.clone(),
            exit_code,
            signal,
            timed_out,
            interrupted,
            shell_reset: false,
            cwd: Some(outcome.cwd.display().to_string()),
            duration_ms,
            output_inline: outcome.output.clone(),
            output_path: outcome
                .output_path
                .as_ref()
                .map(|path| path.display().to_string()),
            output_bytes: outcome.output_bytes,
            output_lines: outcome.output_lines,
            binary: outcome.binary,
        };
        (payload, content)
    }

    fn finish_tool(&mut self, call_id: &CallId, payload: EventPayload, content: String) {
        self.emitter.commit(payload);
        self.transcript.push((
            MsgId::from(self.mint("msg")),
            Message::Tool {
                tool_call_id: call_id.clone(),
                content,
            },
        ));
    }

    /// The turn was cancelled before every call ran: each call the assistant
    /// announced that never ran gets a synthesized result, so the transcript stays
    /// a valid conversation and the reply keeps the calls it has results for.
    fn answer_unrun_calls(&mut self, calls: &[ToolCall]) {
        for call in calls {
            let ran = self.transcript.iter().any(|(_, message)| match message {
                Message::Tool { tool_call_id, .. } => *tool_call_id == call.call_id,
                _ => false,
            });
            if ran {
                continue;
            }
            let content = tool_result_text(None, None, false, true, 0, "");
            self.finish_tool(
                &call.call_id,
                EventPayload::ToolFinished {
                    call_id: call.call_id.clone(),
                    exit_code: None,
                    signal: None,
                    timed_out: false,
                    interrupted: true,
                    shell_reset: false,
                    cwd: None,
                    duration_ms: 0,
                    output_inline: String::new(),
                    output_path: None,
                    output_bytes: 0,
                    output_lines: 0,
                    binary: false,
                },
                content,
            );
        }
    }

    fn mint(&self, prefix: &str) -> String {
        let n = self.next_id.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}_{n}")
    }
}

/// `sha256:<hex>`, the blob reference shape the log stores.
pub(crate) fn blob_ref(hash: &Sha256Hex) -> BlobRef {
    BlobRef::new(format!("sha256:{hash}"))
}

/// The one thing a set of reaped records says about the turn's command. A
/// stopped group is the strongest answer, and a gone one the weakest.
fn leftover_of(reaped: &[Reaped]) -> Option<crate::recover::Leftover> {
    use crate::recover::Leftover;
    let rank = |leftover: &Leftover| match leftover {
        Leftover::Stopped => 2,
        Leftover::LeftAlone => 1,
        Leftover::Ended => 0,
    };
    reaped
        .iter()
        .map(|reaped| match reaped {
            Reaped::Stopped { .. } => Leftover::Stopped,
            Reaped::Unverified { .. } => Leftover::LeftAlone,
            Reaped::Gone => Leftover::Ended,
        })
        .max_by_key(rank)
}

fn last_req(slot: &Mutex<Option<ReqId>>) -> ReqId {
    slot.lock()
        .expect("the request slot is only locked here")
        .clone()
        .unwrap_or_else(|| ReqId::from("req_unknown"))
}

/// A round that reached `model.response` always has a finish reason; the fallback
/// only covers a reply cut short by cancellation.
fn finish_of(reply: &Reply) -> FinishReason {
    reply
        .finish
        .clone()
        .unwrap_or_else(|| FinishReason::new(FinishReason::STOP))
}

/// The reply as the provider sent it, hashed: the log keeps the reference so a
/// transcript can be rebuilt without storing the text twice.
fn raw_blob(reply: &Reply) -> BlobRef {
    let raw = serde_json::json!({
        "text": reply.text,
        "tool_calls": reply.calls(),
        "finish_reason": reply.finish.as_ref().map(FinishReason::as_str),
        "usage": reply.usage,
    });
    let bytes = serde_json::to_vec(&raw).unwrap_or_default();
    blob_ref(&sha256_hex(&bytes))
}

/// The broadcast view of one delta, or `None` for a delta that carries no content
/// of its own: `finish` is the reply's, and the reply is what `model.response`
/// records.
fn delta_event(req_id: &ReqId, delta: &ModelDelta) -> Option<EventPayload> {
    let (text, tool_call_delta) = match delta {
        ModelDelta::Text { text } => (Some(text.clone()), None),
        ModelDelta::ToolCall {
            index,
            id,
            name,
            arguments,
        } => (
            None,
            Some(ToolCallDelta {
                index: *index,
                id: id.clone(),
                name: name.clone(),
                arguments: arguments.clone(),
            }),
        ),
        ModelDelta::Finish { .. } => return None,
    };
    Some(EventPayload::ModelDelta {
        req_id: req_id.clone(),
        text,
        tool_call_delta,
    })
}

/// What one model round produced.
enum Round {
    Reply(Reply),
    /// The turn was cancelled while the reply was streaming.
    Interrupted(Reply),
    Failed(Error),
}

/// A sink failure that has to reach the person running the turn.
///
/// The turn is not closed: the log cannot take a `turn.finished` it would trust
/// either, so the session stops mid-turn and recovery finishes it the next time
/// the session is opened.
fn store_error(error: SinkError) -> Error {
    Error::Other(format!("the session log could not be written: {error}"))
}

/// What the model said, assembled from its deltas.
#[derive(Clone, Debug)]
struct Reply {
    req_id: ReqId,
    text: String,
    calls: BTreeMap<u32, PartialCall>,
    finish: Option<FinishReason>,
    usage: Usage,
    latency_ms: u64,
    raw_blob: BlobRef,
}

impl Default for Reply {
    fn default() -> Self {
        Self {
            req_id: ReqId::from("req_unknown"),
            text: String::new(),
            calls: BTreeMap::new(),
            finish: None,
            usage: Usage::default(),
            latency_ms: 0,
            raw_blob: BlobRef::new(String::new()),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct PartialCall {
    call_id: Option<CallId>,
    name: Option<String>,
    arguments: String,
}

impl Reply {
    fn apply(&mut self, delta: ModelDelta) {
        match delta {
            ModelDelta::Text { text } => self.text.push_str(&text),
            ModelDelta::ToolCall {
                index,
                id,
                name,
                arguments,
            } => {
                let call = self.calls.entry(index).or_default();
                if let Some(id) = id {
                    call.call_id = Some(id);
                }
                if let Some(name) = name {
                    call.name = Some(name);
                }
                if let Some(arguments) = arguments {
                    call.arguments.push_str(&arguments);
                }
            }
            ModelDelta::Finish {
                finish_reason,
                usage,
            } => {
                self.finish = Some(finish_reason);
                self.usage = usage;
            }
        }
    }

    /// The calls in the order the model made them. A call that arrived without an
    /// id still counts, so the transcript keeps one result per call.
    fn calls(&self) -> Vec<ToolCall> {
        self.calls
            .values()
            .map(|call| ToolCall {
                call_id: call
                    .call_id
                    .clone()
                    .unwrap_or_else(|| CallId::from("call_unknown")),
                name: call.name.clone().unwrap_or_default(),
                arguments_raw: call.arguments.clone(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use servo_plugin_api::Reaped;

    use super::leftover_of;
    use crate::recover::Leftover;

    #[test]
    fn a_record_the_executor_could_not_verify_still_says_something() {
        let reaped = [Reaped::Unverified {
            pid: 10,
            reason: "the group started 3600s away from the record".to_owned(),
        }];
        assert_eq!(leftover_of(&reaped), Some(Leftover::LeftAlone));
    }

    /// Two records for one turn is not the shape the loop produces, but a
    /// triggered sandbox could reconcile more than one: the strongest answer is
    /// the one the result should carry.
    #[test]
    fn a_stopped_group_outranks_one_whose_fate_is_unknown() {
        let reaped = [
            Reaped::Unverified {
                pid: 10,
                reason: "the group started 3600s away from the record".to_owned(),
            },
            Reaped::Stopped { pid: 11 },
        ];
        assert_eq!(leftover_of(&reaped), Some(Leftover::Stopped));
    }

    #[test]
    fn nothing_left_running_says_nothing_worth_saying() {
        assert_eq!(leftover_of(&[]), None);
        assert_eq!(leftover_of(&[Reaped::Gone]), Some(Leftover::Ended));
        assert_eq!(
            leftover_of(&[
                Reaped::Gone,
                Reaped::Unverified {
                    pid: 10,
                    reason: "the group started 3600s away from the record".to_owned(),
                }
            ]),
            Some(Leftover::LeftAlone)
        );
    }
}
