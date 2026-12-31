//! A copy of a session that lives in memory for one side question.
//!
//! The session being copied cannot be asked for it while a turn runs, because the
//! turn owns it, so everything the copy needs of the session is published into a
//! cell the handle reads, and the log it is built from is the one the fanout has
//! already kept. Nothing the copy does is written anywhere the original reads.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use async_trait::async_trait;
use servo_agent_sdk::{
    BlobRef, ContextPolicy, Error, Event, EventPayload, ExecChild, Executor, ExecutorInfo,
    HANDOFF_PURPOSE, Provider, Result, SpawnSpec, ToolDefinition,
};

use crate::actor::{Started, start};
use crate::child::{ChildHost, ChildRequest, Children, CurrentSession, Hosting};
use crate::events::{DiscardEvents, Emitter, EventSink, FANOUT_CAPACITY, Fanout};
use crate::fork::settled;
use crate::hash::sha256_hex;
use crate::id::new_session_id;
use crate::metering::Meter;
use crate::plugins::RedactionBoundary;
use crate::prompt::Prompt;
use crate::recover::StoredLog;
use crate::sealed::Sealed;
use crate::session::{BlobStore, Providers, ResumeFindings, Session, SessionSettings, blob_ref};
use crate::shell::{Shell, ShellSettings};

/// What a session publishes so that a copy of it can be made while it is busy.
///
/// The session owns its state for as long as a turn runs, and the handle a
/// frontend holds has no way into it. The session therefore writes what a copy is
/// built from here whenever that changes, the way it does for the model and the
/// reasoning effort, and the handle reads it.
#[derive(Clone, Default)]
pub(crate) struct AsideSeed(Sealed<Mutex<Option<Seed>>>);

impl std::fmt::Debug for AsideSeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AsideSeed")
    }
}

/// The parts of a session a copy of it asks the model with.
#[derive(Clone)]
pub(crate) struct Seed {
    /// The session's settings without its store, its wiring, or what hooks it.
    pub(crate) settings: SessionSettings,
    /// The session's store, held weakly. The cell lives as long as any handle on
    /// the session, which a frontend may keep after the session closed, and the
    /// store is what holds the session's directory open: a strong reference here
    /// would stop the session being resumed for as long as the handle is kept.
    pub(crate) blobs: Option<Weak<dyn BlobStore>>,
    pub(crate) prompt: Prompt,
    pub(crate) provider: Arc<dyn Provider>,
    /// Where a backup comes from when that one is down.
    pub(crate) providers: Option<Arc<dyn Providers>>,
    /// What the model is shown of the transcript.
    pub(crate) context_policy: Arc<dyn ContextPolicy>,
    /// What is kept from the model, and so from a side question's words too.
    pub(crate) redaction: RedactionBoundary,
    /// Whether the session offers the model no tool at all.
    pub(crate) tools_disabled: bool,
    /// The tools it offers. What they say depends on its settings and its commands,
    /// and a copy has neither.
    pub(crate) tools: Vec<ToolDefinition>,
    /// Where the session records what a side question used. It holds nothing of the
    /// session open, since a session that ends takes the log out of its emitter.
    pub(crate) meter: Meter,
}

impl AsideSeed {
    pub(crate) fn publish(&self, seed: Seed) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(seed);
    }

    pub(crate) fn get(&self) -> Option<Seed> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The provider the session asks now.
    pub(crate) fn provider(&self) -> Option<Arc<dyn Provider>> {
        let seed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        seed.as_ref().map(|seed| Arc::clone(&seed.provider))
    }

    /// A session of its own, in memory, holding what `committed` says the session
    /// this seed belongs to had said by the time it was last settled.
    ///
    /// `purpose` is what its requests are recorded for.
    pub(crate) fn fork(&self, committed: &[Event], purpose: &'static str) -> Result<Started> {
        let seed = self
            .get()
            .ok_or_else(|| Error::Invalid("this session cannot be forked".to_owned()))?;
        seed.copy(committed, purpose, None)
    }
}

