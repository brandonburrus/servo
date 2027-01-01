//! In-process test doubles for the harness: a scriptable model provider and a
//! sink that records the event log.
//!
//! Unit tests that only need a deterministic provider belong here rather than in
//! `servo-agent-e2e`, which pays for a real process and a real filesystem.

pub use servo_agent_plugin_sdk::testing::{FakeManager, FakeSession, FakeTurn};

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures::stream::BoxStream;
use servo_agent_core::{BlobStore, Emitter, EventSink, sha256_hex};
use servo_agent_plugin_sdk::{
    BlobRef, CallId, Event, EventPayload, FinishReason, ModelDelta, ModelRequest, TextDelta, Usage,
    WireRequest,
};
use servo_agent_plugin_sdk::{Error, Provider, Result};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

/// One attempt's worth of behaviour.
#[derive(Clone, Debug)]
pub enum Script {
    /// Stream these deltas, in order.
    Deltas(Vec<ModelDelta>),
    /// Fail with this error before any delta arrives.
    Fail(Error),
    /// Stream these deltas, then cancel: the shape a turn cut short between the
    /// reply and its calls takes.
    DeltasThenCancel(Vec<ModelDelta>, CancellationToken),
    /// Stream these deltas, then fail: the shape a dropped connection takes.
    DeltasThenFail(Vec<ModelDelta>, Error),
    /// Stream these deltas once the test releases the gate: the shape a provider
    /// that is slow to answer takes, so a test can watch what a caller does while
    /// a turn is still in flight.
    Gated(Vec<ModelDelta>, Arc<Notify>),
}

/// A provider that replies from a script, one step per attempt, and records what
/// it was asked.
///
/// A script that runs out fails, so a loop that calls the model one time too many
/// is a test failure rather than a hang.
#[derive(Debug)]
pub struct ScriptedProvider {
    id: String,
    script: Mutex<VecDeque<Script>>,
    repeat: bool,
    requests: Mutex<Vec<ModelRequest>>,
    attempts: AtomicU32,
}

impl ScriptedProvider {
    /// A provider that plays `script` in order, then fails.
    #[must_use]
    pub fn new(script: impl IntoIterator<Item = Script>) -> Arc<Self> {
        Arc::new(Self {
            id: "scripted".to_owned(),
            script: Mutex::new(script.into_iter().collect()),
            repeat: false,
            requests: Mutex::new(Vec::new()),
            attempts: AtomicU32::new(0),
        })
    }

    /// A provider that gives the same reply to every attempt.
    #[must_use]
    pub fn always(script: Script) -> Arc<Self> {
        Arc::new(Self {
            id: "scripted".to_owned(),
            script: Mutex::new(VecDeque::from([script])),
            repeat: true,
            requests: Mutex::new(Vec::new()),
            attempts: AtomicU32::new(0),
        })
    }

    /// The requests the loop encoded, in order.
    #[must_use]
    pub fn requests(&self) -> Vec<ModelRequest> {
        self.requests
            .lock()
            .expect("the request record is only locked here")
            .clone()
    }

    /// How many attempts reached `send`.
    #[must_use]
    pub fn attempts(&self) -> u32 {
        self.attempts.load(Ordering::Relaxed)
    }
}

