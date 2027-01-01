//! The session that is asked: a copy of it answers, and it keeps a line about that.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use servo_agent_plugin_sdk::protocol::connection::{
    AnswerEnd, AskSession, ReadLimits, RequestUsed, SessionAnswer,
};
use servo_agent_plugin_sdk::{
    CommittedPayload, Error, Event, EventPayload, EventSink, ModelRef, Result,
};

use super::{ask_copy, has_said_something, may_be_told};
use crate::aside::AsideSeed;
use crate::events::Emitter;
use crate::metering::Meter;
use crate::store::{keep, requests_of, today};

/// Answer `asked` with a copy of the session that `aside` is of, as `committed` has it.
/// `closed` is what that session may not read.
pub(crate) async fn answer(
    aside: &AsideSeed,
    committed: &[Event],
    asked: &AskSession,
    closed: &ReadLimits,
) -> Result<SessionAnswer> {
    let mut seed = aside
        .get()
        .ok_or_else(|| Error::Invalid("it cannot be asked yet".to_owned()))?;
    let providers = seed.providers.as_ref();
    if providers.is_none_or(|providers| providers.session_messages().is_off()) {
        return Err(Error::Invalid("it takes no questions".to_owned()));
    }
    may_be_told(&asked.closed, closed)?;
    has_said_something(committed)?;
    let home = providers.and_then(|providers| providers.home());
    let used = Arc::new(Used::default());
    // Kept for the reports when whoever asked is gone and cannot count it.
    let mut account = Account {
        used: Arc::clone(&used),
        home,
        is_taken: false,
    };
    // The second try belongs to the question that has its line already.
    let mut line = (!asked.again).then(|| Line {
        emitter: seed.meter.emitter().clone(),
        asked: asked.clone(),
        clean: seed.redaction.clone(),
        started: Instant::now(),
        problem: Some("it was stopped".to_owned()),
    });
    seed.meter = Meter::alone(Arc::clone(&used) as Arc<dyn EventSink>);
    let called = Arc::new(AtomicBool::new(false));
    let answered = ask_copy(&seed, committed, asked, &called).await;
    let (end, text) = answered.unwrap_or_else(|error| (AnswerEnd::Failed, error.to_string()));
    if let Some(line) = &mut line {
        line.problem = match end {
            AnswerEnd::Failed => Some(text.clone()),
            AnswerEnd::Refused => Some("the model declined".to_owned()),
            _ => None,
        };
    }
    account.is_taken = true;
    Ok(SessionAnswer::new(end, text, used.requests()))
}

/// The line about a question, which is written however the question ends.
struct Line {
    emitter: Emitter,
    asked: AskSession,
    clean: crate::plugins::RedactionBoundary,
    started: Instant,
    problem: Option<String>,
}

impl Drop for Line {
    fn drop(&mut self) {
        let clean = |text: &String| self.clean.redact_text(text);
        self.emitter.commit(CommittedPayload::SessionAsked {
            from: self.asked.from.clone(),
            title: self.asked.title.as_ref().map(clean),
            question: clean(&self.asked.question),
            duration_ms: u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX),
            problem: self.problem.as_ref().map(clean),
        });
    }
}

/// What the requests of a copy used, before somebody counts it.
#[derive(Default)]
struct Used(Mutex<Records>);

#[derive(Default)]
struct Records {
    events: Vec<Event>,
    /// Where what is still to come goes once nobody waits for the answer.
    given_up: Option<Option<PathBuf>>,
}

impl Used {
    fn records(&self) -> MutexGuard<'_, Records> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn requests(&self) -> Vec<RequestUsed> {
        let records = self.records();
        let used = records
            .events
            .iter()
            .filter_map(|event| match &event.payload {
                EventPayload::ModelSideRequest {
                    provider,
                    model,
                    usage,
                    cache_ttl,
                    finish_reason,
                    latency_ms,
                    ..
                } => Some(
                    RequestUsed::new(ModelRef::new(provider, model), *usage)
                        .with_cache_ttl(*cache_ttl)
                        .finished(finish_reason.clone(), *latency_ms),
                ),
                EventPayload::ModelUnfinished {
                    provider,
                    model,
                    usage,
                    cache_ttl,
                    ..
                } => Some(
                    RequestUsed::new(ModelRef::new(provider, model), *usage)
                        .with_cache_ttl(*cache_ttl),
                ),
                _ => None,
            });
        used.collect()
    }
}

impl EventSink for Used {
    fn write(&self, event: Event) -> io::Result<()> {
        let mut records = self.records();
        match records.given_up.clone() {
            Some(home) => save(home, &[event]),
            None => {
                records.events.push(event);
                Ok(())
            }
        }
    }
}

fn save(home: Option<PathBuf>, events: &[Event]) -> io::Result<()> {
    let requests = requests_of(events);
    match home {
        Some(home) if !requests.is_empty() => keep(
            &home,
            &servo_agent_plugin_sdk::kept::KeptUsage::new(today(), requests),
        ),
        _ => Ok(()),
    }
}

struct Account {
    used: Arc<Used>,
    home: Option<PathBuf>,
    is_taken: bool,
}

impl Drop for Account {
    fn drop(&mut self) {
        if self.is_taken {
            return;
        }
        let mut records = self.used.records();
        // The copy ends after this, and says only then what its last request came to.
        records.given_up = Some(self.home.clone());
        let events = std::mem::take(&mut records.events);
        // A report that misses a request is nothing to stop for.
        let _ = save(self.home.clone(), &events);
    }
}