impl Seed {
    /// [`AsideSeed::fork`] of this. With `once` the copy asks its model once, and sets it when
    /// the model called a command in place of answering.
    pub(crate) fn copy(
        &self,
        committed: &[Event],
        purpose: &'static str,
        once: Option<Arc<AtomicBool>>,
    ) -> Result<Started> {
        let seed = self.clone();
        let kept = &committed[..settled(committed)];
        // A name is not a transcript: with no message in it the copy would ask the
        // model a question with nothing behind it, which is what sending is for. A
        // command a person ran is a message too once it has finished.
        if !holds_a_message(kept) {
            return Err(Error::Invalid(
                "there is nothing to fork yet: send it as a message instead".to_owned(),
            ));
        }
        let original = seed
            .blobs
            .map(|store| {
                store
                    .upgrade()
                    .ok_or_else(|| Error::Other("the session is no longer running".to_owned()))
            })
            .transpose()?;
        let mut settings = seed.settings;
        let id = new_session_id();
        settings.session_id = id.clone();
        settings.providers = seed.providers.filter(|_| purpose == HANDOFF_PURPOSE);
        // The record the copy starts from names the session it was cut from, and
        // whoever reads the copy back has to find the copy's own id there.
        let mut kept = kept.to_vec();
        if let Some(EventPayload::SessionCreated { session_id, .. }) = kept
            .iter_mut()
            .map(|event| &mut event.payload)
            .find(|payload| matches!(payload, EventPayload::SessionCreated { .. }))
        {
            *session_id = id.clone();
        }
        settings.blobs = original
            .as_ref()
            .map(|original| Arc::new(OverlayBlobs::over(original)) as Arc<dyn BlobStore>);
        let (cwd, depth) = (settings.cwd.clone(), settings.depth);
        // Its own fanout over sinks that keep nothing: the copy's events are for
        // whoever holds its handle, and reach no log, no telemetry and no one who
        // is watching the session it was cut from. It starts from the events the
        // copy was cut at, as a resumed session's does, so what the handle reads
        // back is the whole conversation and not only the side question.
        let fanout = Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            FANOUT_CAPACITY,
            kept.clone(),
        );
        let emitter = Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>);
        let shell = Shell::with_env(
            Arc::new(Inert),
            ShellSettings::new(&cwd),
            Vec::<(String, String)>::new(),
        );
        let mut session = Session::resume(
            settings,
            seed.prompt,
            seed.provider,
            shell,
            emitter,
            &StoredLog::from_slice(&kept),
            ResumeFindings::default(),
        );
        // What waits is the original's to send.
        session.left().messages.clear();
        session.set_redaction(seed.redaction);
        session.set_context_policy(seed.context_policy);
        if seed.tools_disabled {
            session.disable_tools();
        } else {
            session.refuse_tools(seed.tools);
        }
        session.answer_beside(seed.meter, purpose);
        if let Some(called) = once {
            session.ask_once(called);
        }
        let hosting = Hosting::new(id, depth, cwd)
            .with_model(session.shared_model())
            .with_reasoning(session.shared_reasoning())
            .with_identity(session.identity());
        let hosted = CurrentSession::handle(
            hosting,
            Arc::new(NoChildren),
            session.emitter().clone(),
            Children::new(),
        );
        Ok(start(session, hosted, Children::new(), fanout))
    }
}

/// Whether a copy cut at the end of `committed` has something to go by.
pub(crate) fn can_be_copied(committed: &[Event]) -> bool {
    holds_a_message(&committed[..settled(committed)])
}

fn holds_a_message(events: &[Event]) -> bool {
    events.iter().any(|event| {
        matches!(
            event.payload,
            EventPayload::UserMessage { .. }
                | EventPayload::OutsideMessage { .. }
                | EventPayload::DeveloperMessage { .. }
                | EventPayload::AgentReport { .. }
                | EventPayload::QuestionAnswered { .. }
                | EventPayload::AgentDirections { .. }
                | EventPayload::QuestionAnswered { .. }
                | EventPayload::ShellFinished { .. }
        )
    })
}

/// The executor of a session that refuses every call, which nothing reaches.
struct Inert;

impl Executor for Inert {
    fn id(&self) -> &str {
        "aside"
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, "an aside runs no command")
    }

    fn spawn(&self, _spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        Err(Error::Process("an aside runs no command".to_owned()))
    }
}

/// The host of a session that starts no child.
struct NoChildren;

#[async_trait]
impl ChildHost for NoChildren {
    async fn build(self: Arc<Self>, _request: ChildRequest<'_>) -> Result<Session> {
        Err(Error::Invalid("an aside cannot start a child".to_owned()))
    }
}

/// The blobs of a session, which a copy of it reads and does not write to.
///
/// What the original holds, such as a file a person attached or a message it
/// stored, is read from its store, so the copy sees the same transcript. What the
/// copy writes, such as the parsed reply of its own answer, stays here and goes
/// with it: the original's directory is the original's record, and a blob a side
/// question added to it would be one no log of the original cites.
///
/// The original is held weakly, for the reason the seed holds it so: a copy that
/// outlives its session must not keep the session's directory open.
#[derive(Debug)]
pub(crate) struct OverlayBlobs {
    parent: Weak<dyn BlobStore>,
    written: Mutex<HashMap<BlobRef, Vec<u8>>>,
}

impl OverlayBlobs {
    pub(crate) fn over(parent: &Arc<dyn BlobStore>) -> Self {
        Self {
            parent: Arc::downgrade(parent),
            written: Mutex::new(HashMap::new()),
        }
    }
}

impl BlobStore for OverlayBlobs {
    fn write(&self, bytes: &[u8]) -> Result<BlobRef> {
        let blob = blob_ref(&sha256_hex(bytes));
        self.written
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(blob.clone())
            .or_insert_with(|| bytes.to_vec());
        Ok(blob)
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        let written = self
            .written
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(blob)
            .cloned();
        match written {
            Some(bytes) => Ok(bytes),
            None => self
                .parent
                .upgrade()
                .ok_or_else(|| {
                    Error::Other(format!(
                        "{blob} is held by a session that is no longer running"
                    ))
                })?
                .read(blob),
        }
    }
}

#[cfg(test)]
mod tests;
