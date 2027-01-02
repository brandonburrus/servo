//! What every request used, also when no provider said so.
//!
//! A provider reports what a request used when its reply ends. One that is interrupted,
//! breaks off, or takes too long never gets there and may be billed all the same, so each
//! [`Try`] that goes out is followed until it ends one way or the other. The contract is
//! `spec/tech/usage-records.md`.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use servo_agent_plugin_sdk::kept::{KeptRequest, KeptUsage};
use servo_agent_plugin_sdk::protocol::connection::RequestUsed;
use servo_agent_plugin_sdk::{
    CacheTtl, CommittedPayload, Error, Event, EventPayload, EventSink, FinishReason, ModelDelta,
    ModelRef, ReqId, SessionId, Usage, calibration, counts_as_request, estimate_tokens, scaled,
};
use tokio_util::sync::CancellationToken;

use crate::events::Emitter;
use crate::own_text::OwnText;
use crate::store::{keep, requests_of, today};
use crate::tree::{Bill, Tree};

/// Where what a session's requests used is recorded and counted.
#[derive(Clone, Debug)]
pub(crate) struct Meter {
    emitter: Emitter,
    tree: Tree,
    session: SessionId,
    /// The session's folder, when what its requests said is kept there.
    folder: Option<PathBuf>,
}

/// What requests used that no session made, for a [`Meter::alone`].
#[derive(Default)]
pub(crate) struct Used(Mutex<Vec<Event>>);

impl EventSink for Used {
    fn write(&self, event: Event) -> io::Result<()> {
        let mut events = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        events.push(event);
        Ok(())
    }
}