#[async_trait]
impl Provider for ScriptedProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn encode(&self, request: &ModelRequest) -> Result<WireRequest> {
        self.requests
            .lock()
            .expect("the request record is only locked here")
            .push(request.clone());
        Ok(WireRequest::new(
            serde_json::to_vec(request).unwrap_or_default(),
        ))
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        self.attempts.fetch_add(1, Ordering::Relaxed);
        let next = {
            let mut script = self.script.lock().expect("the script is only locked here");
            if self.repeat {
                script.front().cloned()
            } else {
                script.pop_front()
            }
        };
        match next {
            Some(Script::Deltas(deltas)) => {
                let stream = futures::stream::iter(deltas.into_iter().map(Ok));
                Ok(Box::pin(stream) as BoxStream<'static, Result<ModelDelta>>)
            }
            Some(Script::DeltasThenCancel(deltas, cancel)) => {
                let stream = futures::stream::iter(deltas.into_iter().map(Ok));
                cancel.cancel();
                Ok(Box::pin(stream) as BoxStream<'static, Result<ModelDelta>>)
            }
            Some(Script::DeltasThenFail(deltas, error)) => {
                let stream = futures::stream::iter(
                    deltas
                        .into_iter()
                        .map(Ok)
                        .chain(std::iter::once(Err(error))),
                );
                Ok(Box::pin(stream) as BoxStream<'static, Result<ModelDelta>>)
            }
            Some(Script::Gated(deltas, gate)) => {
                let state = (gate, VecDeque::from(deltas), false);
                let stream =
                    futures::stream::unfold(state, |(gate, mut deltas, waited)| async move {
                        if !waited {
                            gate.notified().await;
                        }
                        deltas
                            .pop_front()
                            .map(|delta| (Ok(delta), (gate, deltas, true)))
                    });
                Ok(Box::pin(stream) as BoxStream<'static, Result<ModelDelta>>)
            }
            Some(Script::Fail(error)) => Err(error),
            None => Err(Error::Other("the scripted provider ran out".to_owned())),
        }
    }
}

/// A blob store in memory, addressed the way the session store addresses one.
#[derive(Debug, Default)]
pub struct MemoryBlobs(Mutex<HashMap<String, Vec<u8>>>);

impl BlobStore for MemoryBlobs {
    fn write(&self, bytes: &[u8]) -> Result<BlobRef> {
        let hash = sha256_hex(bytes);
        let blob = BlobRef::new(format!("sha256:{}", hash.as_str()));
        self.0
            .lock()
            .expect("no test poisons the lock")
            .insert(blob.as_str().to_owned(), bytes.to_vec());
        Ok(blob)
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        self.0
            .lock()
            .expect("no test poisons the lock")
            .get(blob.as_str())
            .cloned()
            .ok_or_else(|| Error::Other(format!("no blob {blob}")))
    }
}

/// A sink that keeps every event it is handed, so a test can assert the exact
/// order the loop emitted them in.
#[derive(Debug, Default)]
pub struct RecordingSink {
    events: Mutex<Vec<Event>>,
}

impl RecordingSink {
    /// An empty recording, shared because the loop and the test both hold it.
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// An emitter over this sink, with pinned timestamps so the log is stable.
    #[must_use]
    pub fn emitter(self: &Arc<Self>) -> Emitter {
        let sink: Arc<dyn EventSink> = Arc::clone(self) as Arc<dyn EventSink>;
        Emitter::with_clock(sink, || "1970-01-01T00:00:00.000Z".to_owned())
    }

    /// Every event, transient deltas included.
    #[must_use]
    pub fn events(&self) -> Vec<Event> {
        self.events
            .lock()
            .expect("the event record is only locked here")
            .clone()
    }

    /// Only the events that went to the log.
    #[must_use]
    pub fn committed(&self) -> Vec<Event> {
        self.events()
            .into_iter()
            .filter(|event| event.seq().is_some())
            .collect()
    }

    /// The payloads that went to the log, in order.
    #[must_use]
    pub fn payloads(&self) -> Vec<EventPayload> {
        self.committed()
            .into_iter()
            .map(|event| event.payload)
            .collect()
    }

    /// The dotted type name of every committed event, in order: the shortest way
    /// to state the shape a turn is allowed to have.
    #[must_use]
    pub fn types(&self) -> Vec<String> {
        self.committed().iter().map(event_type).collect()
    }
}

impl EventSink for RecordingSink {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.events
            .lock()
            .expect("the event record is only locked here")
            .push(event);
        Ok(())
    }
}

/// A sink that refuses every write, standing in for a disk that is full.
///
/// A store that cannot record an event stops the turn; this is how a test makes
/// that happen without filling a real filesystem.
#[derive(Clone, Copy, Debug, Default)]
pub struct FullSink;

impl FullSink {
    /// An emitter over this sink, with pinned timestamps.
    #[must_use]
    pub fn emitter() -> Emitter {
        Emitter::with_clock(Arc::new(Self) as Arc<dyn EventSink>, || {
            "1970-01-01T00:00:00.000Z".to_owned()
        })
    }
}

impl EventSink for FullSink {
    fn write(&self, _event: Event) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::StorageFull,
            "no space left on device",
        ))
    }
}

