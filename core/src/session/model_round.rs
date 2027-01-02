//! One model round: build the request, attempt and stream it, record the reply.

use futures::stream::BoxStream;
use servo_agent_plugin_sdk::{ModelRef, NoticeKind};

use super::*;
use crate::changed_messages::{self, logged_view};
use crate::metering::{self, Try};
use crate::own_text::OwnText;
use crate::tree::{Bill, OpenRequest};

struct BuiltRequest {
    request: Arc<ModelRequest>,
    message_count: u64,
    message_ids_hash: u64,
    context_policy: Option<String>,
    context_edits: u64,
    messages_blob: Option<BlobRef>,
    tools_blob: Option<BlobRef>,
    thinking_digest: Option<Sha256Hex>,
}

/// What the attempts of one round share.
struct Sending {
    built: BuiltRequest,
    provider: Arc<dyn Provider>,
    redaction: Option<RedactionPass>,
    /// What has arrived of the attempt in flight.
    partial: Mutex<Reply>,
}

/// A request in its wire form, with the hashes its record names.
struct Encoded {
    wire: servo_agent_plugin_sdk::WireRequest,
    system_prompt_sha256: Sha256Hex,
    body_sha256: Sha256Hex,
}

fn context_policy_is_replayable(policy: &dyn ContextPolicy) -> bool {
    let id = policy.id();
    id == servo_agent_plugin_sdk::IDENTITY_CONTEXT_POLICY_ID
        || id == servo_agent_plugin_sdk::EDIT_CONTEXT_POLICY_ID
        || policy.wraps() == Some(servo_agent_plugin_sdk::EDIT_CONTEXT_POLICY_ID)
}

/// One model round of a turn, bound to the session and turn it runs in.
pub(super) struct ModelRound<'a> {
    session: &'a Session,
    turn_id: &'a TurnId,
    retry: RetryPolicy,
}

/// A request that failed, for its record.
#[derive(Clone)]
pub(super) struct Sent {
    pub(super) request: Arc<ModelRequest>,
    /// The last attempt.
    pub(super) req_id: ReqId,
    pub(super) attempts: u32,
    /// Whether the log has already said that this attempt failed.
    pub(super) closed: bool,
}

impl<'a> ModelRound<'a> {
    pub(super) fn new(session: &'a Session, turn_id: &'a TurnId, retry: RetryPolicy) -> Self {
        Self {
            session,
            turn_id,
            retry,
        }
    }

    /// Ask the model one round: build the request, then attempt and stream it.
    ///
    /// `opening` marks the request that opens the turn, the only one a forced
    /// `tool_choice` goes on.
    pub(super) async fn run(&self, cancel: &CancellationToken, opening: bool) -> Round {
        let tree = self.session.place().tree.clone();
        // Before the hooks, one of which may reserve the request, and until its reply
        // is counted: however the round ends, what it reserved does not outlive it.
        let request = tree.request(&self.session.settings.session_id);
        let (round, cache_ttl) = match self.build(cancel, opening).await {
            Ok(built) => {
                let ttl = built.request.cache_ttl;
                let round = self.attempt_until_closed(built, cancel, &request).await;
                (round, ttl)
            }
            Err(round) => (round, None),
        };
        // Cut short or not: what the provider says it used was used.
        if let Round::Reply(reply) | Round::Interrupted(reply) | Round::Failed { said: reply, .. } =
            &round
        {
            request.answered(Bill {
                model: ModelRef::new(
                    &self.session.settings.provider,
                    &self.session.settings.model,
                ),
                usage: reply.usage,
                cache_ttl,
            });
        }
        round
    }

    /// [`attempt`](Self::attempt), which a copy stops when the session it answers a side
    /// question of ends: from then on nobody could count it.
    async fn attempt_until_closed(
        &self,
        built: BuiltRequest,
        cancel: &CancellationToken,
        request: &OpenRequest<'_>,
    ) -> Round {
        let Some(meter) = &self.session.beside else {
            return self.attempt(built, cancel, request).await;
        };
        let stop = cancel.child_token();
        let closing = meter.0.closing();
        let attempt = self.attempt(built, &stop, request);
        tokio::pin!(attempt);
        tokio::select! {
            biased;
            () = closing.cancelled() => stop.cancel(),
            round = &mut attempt => return round,
        }
        attempt.await
    }