impl Used {
    /// One record for each request.
    pub(crate) fn requests(&self) -> Vec<KeptRequest> {
        requests_of(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Write them down under the Servo home `home`, for the reports of what was used.
    pub(crate) fn keep(&self, home: Option<&Path>) -> io::Result<()> {
        let requests = self.requests();
        match home {
            Some(home) if !requests.is_empty() => keep(home, &KeptUsage::new(today(), requests)),
            _ => Ok(()),
        }
    }
}

/// A request that is about to go out.
pub(crate) struct Sending {
    pub(crate) req_id: ReqId,
    /// What it is for, when it is one beside the conversation.
    pub(crate) purpose: Option<String>,
    pub(crate) model: ModelRef,
    pub(crate) cache_ttl: Option<CacheTtl>,
    /// How long its body is.
    pub(crate) bytes: usize,
    /// What it says, when that is kept.
    pub(crate) text: Option<OwnText>,
}

/// A request beside the conversation that was answered.
pub(crate) struct Answered {
    pub(crate) req_id: ReqId,
    pub(crate) purpose: String,
    pub(crate) model: ModelRef,
    pub(crate) finish: Option<FinishReason>,
    pub(crate) usage: Usage,
    pub(crate) cache_ttl: Option<CacheTtl>,
    pub(crate) latency_ms: u64,
    /// What it said and what came back, when that is kept.
    pub(crate) text: Option<OwnText>,
}

/// An id for a request beside the conversation.
pub(crate) fn side_id() -> ReqId {
    ReqId::from(format!("side_{}", crate::id::new_id_string()))
}

impl Meter {
    pub(crate) fn new(emitter: Emitter, tree: Tree, session: SessionId) -> Self {
        Self {
            emitter,
            tree,
            session,
            folder: None,
        }
    }

    /// The same, which keeps what requests said in the session's folder.
    pub(crate) fn keeping_in(mut self, folder: Option<&Path>) -> Self {
        self.folder = folder.map(Path::to_path_buf);
        self
    }

    /// Keep what the request `req_id` said, before its record names it.
    fn keep(&self, req_id: &ReqId, text: Option<&OwnText>) {
        let (Some(folder), Some(text)) = (&self.folder, text) else {
            return;
        };
        if let Err(error) = text.keep(folder, req_id) {
            self.emitter.commit(CommittedPayload::Warning {
                code: "request_kept".to_owned(),
                message: format!(
                    "what one of Servo's own requests said could not be kept: {error}"
                ),
                hint: None,
            });
        }
    }

    pub(crate) fn emitter(&self) -> &Emitter {
        &self.emitter
    }

    /// Whether what `model` costs can be counted, or need not be.
    pub(crate) fn counts_cost(&self, model: &ModelRef) -> bool {
        self.tree.counts_cost(&self.session, model)
    }

    /// One with no limits and no others beside it, whose records go to `log`.
    pub(crate) fn alone(log: Arc<dyn servo_agent_plugin_sdk::EventSink>) -> Self {
        Self::new(Emitter::new(log), Tree::new(), SessionId::from("sess_1"))
    }

    /// [`alone`](Self::alone) with `cap`, at `prices`.
    #[cfg(test)]
    pub(crate) fn limited(
        log: Arc<dyn servo_agent_plugin_sdk::EventSink>,
        cap: servo_agent_plugin_sdk::SpendCap,
        prices: servo_agent_plugin_sdk::PriceTable,
    ) -> Self {
        let meter = Self::alone(log);
        meter.tree.configure(&meter.session, cap, prices);
        meter
    }

    /// Cancelled once the session ends.
    pub(crate) fn closing(&self) -> CancellationToken {
        self.emitter.outstanding().closing.clone()
    }

    /// Follow one try from here on, where it leaves.
    pub(crate) fn follow(&self, sending: Sending) -> Try {
        let ours = matches!(
            sending.purpose.as_deref(),
            None | Some(
                servo_agent_plugin_sdk::BTW_PURPOSE | servo_agent_plugin_sdk::HANDOFF_PURPOSE
            )
        );
        let input = self
            .emitter
            .gauge()
            .input_of(&sending.model, sending.bytes, ours);
        let open = Arc::new(Open {
            meter: self.clone(),
            sending,
            state: Mutex::new(State {
                usage: input,
                ..State::default()
            }),
        });
        self.emitter.outstanding().add(&open);
        Try(open)
    }

    /// Record and count for this session, as used for `purpose`, what a copy of another session
    /// used in that one's process.
    pub(crate) fn used_by_other(&self, purpose: &str, used: &RequestUsed) {
        let RequestUsed {
            model,
            usage,
            cache_ttl,
            finish,
            latency_ms,
            ..
        } = used.clone();
        if finish.is_some() {
            return self.answered(Answered {
                req_id: side_id(),
                purpose: purpose.to_owned(),
                model,
                finish,
                usage,
                cache_ttl,
                latency_ms,
                text: None,
            });
        }
        let bill = Bill {
            model: model.clone(),
            usage,
            cache_ttl,
        };
        self.tree.charge(&self.session, bill);
        self.emitter.commit(CommittedPayload::ModelUnfinished {
            req_id: side_id(),
            purpose: Some(purpose.to_owned()),
            provider: model.provider,
            model: model.model,
            usage,
            cache_ttl,
        });
    }

    /// Record a request beside the conversation, and count what it used.
    pub(crate) fn answered(&self, answered: Answered) {
        let Answered {
            req_id,
            purpose,
            model,
            finish,
            usage,
            cache_ttl,
            latency_ms,
            text,
        } = answered;
        let bill = Bill {
            model: model.clone(),
            usage,
            cache_ttl,
        };
        if counts_as_request(Some(&purpose)) {
            self.tree.beside(&self.session, bill);
        } else {
            self.tree.charge(&self.session, bill);
        }
        self.keep(&req_id, text.as_ref());
        self.emitter.commit(CommittedPayload::ModelSideRequest {
            req_id,
            purpose,
            provider: model.provider,
            model: model.model,
            finish_reason: finish.unwrap_or_else(|| FinishReason::new(FinishReason::STOP)),
            usage,
            latency_ms,
            cache_ttl,
        });
    }
}

/// One try of a request, from when it leaves until what it used is known.
///
/// Dropping it before that records an estimate, whatever ended it: a time limit, an
/// interrupt, or a caller that went away.
pub(crate) struct Try(Arc<Open>);

struct Open {
    meter: Meter,
    sending: Sending,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The estimated input, or what the provider said so far.
    usage: Usage,
    /// The bytes of the reply that arrived.
    arrived: usize,
    /// Whether any of the reply did.
    begun: bool,
    /// Whether the provider said what all of it used.
    counted: bool,
    over: bool,
}

impl Try {
    pub(crate) fn heard(&self, delta: &ModelDelta) {
        let mut state = self.0.state();
        let arrived = match delta {
            ModelDelta::Notice { .. } => return,
            ModelDelta::Text(text) => text.text.len(),
            ModelDelta::Reasoning(thought) => thought.text.len(),
            ModelDelta::ToolCall {
                name, arguments, ..
            } => [name, arguments]
                .into_iter()
                .flatten()
                .map(String::len)
                .sum(),
            ModelDelta::Usage(usage) => {
                state.usage = *usage;
                0
            }
            ModelDelta::Finish { usage, .. } => {
                state.usage = *usage;
                state.counted = true;
                0
            }
            _ => 0,
        };
        state.begun = true;
        state.arrived += arrived;
    }

    /// Its answer is in, and whoever asked records that. False when the session ended
    /// first and recorded an estimate.
    pub(crate) fn finished(&self) -> bool {
        !std::mem::replace(&mut self.0.state().over, true)
    }

    /// It failed. One that never reached the provider, or that the provider refused before
    /// any of the reply, used nothing.
    pub(crate) fn failed(&self, error: &Error) {
        let went_out = matches!(
            error,
            Error::Timeout(_) | Error::Stream(_) | Error::Decode(_) | Error::Other(_)
        );
        let mut state = self.0.state();
        state.over |= !state.begun && !went_out;
    }
}

impl Drop for Try {
    fn drop(&mut self) {
        self.0.settle();
    }
}

impl Open {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Record what it used as far as that is known, unless it is over.
    fn settle(&self) {
        let usage = {
            let mut state = self.state();
            if std::mem::replace(&mut state.over, true) {
                return;
            }
            // The record of the reply has it.
            if state.counted && self.sending.purpose.is_none() {
                return;
            }
            let mut usage = state.usage;
            usage.output_tokens = usage.output_tokens.max(estimate_tokens(state.arrived));
            usage
        };
        let Sending {
            req_id,
            purpose,
            model,
            cache_ttl,
            text,
            ..
        } = &self.sending;
        let Meter {
            emitter,
            tree,
            session,
            ..
        } = &self.meter;
        tree.charge(
            session,
            Bill {
                model: model.clone(),
                usage,
                cache_ttl: *cache_ttl,
            },
        );
        self.meter.keep(req_id, text.as_ref());
        emitter.commit(CommittedPayload::ModelUnfinished {
            req_id: req_id.clone(),
            purpose: purpose.clone(),
            provider: model.provider.clone(),
            model: model.model.clone(),
            usage,
            cache_ttl: *cache_ttl,
        });
    }
}

/// The tries of a session that are out.
#[derive(Default)]
pub(crate) struct Outstanding {
    tries: Mutex<Vec<Weak<Open>>>,
    closing: CancellationToken,
}

impl Outstanding {
    fn add(&self, open: &Arc<Open>) {
        let mut tries = self.tries.lock().unwrap_or_else(PoisonError::into_inner);
        tries.retain(|open| open.strong_count() > 0);
        tries.push(Arc::downgrade(open));
    }

    /// Record every try that is still out, before the log closes, and tell those who wait
    /// for one to stop.
    pub(crate) fn close(&self) {
        let tries = std::mem::take(&mut *self.tries.lock().unwrap_or_else(PoisonError::into_inner));
        for open in tries.iter().filter_map(Weak::upgrade) {
            open.settle();
        }
        self.closing.cancel();
    }
}

/// How far the size of a request is from what it is counted as, by model, as the last
/// finished replies of the conversation say.
#[derive(Debug, Default)]
pub(crate) struct Gauge {
    /// The last request of the conversation, with its model and how long its body was.
    asked: Option<(ReqId, ModelRef, u64)>,
    seen: HashMap<ModelRef, Seen>,
}

#[derive(Clone, Copy, Debug)]
struct Seen {
    ratio: f64,
    /// The input that the provider's cache has, when it used one.
    cached: Option<u64>,
}

impl Gauge {
    pub(crate) fn note(&mut self, payload: &EventPayload) {
        match payload {
            EventPayload::ModelRequest {
                req_id,
                provider,
                model,
                body_len,
                ..
            } => {
                let model = ModelRef::new(provider, model);
                self.asked = Some((req_id.clone(), model, *body_len));
            }
            EventPayload::ModelResponse { req_id, usage, .. } => {
                let Some((_, model, bytes)) = self.asked.take_if(|(asked, ..)| asked == req_id)
                else {
                    return;
                };
                if let Some(ratio) = calibration(usage.input_tokens, tokens_of(bytes)) {
                    let used = [usage.cached_tokens, usage.cache_write_tokens];
                    let cached = used.into_iter().flatten().any(|tokens| tokens > 0);
                    let cached = cached.then_some(usage.input_tokens);
                    self.seen.insert(model, Seen { ratio, cached });
                }
            }
            _ => {}
        }
    }

    /// Whether [`note`](Self::note) does anything with `payload`.
    pub(crate) fn reads(payload: &CommittedPayload) -> bool {
        matches!(
            payload,
            CommittedPayload::ModelRequest { .. } | CommittedPayload::ModelResponse { .. }
        )
    }

    /// The input of a request of `bytes` to `model`. `ours` says that it carries the
    /// conversation, which the cache may have.
    fn input_of(&self, model: &ModelRef, bytes: usize, ours: bool) -> Usage {
        let seen = self.seen.get(model);
        let estimate = estimate_tokens(bytes);
        let input = seen.map_or(estimate, |seen| scaled(estimate, seen.ratio));
        let cached = seen.filter(|_| ours).and_then(|seen| seen.cached);
        Usage::new(input, 0, cached.map(|cached: u64| cached.min(input)), None)
    }
}

fn tokens_of(bytes: u64) -> u64 {
    estimate_tokens(usize::try_from(bytes).unwrap_or(usize::MAX))
}

/// The record of the request that was out when the process that wrote `events` was killed.
pub(crate) fn left_out(events: &[Event]) -> Option<CommittedPayload> {
    let mut gauge = Gauge::default();
    let mut out = None;
    for event in events {
        gauge.note(&event.payload);
        match &event.payload {
            EventPayload::ModelRequest {
                req_id,
                provider,
                model,
                body_len,
                cache_ttl,
                ..
            } => {
                out = Some((
                    req_id,
                    ModelRef::new(provider, model),
                    *body_len,
                    *cache_ttl,
                ))
            }
            EventPayload::ModelResponse { req_id, .. }
            | EventPayload::ModelRetry { req_id, .. }
            | EventPayload::ModelError { req_id, .. }
            | EventPayload::ModelUnfinished { req_id, .. }
                if out.as_ref().is_some_and(|(open, ..)| *open == req_id) =>
            {
                out = None;
            }
            EventPayload::TurnFinished { .. } => out = None,
            _ => {}
        }
    }
    let (req_id, model, bytes, cache_ttl) = out?;
    let bytes = usize::try_from(bytes).unwrap_or(usize::MAX);
    let usage = gauge.input_of(&model, bytes, true);
    Some(CommittedPayload::ModelUnfinished {
        req_id: req_id.clone(),
        purpose: None,
        provider: model.provider,
        model: model.model,
        usage,
        cache_ttl,
    })
}

#[cfg(test)]
mod tests;