/// A sink that records events until one of them meets a condition, then refuses
/// every write like [`FullSink`].
///
/// This is the log that worked for the start of a turn and died partway through
/// it, which is the case a turn has to survive without leaving a resumable hole:
/// the events before the failure are real, so a recovery would replay them.
#[derive(Debug)]
pub struct DyingSink {
    dies_on: fn(&EventPayload) -> bool,
    events: Mutex<Vec<Event>>,
}

impl DyingSink {
    /// A sink that accepts events until `dies_on` matches one of their payloads.
    #[must_use]
    pub fn when(dies_on: fn(&EventPayload) -> bool) -> Arc<Self> {
        Arc::new(Self {
            dies_on,
            events: Mutex::new(Vec::new()),
        })
    }

    /// An emitter over this sink, with pinned timestamps.
    #[must_use]
    pub fn emitter(self: &Arc<Self>) -> Emitter {
        let sink: Arc<dyn EventSink> = Arc::clone(self) as Arc<dyn EventSink>;
        Emitter::with_clock(sink, || "1970-01-01T00:00:00.000Z".to_owned())
    }

    /// Only the events that went to the log, before it stopped taking them.
    #[must_use]
    pub fn committed(&self) -> Vec<Event> {
        self.events
            .lock()
            .expect("the event record is only locked here")
            .iter()
            .filter(|event| event.seq().is_some())
            .cloned()
            .collect()
    }

    /// The dotted type name of every committed event, in order.
    #[must_use]
    pub fn types(&self) -> Vec<String> {
        self.committed().iter().map(event_type).collect()
    }
}

impl EventSink for DyingSink {
    fn write(&self, event: Event) -> std::io::Result<()> {
        if (self.dies_on)(&event.payload) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                "no space left on device",
            ));
        }
        self.events
            .lock()
            .expect("the event record is only locked here")
            .push(event);
        Ok(())
    }
}

/// The wire name of an event, e.g. `tool.finished`.
#[must_use]
pub fn event_type(event: &Event) -> String {
    serde_json::to_value(&event.payload)
        .ok()
        .and_then(|value| value.get("type")?.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_owned())
}

/// A reply that says something and stops.
#[must_use]
pub fn text_reply(text: &str) -> Vec<ModelDelta> {
    vec![
        ModelDelta::Text(TextDelta::new(text.to_owned())),
        ModelDelta::Finish {
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
        },
    ]
}

/// A reply that asks for one tool call.
#[must_use]
pub fn tool_call_reply(call_id: &str, name: &str, arguments: &str) -> Vec<ModelDelta> {
    tool_calls_reply(&[(call_id, name, arguments)])
}

/// A reply that asks for several tool calls, in the order given.
#[must_use]
pub fn tool_calls_reply(calls: &[(&str, &str, &str)]) -> Vec<ModelDelta> {
    let mut deltas: Vec<ModelDelta> = calls
        .iter()
        .enumerate()
        .map(|(index, (call_id, name, arguments))| ModelDelta::ToolCall {
            index: index.try_into().expect("a handful of calls"),
            id: Some(CallId::from(*call_id)),
            name: Some((*name).to_owned()),
            arguments: Some((*arguments).to_owned()),
            opaque: None,
        })
        .collect();
    deltas.push(ModelDelta::Finish {
        finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
        usage: Usage::default(),
    });
    deltas
}