    /// Follow the request `req_id` of `bytes`, which is about to go out.
    fn follow(&self, sending: &Sending, req_id: &ReqId, bytes: usize) -> Try {
        let settings = &self.session.settings;
        let asked = metering::Sending {
            req_id: req_id.clone(),
            purpose: None,
            model: ModelRef::new(&settings.provider, &settings.model),
            cache_ttl: sending.built.request.cache_ttl,
            bytes,
            text: None,
        };
        match &self.session.beside {
            Some((meter, purpose)) => meter.follow(metering::Sending {
                req_id: metering::side_id(),
                purpose: Some((*purpose).to_owned()),
                text: Some(OwnText::beside(&sending.built.request)),
                ..asked
            }),
            None => self.session.meter().follow(asked),
        }
    }

    /// Record `reply` in the session that this one is a copy of, when it is one.
    fn answered_beside(&self, sending: &Sending, reply: &Reply) {
        let Some((meter, purpose)) = &self.session.beside else {
            return;
        };
        let settings = &self.session.settings;
        let mut said: String = reply
            .blocks
            .iter()
            .filter_map(|block| match block {
                ReplyBlock::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        // Whole, since a secret can arrive in pieces.
        if let Some(pass) = &sending.redaction {
            pass.text(&mut said);
        }
        meter.answered(metering::Answered {
            req_id: metering::side_id(),
            purpose: (*purpose).to_owned(),
            model: ModelRef::new(&settings.provider, &settings.model),
            finish: reply.finish.clone(),
            usage: reply.usage,
            cache_ttl: sending.built.request.cache_ttl,
            latency_ms: reply.latency_ms,
            text: Some(OwnText::beside(&sending.built.request).answered(said)),
        });
    }

    /// Build the request for this round, running request hooks and redaction.
    async fn build(
        &self,
        cancel: &CancellationToken,
        opening: bool,
    ) -> std::result::Result<BuiltRequest, Round> {
        let snapshot = self.session.context_snapshot();
        let policy_id = self.session.context_policy.id().to_owned();
        let context_edits = snapshot.edits.len() as u64;
        let message_count = self.session.transcript.message_count() as u64;
        let message_ids_hash = self.session.transcript.message_ids_hash();
        let mut request = self.new_request(&snapshot, opening);
        let mut messages_changed = false;
        // Asked once per round rather than per attempt: a hook that describes the
        // request is describing the round, and a retry is the same round sent again.
        if self.session.hooks.has(HookPoint::ModelRequest) {
            let (edited, verdict) = self
                .session
                .hooks
                .run_model_request(ModelRequestInput::new(request), Some(cancel))
                .await;
            request = edited.request;
            messages_changed = true;
            if verdict.is_stop() {
                return Err(Round::Stopped(verdict));
            }
        }
        self.drop_unused_tool_knobs(&mut request);
        if let Some(pass) = self.session.redaction.pass() {
            // Only what it did change is worth a second view to compare against.
            messages_changed |= pass.request(&mut request);
        }
        if let Some(effort) = &request.reasoning_effort
            && let Err(error) = self.session.accept_effort(effort)
        {
            return Err(unsent(error));
        }
        if let Some(effort) = &request.reasoning_effort {
            self.note_unknown_effort(effort);
        }
        // After the hooks and the redaction, so a hook that rewrote the messages is
        // answered for too, and before the request is recorded, so what
        // `messages_blob` gives back is what goes out.
        let left_out = self
            .session
            .leave_out_refused_attachments(&mut request.messages);
        if !left_out.is_empty() {
            messages_changed = true;
            self.note_left_out(&left_out);
        }
        request.media = self
            .session
            .load_media(&request.messages)
            .await
            .map_err(unsent)?;
        // The transcript plus the recorded policy id and edit count reproduce a
        // built-in policy's view on replay. A hook, host redaction, refused
        // attachments, or a custom policy can change what goes out independently
        // of the log, so those store what differs in a blob and cite it.
        let replayable = context_policy_is_replayable(self.session.context_policy.as_ref());
        let logged = (messages_changed || !replayable)
            .then(|| logged_view(snapshot, Some(&policy_id)))
            .filter(|logged| !replayable || request.messages != *logged);
        let (mut request, thinking_digest) = self.mark_thinking(request).await.map_err(unsent)?;
        self.session.check_thinking_switch(&request);
        // Counted in the session's own prompt, so it says nothing of one a hook wrote.
        if !request.cache_markers || request.system_prompt != self.session.prompt.text() {
            request.shared_prompt = None;
        }
        let request = Arc::new(request);
        let (messages_blob, tools_blob) = self
            .session
            .store_request(&request, logged)
            .await
            .map_err(unsent)?;
        Ok(BuiltRequest {
            request,
            message_count,
            message_ids_hash,
            context_policy: Some(policy_id),
            context_edits,
            messages_blob,
            tools_blob,
            thinking_digest,
        })
    }

    /// Mark the replies whose thinking goes back, and answer the digest that says
    /// what this request's own reply is made from, where the API's rule needs one.
    async fn mark_thinking(
        &self,
        mut request: ModelRequest,
    ) -> Result<(ModelRequest, Option<Sha256Hex>)> {
        request.replay_thinking.clear();
        if thinking_rule(&self.session.settings.api).is_none() {
            return Ok((request, None));
        }
        let memory = Arc::clone(&self.session.thinking);
        let api = self.session.settings.api.clone();
        let provider = self.session.settings.provider.clone();
        let model = self.session.settings.model.clone();
        let encoder_version = self.session.provider.encoder_version();
        blocking(move || {
            let to = Recipient {
                api: &api,
                provider: &provider,
                model: &model,
                encoder_version,
            };
            let digest = memory
                .lock()
                .expect("no holder of the memory panics")
                .mark(&mut request, &to)
                .map_err(|error| Error::Invalid(format!("the request is not json: {error}")))?;
            Ok((request, digest))
        })
        .await
    }

    /// Send no thinking recorded so far again, after the provider refused some,
    /// and build the same request without it.
    async fn drop_thinking(&self, built: &mut BuiltRequest, req_id: ReqId) -> Result<()> {
        {
            let mut memory = self
                .session
                .thinking
                .lock()
                .expect("no holder of the memory panics");
            if let Some(through) = memory.newest().cloned() {
                let dropped = CommittedPayload::ThinkingDropped { req_id, through };
                memory.apply(&EventPayload::from(dropped.clone()));
                self.session.emitter.commit(dropped);
            }
        }
        let (request, digest) = self
            .mark_thinking(ModelRequest::clone(&built.request))
            .await?;
        built.request = Arc::new(request);
        built.thinking_digest = digest;
        Ok(())
    }

    /// The request as the session would send it, before hooks and redaction.
    fn new_request(
        &self,
        snapshot: &servo_agent_plugin_sdk::SessionSnapshot,
        opening: bool,
    ) -> ModelRequest {
        let mut request = ModelRequest::new(
            self.session.prompt.text().to_owned(),
            self.session.context_policy.view(snapshot),
            self.session.request_tools(),
            self.session.request_params(opening),
            self.session.effective_effort().cloned(),
            self.session.settings.reasoning.caching == CacheMode::Markers,
            servo_agent_plugin_sdk::Media::default(),
        );
        let profile = &self.session.settings.reasoning;
        request.dialect = profile.dialect;
        request.max_output_tokens = profile.max_output_tokens;
        request.cache_ttl = self.session.cache_ttl().filter(|_| request.cache_markers);
        request.shared_prompt = self
            .session
            .prompt
            .shared()
            .filter(|_| request.cache_markers)
            .and_then(|bytes| u64::try_from(bytes).ok());
        request.cache_key = (profile.cache_key || takes_cache_key(&self.session.settings.api))
            .then(|| self.session.cache_key());
        request
    }

    /// The tool knobs were filled in before the hooks ran. An endpoint rejects
    /// them on a request with no tool, so when a hook left none, those still
    /// as the profile set them come off. One a hook wrote itself differs and
    /// stays. `strict_tools` needs nothing: it only rewrites the tools sent.
    fn drop_unused_tool_knobs(&self, request: &mut ModelRequest) {
        if request.tools.is_empty() {
            let configured = &self.session.settings.reasoning.request;
            request.params.retain(|key, value| {
                !matches!(key.as_str(), "tool_choice" | "parallel_tool_calls")
                    || configured.get(key) != Some(value)
            });
        }
    }

    /// Warn, once a turn, that attachments were left out of the request.
    fn note_left_out(&self, left_out: &BTreeSet<Part>) {
        if self
            .session
            .turn
            .degrade_noted
            .swap(true, Ordering::Relaxed)
        {
            return;
        }
        let refused = &self.session.settings.reasoning.refused_parts;
        let listed_without: BTreeSet<_> = left_out
            .iter()
            .filter_map(|part| refused.get(part))
            .map(|source| source.as_str())
            .collect();
        let listed_without: Vec<_> = listed_without.into_iter().collect();
        self.session.emitter.commit(CommittedPayload::Warning {
            code: ATTACHMENTS_WARNING.to_owned(),
            message: format!(
                "{} attachments already in this conversation were left out of the request: \
                 provider {} model {} {}. They stay in the log and are sent again to a \
                 model that takes them",
                left_out
                    .iter()
                    .map(|part| part.as_str())
                    .collect::<Vec<_>>()
                    .join(" and "),
                self.session.settings.provider,
                self.session.settings.model,
                match listed_without.as_slice() {
                    [] => "is declared not to accept them".to_owned(),
                    sources => format!(
                        "is listed without that input in {}, and naming it in \
                         capabilities.parts overrides it",
                        sources.join(" and ")
                    ),
                },
            ),
            hint: Some(
                "remove those attachments from the conversation, or switch to a model that accepts them"
                    .to_owned(),
            ),
        });
    }

    /// Say once per model that nothing lists the levels it takes, so the one that is
    /// sent may be refused or ignored.
    fn note_unknown_effort(&self, effort: &ReasoningEffort) {
        let settings = &self.session.settings;
        if settings.reasoning.knows_efforts() {
            return;
        }
        let first = self
            .session
            .effort_noted
            .lock()
            .expect("no holder of the set panics")
            .insert((settings.provider.clone(), settings.model.clone()));
        if first {
            self.session.emitter.commit(CommittedPayload::Warning {
                code: EFFORT_WARNING.to_owned(),
                message: format!(
                    "nothing lists the reasoning levels provider {} model {} takes, so {effort} \
                     is sent as it is and the endpoint may refuse or ignore it",
                    settings.provider, settings.model
                ),
                hint: Some(REASONING_CAPABILITIES_HINT.to_owned()),
            });
        }
    }

    /// Send the built request with retries and fold the streamed reply.
    async fn attempt(
        &self,
        built: BuiltRequest,
        cancel: &CancellationToken,
        request: &OpenRequest<'_>,
    ) -> Round {
        let mut sending = Sending {
            built,
            provider: Arc::clone(&self.session.provider),
            redaction: self.session.redaction.pass(),
            partial: Mutex::new(Reply::default()),
        };
        let last: Mutex<Option<ReqId>> = Mutex::new(None);
        let attempts = AtomicU32::new(0);
        let emitter = &self.session.emitter;

        let policy = &self.retry;
        let commit_retry = |error: &Error, max_attempts, retry_in_ms| {
            // The same boundary `record_failure` crosses, for the same reason.
            let redacted = self.session.redaction.redact_error(error.clone());
            emitter.commit(CommittedPayload::ModelRetry {
                req_id: last_req(&last),
                // Counted across both sends, which a retry notice is not.
                attempt: attempts.load(Ordering::Relaxed),
                max_attempts: Some(max_attempts),
                error_kind: error_kind(error),
                status: error.status(),
                retry_in_ms,
                message: Some(redacted.to_string()),
            });
        };

        let outcome = loop {
            // Each send gets every attempt the policy allows.
            let max_attempts = attempts
                .load(Ordering::Relaxed)
                .saturating_add(policy.max_attempts);
            let attempt = || {
                let n = attempts.fetch_add(1, Ordering::Relaxed) + 1;
                let req_id = ReqId::from(self.session.mint("req"));
                *last.lock().expect("the request slot is only locked here") = Some(req_id.clone());
                self.send(&sending, n, req_id, cancel.clone(), request)
            };
            let outcome = attempt_with_retry(policy, cancel, attempt, |notice| {
                commit_retry(&notice.error, max_attempts, notice.retry_in_ms());
            })
            .await;
            // Sent again once at most: the next request carries no thinking.
            match outcome {
                Err(error)
                    if error.is_thinking_rejected()
                        && !sending.built.request.replay_thinking.is_empty() =>
                {
                    let max_attempts = attempts
                        .load(Ordering::Relaxed)
                        .saturating_add(policy.max_attempts);
                    commit_retry(&error, max_attempts, 0);
                    let dropped = self
                        .drop_thinking(&mut sending.built, last_req(&last))
                        .await;
                    if let Err(error) = dropped {
                        break Err(error);
                    }
                }
                outcome => break outcome,
            }
        };

        let arrived = || {
            sending
                .partial
                .lock()
                .expect("the reply slot is only locked here")
                .clone()
        };
        match outcome {
            Ok(Some(reply)) => Round::Reply(reply),
            Ok(None) => {
                let partial = arrived();
                Round::Interrupted(Reply {
                    req_id: last_req(&last),
                    ..partial
                })
            }
            Err(error) => {
                let req_id = last_req(&last);
                let said = Reply {
                    req_id: req_id.clone(),
                    ..arrived()
                };
                let sent = Sent {
                    request: Arc::clone(&sending.built.request),
                    req_id,
                    attempts: attempts.load(Ordering::Relaxed),
                    closed: false,
                };
                Round::Failed {
                    error,
                    said,
                    sent: Some(sent),
                }
            }
        }
    }

    /// One attempt: encode the request, record it, send it, and fold the reply.
    async fn send(
        &self,
        sending: &Sending,
        attempt: u32,
        req_id: ReqId,
        cancel: CancellationToken,
        request: &OpenRequest<'_>,
    ) -> Result<Reply> {
        let Sending {
            built, provider, ..
        } = sending;
        let encoded = encode(Arc::clone(provider), Arc::clone(&built.request)).await?;
        self.commit_request(sending, attempt, &req_id, &encoded)?;
        // The retries of one round are one request.
        if attempt == 1 {
            request.sent();
        }

        let sent = self.follow(sending, &req_id, encoded.wire.body.len());
        let reply = provider.send(encoded.wire, cancel);
        match self.read(sending, req_id, reply, &sent).await {
            Ok(reply) => {
                if sent.finished() {
                    self.answered_beside(sending, &reply);
                }
                Ok(reply)
            }
            Err(error) => {
                sent.failed(&error);
                Err(error)
            }
        }
    }

    /// Fold the reply to the request `req_id` until it says why it ends.
    async fn read(
        &self,
        sending: &Sending,
        req_id: ReqId,
        reply: impl Future<Output = Result<BoxStream<'static, Result<ModelDelta>>>>,
        sent: &Try,
    ) -> Result<Reply> {
        let Sending {
            built,
            redaction,
            partial,
            ..
        } = sending;
        *partial.lock().expect("the reply slot is only locked here") = Reply::default();
        let started = Instant::now();
        let mut stream = reply.await?;
        let thought_ms = self
            .fold_stream(&mut stream, &req_id, redaction.as_ref(), partial, sent)
            .await?;
        let reply = Reply {
            req_id: req_id.clone(),
            context_edits: built.context_edits as usize,
            latency_ms: started.elapsed().as_millis() as u64,
            thought_ms,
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
        Ok(reply)
    }

    /// Commit the record of one attempt's request.
    fn commit_request(
        &self,
        sending: &Sending,
        attempt: u32,
        req_id: &ReqId,
        encoded: &Encoded,
    ) -> Result<()> {
        let (emitter, settings) = (&self.session.emitter, &self.session.settings);
        let built = &sending.built;
        let record = CommittedPayload::ModelRequest {
            turn_id: self.turn_id.clone(),
            req_id: req_id.clone(),
            attempt,
            provider: settings.provider.clone(),
            api: settings.api.clone(),
            encoder_version: sending.provider.encoder_version(),
            model: settings.model.clone(),
            reasoning_effort: built.request.reasoning_effort.clone(),
            cache_markers: built.request.cache_markers,
            message_ids: Vec::new(),
            message_count: built.message_count,
            message_ids_hash: built.message_ids_hash,
            context_policy: built.context_policy.clone(),
            context_edits: built.context_edits,
            messages_blob: built.messages_blob.clone(),
            tools_blob: built.tools_blob.clone(),
            params: built.request.params.clone(),
            system_prompt_sha256: encoded.system_prompt_sha256.clone(),
            body_sha256: encoded.body_sha256.clone(),
            body_len: encoded.wire.body.len() as u64,
            dialect: built.request.dialect,
            max_output_tokens: built.request.max_output_tokens,
            cache_ttl: built.request.cache_ttl,
            shared_prompt: built.request.shared_prompt,
            cache_key: built.request.cache_key.clone(),
            thinking_digest: built.thinking_digest.clone(),
        };
        if thinking_rule(&settings.api).is_some() {
            self.session
                .thinking
                .lock()
                .expect("no holder of the memory panics")
                .apply(&EventPayload::from(record.clone()));
        }
        emitter.commit(record);
        *self
            .session
            .last_request
            .lock()
            .expect("no holder of it panics") =
            LastRequest::sent(now_ms(), built.request.cache_ttl);
        // A request the log could not take must not reach the network:
        // this runs on every attempt, so a retry cannot slip past it.
        if let Some(error) = emitter.failure() {
            return Err(store_error(error));
        }
        Ok(())
    }

    /// Fold a reply's stream into `partial`, showing each delta as it arrives.
    /// Answers how long the model spent reasoning.
    async fn fold_stream(
        &self,
        stream: &mut BoxStream<'static, Result<ModelDelta>>,
        req_id: &ReqId,
        redaction: Option<&RedactionPass>,
        partial: &Mutex<Reply>,
        sent: &Try,
    ) -> Result<Option<u64>> {
        let emitter = &self.session.emitter;
        let mut thinking: Option<Instant> = None;
        let mut thought_ms = None;
        let mut stream_error = None;
        let mut redacted_stream = StreamedReply::default();
        let mut tool_slots = ToolCallSlots::default();
        while let Some(delta) = futures::StreamExt::next(stream).await {
            let mut delta = match delta {
                Ok(ModelDelta::Notice { message, models }) => {
                    self.session.note_from_model(&message, &models);
                    continue;
                }
                Ok(delta) => {
                    sent.heard(&delta);
                    tool_slots.admit(delta)
                }
                Err(error) => {
                    stream_error = Some(error);
                    break;
                }
            };
            // Before anything shows or keeps it: an endpoint can repeat a thought
            // in the data that goes with it.
            if let Some(pass) = redaction
                && thinking_rule(&self.session.settings.api).is_some()
            {
                pass.provider_data(&mut delta);
            }
            // With a redactor active, each field streams through its own
            // holdback buffer: safe prefixes go out as they arrive, while a
            // tail that may still complete a secret stays buffered. A later
            // field waits while an earlier one is still holding bytes so the
            // live transcript never shows answer text or a tool call ahead
            // of the reasoning or prose it follows.
            match redaction {
                Some(pass) => {
                    for event in redacted_stream.push(req_id, &delta, pass) {
                        emitter.transient(event);
                    }
                }
                None => {
                    if let Some(event) = delta_event(req_id, &delta) {
                        emitter.transient(event);
                    }
                }
            }
            // Measured as the window the model spent reasoning, not as the
            // wait before it started: a surface counting a thought it is
            // watching and a log reporting one that already passed are the
            // same clock, and the window is the number a reader wants.
            match (&thinking, matches!(delta, ModelDelta::Reasoning(_))) {
                (None, true) => thinking = Some(Instant::now()),
                (Some(since), false) if thought_ms.is_none() => {
                    thought_ms = Some(since.elapsed().as_millis() as u64);
                }
                _ => {}
            }
            let mut shared = partial.lock().expect("the reply slot is only locked here");
            shared.apply(delta);
            // The window is closed on the shared reply as soon as it ends,
            // not copied out of these locals on success alone: a stream that
            // is interrupted or fails still has a thought that was measured,
            // and the surface has already drawn it counting.
            shared.thought_ms = thought_ms;
        }
        if let Some(pass) = redaction {
            for event in redacted_stream.finish(req_id, pass) {
                emitter.transient(event);
            }
            let snapshot = partial
                .lock()
                .expect("the reply slot is only locked here")
                .clone();
            for event in
                redacted_tool_call_events(req_id, &snapshot, &redacted_stream.tool_calls, pass)
            {
                emitter.transient(event);
            }
        }
        if let Some(error) = stream_error {
            return Err(error);
        }
        // A reply that streamed nothing but thoughts never left the window,
        // so the window is closed here instead, and on the shared reply as
        // well: a stream that ends without a reason is a failure the caller
        // reports, and it still took the time it took to think.
        let thought_ms =
            thought_ms.or_else(|| thinking.map(|since| since.elapsed().as_millis() as u64));
        partial
            .lock()
            .expect("the reply slot is only locked here")
            .thought_ms = thought_ms;
        Ok(thought_ms)
    }
}

/// A round that failed before anything was asked of the model, so nothing was
/// said.
fn unsent(error: Error) -> Round {
    Round::Failed {
        error,
        said: Reply::default(),
        sent: None,
    }
}

/// Encoding and hashing walk the whole conversation, so they run off the thread
/// every session is driven on.
async fn encode(provider: Arc<dyn Provider>, request: Arc<ModelRequest>) -> Result<Encoded> {
    blocking(move || {
        let wire = provider.encode(&request)?;
        // Hashed from what is about to be sent, not from the session's
        // prompt: a `model.request` hook may have rewritten it, and
        // the record has to name the text the model will actually read.
        let system_prompt_sha256 = sha256_hex(request.system_prompt.as_bytes());
        let body_sha256 = sha256_hex(&wire.body);
        Ok(Encoded {
            wire,
            system_prompt_sha256,
            body_sha256,
        })
    })
    .await
}

/// The blobs a request's message list and tool list are stored in.
///
/// The messages are stored only when replay cannot recompute them from the
/// transcript and the recorded context policy, as what differs from the `logged`
/// ones; the tool list always, because the text of the built-in one changes with a
/// release and with the config.
fn stored_lists(
    store: &dyn BlobStore,
    request: &ModelRequest,
    logged: Option<&[Message]>,
) -> Result<(Option<BlobRef>, Option<BlobRef>)> {
    let mut messages = None;
    if let Some(logged) = logged {
        let bytes = changed_messages::to_bytes(logged, &request.messages).map_err(|error| {
            Error::Other(format!(
                "the messages a hook wrote could not be serialized: {error}"
            ))
        })?;
        messages = Some(store.write(&bytes).map_err(|error| {
            Error::Other(format!(
                "the messages a hook wrote could not be stored: {error}"
            ))
        })?);
    }
    let tools = store
        .write(&listed(&request.tools, "tools")?)
        .map_err(|error| Error::Other(format!("the tool list could not be stored: {error}")))?;
    Ok((messages, Some(tools)))
}

impl Session {
    /// Tell the person what a provider said beside its reply.
    fn note_from_model(&self, message: &str, models: &[String]) {
        let clean = |text: &str| self.redaction.redact_text(text);
        self.emitter.commit(CommittedPayload::Notice {
            kind: NoticeKind::Feedback,
            message: clean(message),
            models: models.iter().map(|model| clean(model)).collect(),
        });
    }

    /// Record a round that failed, answering the error as it may be shown.
    pub(super) fn record_model_failure(&self, error: Error, sent: &Sent) -> Error {
        let emitter = &self.emitter;
        // Provider errors can echo the key or a URL credential, so they
        // cross the same boundary as model text before being recorded.
        let redacted = self.redaction.redact_error(error);
        emitter.commit(CommittedPayload::ModelError {
            req_id: sent.req_id.clone(),
            error_kind: error_kind(&redacted),
            status: redacted.status(),
            message: redacted.to_string(),
        });
        // An endpoint that refuses a request carrying a file, for a model
        // nobody said refuses files, is most likely telling us the model
        // cannot read it. Said once, where the person can act on it. A list
        // another source narrowed counts as nobody saying: what it rules out
        // never reaches the request.
        if !self.settings.reasoning.declares_parts()
            && matches!(redacted.status(), Some(400 | 415 | 422))
            && sent.request.messages.iter().any(carries_attachment)
        {
            emitter.commit(CommittedPayload::Warning {
                code: ATTACHMENTS_WARNING.to_owned(),
                message: format!(
                    "the endpoint refused a request that carried an attachment; if \
                     {} cannot read images, PDFs, or audio, {PARTS_CAPABILITIES_HINT} so \
                     servo refuses them before sending",
                    self.settings.model
                ),
                hint: Some(
                    "declare the model's accepted input kinds in providers.<name>.capabilities.parts, or switch to a model that reads the attachment"
                        .to_owned(),
                ),
            });
        }
        redacted
    }

    /// Store what a replay of `request` cannot recompute: a system prompt a hook
    /// wrote, and the lists [`stored_lists`] names. Off the runtime, since a list
    /// can be the whole conversation.
    async fn store_request(
        &self,
        request: &Arc<ModelRequest>,
        logged: Option<Vec<Message>>,
    ) -> Result<(Option<BlobRef>, Option<BlobRef>)> {
        let Some(store) = self.settings.blobs.clone() else {
            return Ok((None, None));
        };
        // The record names the hash of the text about to be sent, so a hook that
        // replaced the prompt leaves a hash whose bytes were never written: the
        // session stored the prompt it started with, not this one. A store that
        // cannot take it fails the round rather than cite what cannot be read.
        let store_prompt = request.system_prompt != self.prompt.text();
        let request = Arc::clone(request);
        blocking(move || {
            if store_prompt {
                store
                    .write(request.system_prompt.as_bytes())
                    .map_err(|error| {
                        Error::Other(format!(
                            "the system prompt a hook wrote could not be stored: {error}"
                        ))
                    })?;
            }
            stored_lists(&*store, &request, logged.as_deref())
        })
        .await
    }

    /// Hash the canonical parsed reply the log verifies against, without storing
    /// a second copy of data the event already carries.
    pub(super) fn parsed_reply_hash_for(&self, reply: &Reply, finish: &FinishReason) -> Sha256Hex {
        let parsed =
            crate::response::ParsedReply::from_reply(reply.blocks(), finish.clone(), reply.usage)
                .with_reasoning(reply.reasoning_details.clone(), reply.reasoning_field);
        sha256_hex(&parsed.to_bytes())
    }

    /// Record what the model said, hashing the canonical parsed reply so the
    /// inline blocks, finish reason, and usage are verified without a second copy.
    pub(super) async fn record(
        &mut self,
        reply: Reply,
        interrupted: bool,
        cancel: &CancellationToken,
    ) -> Vec<ToolCall> {
        // Redact before anything about the reply is written or shown: the parsed
        // reply blob, the event, the transcript, and the hooks all see the same
        // scrubbed reply, while the calls handed back to run keep their original
        // arguments so a command that needs a credential can still use it.
        let mut reply = reply;
        let original_calls = reply.calls();
        let mut redacted = false;
        if let Some(pass) = self.redaction.pass() {
            let said = reply.blocks();
            let (mut thoughts, mut words) = (Vec::new(), Vec::new());
            for block in &mut reply.blocks {
                match block {
                    ReplyBlock::Reasoning { text, .. } => thoughts.push(text),
                    ReplyBlock::Text { text, .. } => words.push(text),
                    ReplyBlock::ToolCall { .. } => {}
                }
            }
            pass.run_together(thoughts);
            redacted = pass.reply_text(words);
            pass.details(&mut reply.reasoning_details);
            // Who served it and why it ended are the endpoint's own strings too.
            if let Some(served) = &mut reply.served {
                pass.optional(&mut served.model);
                pass.optional(&mut served.system_fingerprint);
                pass.optional(&mut served.service_tier);
                if let Some(routed) = &mut served.routed {
                    pass.text(&mut routed.router);
                    for model in &mut routed.models {
                        pass.text(model);
                    }
                }
            }
            if let Some(finish) = &mut reply.finish {
                let mut ending = finish.as_str().to_owned();
                if pass.text(&mut ending) {
                    *finish = FinishReason::new(ending);
                }
            }
            for call in reply.calls.values_mut() {
                pass.optional(&mut call.name);
                pass.arguments(&mut call.arguments);
            }
            // The signatures are for what the model said, and this reply no longer
            // says it.
            if thinking_rule(&self.settings.api).is_some() && reply.blocks() != said {
                for block in &mut reply.blocks {
                    match block {
                        ReplyBlock::Text { opaque, .. } if signs_text(&self.settings.api) => {
                            *opaque = None;
                        }
                        ReplyBlock::Reasoning { opaque, .. } => *opaque = None,
                        _ => {}
                    }
                }
                for call in reply.calls.values_mut() {
                    call.opaque = None;
                }
            }
        }
        let finish = finish_of(&reply);
        let reply_sha256 = self.parsed_reply_hash_for(&reply, &finish);
        let calls = reply.calls();
        if self.hooks.has(HookPoint::ModelResponse) {
            // Read-only: the reply is what the model said, so a hook may watch it
            // and may not edit the transcript's account of it.
            let seen = ModelReply::from_blocks(reply.blocks(), finish.clone(), reply.usage);
            self.hooks
                .run_model_response(ModelResponseInput::new(seen), Some(cancel))
                .await;
        }
        // After the hooks, so the one that reports the failure this reply
        // recovers from still reads it.
        if self.rejected_for_length {
            self.set_rejected_for_length(false);
        }
        let msg_id = MsgId::from(self.mint("msg"));
        // Set before the commit and cleared once the transcript holds the reply:
        // the sink the commit hands the event to can panic, and a log that names
        // these calls with no transcript behind them is what `abandon_turn` has to
        // answer for.
        let blocks = reply.blocks();
        self.turn.last_reply = Some(LastReply::of(&blocks, redacted));
        self.turn.announcing = Some(calls.clone());
        let payload = CommittedPayload::ModelResponse {
            req_id: reply.req_id,
            msg_id,
            blocks,
            reasoning_details: reply.reasoning_details,
            reasoning_field: reply.reasoning_field,
            served: reply.served,
            finish_reason: finish,
            usage: reply.usage,
            latency_ms: reply.latency_ms,
            thought_ms: reply.thought_ms,
            reply_blob: None,
            reply_sha256: Some(reply_sha256),
            interrupted,
        };
        let applied = EventPayload::from(payload.clone());
        self.emitter.commit(payload);
        // A reply that reports no usage (zero, or an interrupted one) says nothing
        // about the context's size, so the last reading stands.
        if reply.usage.input_tokens > 0 {
            self.last_usage = Some(reply.usage);
            self.measured_edits = reply.context_edits;
        }
        self.thinking
            .lock()
            .expect("no holder of the memory panics")
            .apply(&applied);
        self.transcript.apply(&applied);
        self.turn.announcing = None;
        original_calls
    }
}
