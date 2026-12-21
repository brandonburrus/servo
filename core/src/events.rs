//! Where events go, and how the core numbers and times them.
//!
//! `servo-agent-sdk` defines the events but deliberately owns no clock and no
//! counter, so the core stamps them here: `seq` starts at 1 and is gap-free over
//! the committed events only, and a transient delta carries neither.

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use futures::StreamExt;
use futures::stream;
use servo_agent_sdk::{Event, EventPayload, SessionId, SessionSnapshot};
use servo_agent_sdk::{EventStream, StreamItem};
use tokio::sync::{broadcast, watch};

use crate::clock::utc_now;
use crate::fold::{is_history, record};
use crate::logging::{LOGGING_WARNING_CODE, LocalLogHandle};
use crate::telemetry::{SessionTrace, TELEMETRY_WARNING_CODE, Telemetry};

/// The one exit for every event a session emits.
///
/// A running process broadcasts each event to the frontend and appends the
/// committed ones to `events.jsonl`; a test records them. Both see the same
/// stream in the same order, which is what lets the live path and the fold agree.
pub trait EventSink: Send + Sync {
    /// Take ownership of one stamped event. Must not block: it runs on the loop.
    ///
    /// An error means this event is not recorded and neither will be the next
    /// one: a sink that promised durability has failed. The emitter latches the
    /// first such error, which is what stops the turn.
    fn write(&self, event: Event) -> io::Result<()>;

    /// Flush anything the sink still holds. Called when a session ends, before
    /// the sink is released.
    fn sync(&self) -> io::Result<()> {
        Ok(())
    }
}

/// A sink that throws events away, for a caller that only wants the result.
#[derive(Clone, Copy, Debug, Default)]
pub struct DiscardEvents;

impl EventSink for DiscardEvents {
    fn write(&self, _event: Event) -> io::Result<()> {
        Ok(())
    }
}

/// A sink's first failure, kept so every later event reports the same cause.
///
/// The kind is what a caller branches on (a full disk is worth naming as such);
/// the message is what a person reads, and the sink fills it with the path it
/// could not write.
#[derive(Clone, Debug)]
pub struct SinkError {
    kind: io::ErrorKind,
    message: String,
}

impl SinkError {
    #[must_use]
    pub fn new(kind: io::ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    #[must_use]
    pub fn kind(&self) -> io::ErrorKind {
        self.kind
    }
}

impl fmt::Display for SinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SinkError {}

impl From<io::Error> for SinkError {
    fn from(error: io::Error) -> Self {
        Self::new(error.kind(), error.to_string())
    }
}

/// Stamps events and hands them to a sink.
///
/// Commits are serialized and the counter is atomic, so a shared `&Emitter` is
/// enough: the loop's retry callback and its request path can both emit while
/// one borrows the other, and the turn's future stays `Send` for a caller that
/// spawns it.
///
/// `Clone` shares the state rather than copying it. The dispatcher emits from
/// its own tasks, and two emitters numbering one log would write two events with
/// the same `seq`.
#[derive(Clone)]
pub struct Emitter {
    inner: Arc<EmitterInner>,
}

struct EmitterInner {
    /// The sink the events go to, until [`Emitter::release`] lets go of it.
    ///
    /// Held behind a lock so that a clone which outlives the session can be
    /// denied: a child handle a plugin still holds would otherwise keep the
    /// closed session's log locked against the resume that follows.
    sink: Mutex<Option<Arc<dyn EventSink>>>,
    next_seq: AtomicU64,
    clock: Arc<dyn Fn() -> String + Send + Sync>,
    /// Held for the whole of a [`Emitter::commit`]: the failure check, the
    /// numbering, the sink write and the latch.
    ///
    /// It is deliberately not the `failed` lock, which the sink is allowed to
    /// take (via [`Emitter::failure`]) while it is being written to.
    commit_gate: Mutex<()>,
    failed: Mutex<Option<SinkError>>,
    trace: Mutex<Option<TraceAttachment>>,
    logging: Mutex<Option<LogAttachment>>,
    /// The history of what has been committed. Kept here because every writer
    /// of the session's record goes through this emitter, and not every sink
    /// keeps what it was given.
    history: Mutex<SessionSnapshot>,
}

#[derive(Clone)]
struct TraceAttachment {
    session: SessionId,
    telemetry: Telemetry,
    trace: Arc<Mutex<SessionTrace>>,
    /// Only a session whose events reach a person may claim the process's one
    /// export warning. A child's emitter writes to `DiscardEvents`, so a warning
    /// committed there would be consumed and never seen.
    deliver_warning: bool,
}

#[derive(Clone)]
struct LogAttachment {
    session: SessionId,
    log: LocalLogHandle,
    deliver_warning: bool,
}

impl fmt::Debug for Emitter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Emitter")
            .field("next_seq", &self.inner.next_seq.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl Emitter {
    /// An emitter that starts at `seq` 1 and reads the wall clock.
    #[must_use]
    pub fn new(sink: Arc<dyn EventSink>) -> Self {
        Self::with_clock(sink, utc_now)
    }

    /// An emitter whose timestamps come from `clock`, so a test can pin them.
    pub fn with_clock(
        sink: Arc<dyn EventSink>,
        clock: impl Fn() -> String + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Arc::new(EmitterInner {
                sink: Mutex::new(Some(sink)),
                next_seq: AtomicU64::new(1),
                clock: Arc::new(clock),
                commit_gate: Mutex::new(()),
                failed: Mutex::new(None),
                trace: Mutex::new(None),
                logging: Mutex::new(None),
                history: Mutex::new(SessionSnapshot::default()),
            }),
        }
    }

    /// Continue numbering from a resumed log, which already used `events`.
    pub fn resume_from(sink: Arc<dyn EventSink>, events: u64) -> Self {
        let emitter = Self::new(sink);
        emitter.adopt_seq(events);
        emitter
    }

    /// Number the next event above `last`, the highest `seq` the log already has.
    ///
    /// Idempotent and one-way: a log never shrinks under a live emitter, so an
    /// earlier number can only be a mistake.
    pub fn adopt_seq(&self, last: u64) {
        self.inner.next_seq.fetch_max(last + 1, Ordering::Relaxed);
    }

    /// Take up the history of a resumed log, ahead of anything committed here.
    pub(crate) fn adopt_history(&self, events: &[Event]) {
        let mut earlier = SessionSnapshot::default();
        for event in events {
            record(&mut earlier, event.payload.clone());
        }
        let mut history = self.history_guard();
        earlier.turns.append(&mut history.turns);
        earlier.warnings.append(&mut history.warnings);
        earlier.model_errors.append(&mut history.model_errors);
        earlier.retries.append(&mut history.retries);
        earlier.reaped.append(&mut history.reaped);
        earlier.edits.append(&mut history.edits);
        *history = earlier;
    }

    /// The turns, warnings, model errors, retries, reaped commands, and context
    /// edits committed so far, in a snapshot that says nothing else.
    pub(crate) fn history(&self) -> SessionSnapshot {
        self.history_guard().clone()
    }

    fn history_guard(&self) -> std::sync::MutexGuard<'_, SessionSnapshot> {
        self.inner
            .history
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Stamp a payload committed to the log and pass it on.
    ///
    /// A sink failure does not surface here: every caller of `commit` is in the
    /// middle of the record it is writing, and the loop asks
    /// [`Emitter::failure`] before it does the next piece of work. Once a write
    /// has failed, no later one is attempted. A `turn.finished` that landed
    /// after a lost `tool.finished` would make the log look complete, and
    /// recovery would never synthesize the result it is missing.
    pub fn commit(&self, payload: EventPayload) {
        if self.commit_durable(payload) {
            self.deliver_telemetry_warning();
            self.deliver_logging_warning();
        }
    }

    fn commit_durable(&self, payload: EventPayload) -> bool {
        // The check, the number, the write and the latch are one critical
        // section: two threads sharing an emitter cannot number in one order and
        // append in another, nor append past a failure the other just latched.
        //
        // The gate is a plain `Mutex<()>` rather than the `failed` lock because
        // the sink runs while it is held. A sink that reads `failure()` from its
        // own `write` (a reasonable thing to ask) re-enters this thread, so the
        // read must sit behind a lock that is never held here. No sink can reach
        // the emitter otherwise — the emitter owns the sink, so a sink can only
        // hold it through a cycle it was handed after construction — and a
        // re-entrant `commit` from a sink would be a sink writing into itself.
        let _gate = self
            .inner
            .commit_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.failure().is_some() {
            return false;
        }
        // Only the gate holder numbers, so the mutex's release/acquire edge is
        // what orders commits; the counter is atomic only so `next_seq` and
        // `adopt_seq` can stay lock-free.
        let seq = self.inner.next_seq.fetch_add(1, Ordering::Relaxed);
        // Cloned out from under the lock: a `release` that lands while this
        // write is in flight lets go of the sink, not of the write itself.
        let sink = self
            .inner
            .sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let attachment = self.trace_attachment();
        let logging = self.log_attachment();
        let observed = (attachment.is_some() || logging.is_some()).then(|| payload.clone());
        let history = is_history(&payload).then(|| payload.clone());
        let written = sink.map_or_else(
            || Err(io::Error::other("the session has ended")),
            |sink| sink.write(Event::committed(seq, (self.inner.clock)(), payload)),
        );
        if let Err(error) = written {
            self.latch(SinkError::from(error));
            return false;
        }
        if let Some(payload) = history {
            record(&mut self.history_guard(), payload);
        }
        if let Some(payload) = observed {
            if let Some(attachment) = attachment {
                attachment
                    .trace
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .observe(&payload);
            }
            if let Some(logging) = logging
                && !is_logging_warning(&payload)
            {
                logging.log.observe(&logging.session, &payload);
            }
        }
        true
    }

    /// Attach opt-in trace observation to this emitter. Only committed events
    /// whose durable write succeeded are observed.
    pub fn attach_telemetry(&self, telemetry: &Telemetry, session_id: &SessionId) {
        self.attach_telemetry_with_warning(telemetry, session_id, true);
    }

    /// Attach trace observation, choosing whether this session may report the
    /// process's export warning.
    ///
    /// A child records into `DiscardEvents`; letting it claim the warning would
    /// spend the process's one report where no frontend or log can see it. The
    /// warning then stays pending for a visible session, or for process shutdown.
    pub fn attach_telemetry_with_warning(
        &self,
        telemetry: &Telemetry,
        session_id: &SessionId,
        deliver_warning: bool,
    ) {
        let trace = telemetry.session(session_id.clone());
        *self
            .inner
            .trace
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(TraceAttachment {
            session: session_id.clone(),
            telemetry: telemetry.clone(),
            trace,
            deliver_warning,
        });
    }

    /// Attach local file logging to this emitter. Only committed events whose
    /// durable write succeeded are written to the file.
    pub fn attach_logging(&self, log: &LocalLogHandle, session_id: &SessionId) {
        self.attach_logging_with_warning(log, session_id, true);
    }

    /// Attach local file logging, choosing whether this session may report the
    /// process's one file warning. A child's warning would land in
    /// `DiscardEvents`, so it stays pending for a visible session or shutdown.
    pub fn attach_logging_with_warning(
        &self,
        log: &LocalLogHandle,
        session_id: &SessionId,
        deliver_warning: bool,
    ) {
        *self
            .inner
            .logging
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(LogAttachment {
            session: session_id.clone(),
            log: log.clone(),
            deliver_warning,
        });
    }

    fn log_attachment(&self) -> Option<LogAttachment> {
        self.inner
            .logging
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn deliver_logging_warning(&self) {
        let Some(attachment) = self.log_attachment() else {
            return;
        };
        if !attachment.deliver_warning {
            return;
        }
        if !attachment.log.claim_warning(&attachment.session) {
            return;
        }
        let payload = EventPayload::Warning {
            code: LOGGING_WARNING_CODE.to_owned(),
            message: crate::logging::LOGGING_WARNING_MESSAGE.to_owned(),
        };
        if self.commit_durable(payload) {
            attachment.log.consume_warning(&attachment.session);
        } else {
            attachment.log.release_warning(&attachment.session);
        }
    }

    fn trace_attachment(&self) -> Option<TraceAttachment> {
        self.inner
            .trace
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn deliver_telemetry_warning(&self) {
        let Some(attachment) = self.trace_attachment() else {
            return;
        };
        if !attachment.deliver_warning {
            return;
        }
        let Some(message) = attachment.telemetry.claim_warning(&attachment.session) else {
            return;
        };
        let payload = EventPayload::Warning {
            code: TELEMETRY_WARNING_CODE.to_owned(),
            message: message.to_owned(),
        };
        if self.commit_durable(payload) {
            attachment.telemetry.consume_warning(&attachment.session);
        } else {
            attachment.telemetry.release_warning(&attachment.session);
        }
    }

    /// Flush and close this session's spans. The wait is bounded and yields to
    /// the runtime, so a stalled collector cannot freeze other sessions,
    /// frontend work, or cancellation while this one closes.
    pub(crate) async fn end_telemetry(&self, outcome: &str, failed: bool) {
        if let Some(attachment) = self.trace_attachment() {
            attachment
                .trace
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .finish(outcome, failed);
            // Waiting for the acknowledgement rather than checking immediately is
            // what lets an export already inside its 2 s timeout latch a failure
            // while this session's sink is still here to record it.
            attachment.telemetry.flush().await;
            self.deliver_telemetry_warning();
        }
        self.deliver_logging_warning();
    }

    /// Start a hook span and return a handle that ends it on finish or drop.
    pub(crate) fn start_hook_span(
        &self,
        point: servo_agent_sdk::HookPoint,
        plugin: &str,
    ) -> HookSpan {
        let attachment = self.trace_attachment();
        let logging = self.log_attachment();
        if attachment.is_none() && logging.is_none() {
            return HookSpan::disabled();
        }
        let (span, content) = match attachment {
            Some(attachment) => {
                let span = attachment
                    .trace
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .start_hook(point, plugin);
                (Some(span), attachment.telemetry.includes_content())
            }
            None => (None, false),
        };
        let hook_log = logging.map(|attachment| {
            attachment
                .log
                .hook_started(&attachment.session, point, plugin);
            (attachment.log, attachment.session, point, plugin.to_owned())
        });
        HookSpan {
            span,
            content,
            logging: hook_log,
        }
    }

    /// Pass on an event that is broadcast only, and never numbered.
    ///
    /// Best-effort by definition: a transient event is for a frontend that is
    /// watching live, and it is not part of the record, so losing one is not a
    /// reason to stop the session.
    pub fn transient(&self, payload: EventPayload) {
        let sink = self
            .inner
            .sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(sink) = sink {
            let _ = sink.write(Event::transient(payload));
        }
    }

    /// Let go of the sink, and with it whatever the sink holds open.
    ///
    /// Called when the session has ended. A clone that outlives it -- the handle
    /// a plugin still holds on a child it started -- would otherwise keep the
    /// log's lock through the sink, and the session could not be resumed in this
    /// process. A commit after this latches the same `the session has ended` a
    /// write through a released [`Fanout`] does, so a late writer still hears it.
    pub fn release(&self) {
        let sink = self
            .inner
            .sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(sink) = sink
            && let Err(error) = sink.sync()
        {
            self.latch(SinkError::from(error));
        }
    }

    /// The sink's first failure, if it has had one.
    ///
    /// Once this is `Some`, no further event is recorded: the log has a hole and
    /// the session cannot honestly continue.
    #[must_use]
    pub fn failure(&self) -> Option<SinkError> {
        self.inner
            .failed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn latch(&self, error: SinkError) {
        let mut failed = self
            .inner
            .failed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        failed.get_or_insert(error);
    }

    /// The number the next committed event will carry.
    #[must_use]
    pub fn next_seq(&self) -> u64 {
        self.inner.next_seq.load(Ordering::Relaxed)
    }
}

/// The live span of one hook invocation.
pub(crate) struct HookSpan {
    span: Option<crate::telemetry::SpanNode>,
    content: bool,
    logging: Option<(
        LocalLogHandle,
        servo_agent_sdk::SessionId,
        servo_agent_sdk::HookPoint,
        String,
    )>,
}

impl HookSpan {
    fn disabled() -> Self {
        Self {
            span: None,
            content: false,
            logging: None,
        }
    }

    /// Finish the hook span with its outcome. `failed` marks the span error.
    pub(crate) fn finish(mut self, outcome: &'static str, failed: bool, reason: Option<&str>) {
        if let Some((log, session, point, plugin)) = self.logging.take() {
            log.hook_finished(&session, point, &plugin, outcome, failed, reason);
        }
        let Some(mut span) = self.span.take() else {
            return;
        };
        let mut attrs = vec![opentelemetry::KeyValue::new("hook.outcome", outcome)];
        if failed {
            attrs.push(opentelemetry::KeyValue::new("servo.outcome", "error"));
        }
        if self.content
            && let Some(reason) = reason
        {
            attrs.push(opentelemetry::KeyValue::new(
                "servo.content.hook_reason",
                reason.to_owned(),
            ));
        }
        let status = if failed {
            opentelemetry::trace::Status::error(outcome)
        } else {
            opentelemetry::trace::Status::Ok
        };
        span.finish(status, attrs);
    }
}

fn is_logging_warning(payload: &EventPayload) -> bool {
    matches!(
        payload,
        EventPayload::Warning { code, .. } if code == LOGGING_WARNING_CODE
    )
}

/// How many events a subscriber may fall behind before it is told it lagged.
///
/// Big enough for a burst of streamed deltas between two redraws of a surface,
/// small enough that a subscriber nobody reads cannot grow the process without
/// bound.
pub const FANOUT_CAPACITY: usize = 1024;

/// A sink that records a session's events and hands them to every watcher.
///
/// It writes to the sink that owns durability first, so an event a watcher sees
/// is one the log has, and an event whose write failed is neither recorded nor
/// broadcast. What it hands the event to next is the frontend, and that is last:
/// a frontend that refuses the event can cost the session its drawing, not the
/// record of it, and it is already kept here by then. The committed events are
/// also kept here: a surface that opens a resumed session has no watcher of its
/// own yet, and both its first `snapshot` and a replay `subscribe(Some(n))` are
/// answered from this list rather than from a re-read of the log on the loop's
/// path.
pub struct Fanout {
    /// The sink that owns durability, and with it the log's lock. Held behind a
    /// lock so [`Fanout::release`] can let go of it while handles on this fanout
    /// remain: an `Arc` a frontend still holds must not keep a finished session's
    /// log locked against the resume that follows.
    inner: Mutex<Option<Arc<dyn EventSink>>>,
    /// What the event is handed to once it is durable and recorded, or nothing
    /// for a fanout nobody draws through. Let go of with `inner`, so a frontend
    /// the session has finished with is dropped with the log it drew. A frontend
    /// that unwinds on an event is let go of at once: the teardown that follows
    /// writes through this fanout too, and a sink that panicked once will panic
    /// again, which would take the ending with it.
    forward: Mutex<Option<Arc<dyn EventSink>>>,
    live: broadcast::Sender<Live>,
    /// Set when the session ends, so every watcher's stream ends rather than
    /// waiting on a broadcast that no one will ever send to again.
    ended: watch::Sender<bool>,
    /// Under one lock because a subscriber's starting point and what is already
    /// committed have to agree: a commit landing between them would be replayed
    /// as a gap it is not.
    record: Mutex<Record>,
}

/// What a watcher receives: the event, the slot it was broadcast in so a reader
/// that lagged can say exactly which slots it missed, and when it was handed
/// over, which is where a surface's arrival-to-render measurement starts.
#[derive(Clone)]
struct Live {
    at: u64,
    queued: Instant,
    event: Event,
}

/// A committed event and the slot it was broadcast in, or `0` for one a resumed
/// log already held before this fanout existed.
struct Recorded {
    at: u64,
    event: Event,
}

struct Record {
    /// How many events have been broadcast through `live`.
    sent: u64,
    committed: Vec<Recorded>,
}

impl Record {
    /// The committed events in the slots `(first, last]`, which are the ones a
    /// lag can supply from the log instead of losing.
    fn committed_between(&self, first: u64, last: u64) -> Vec<Event> {
        // The slots only go up as events arrive, so the two ends are found by
        // search: a lag recovery that copied every event of a long session while
        // holding the record would block publication on the same lock, and a
        // subscriber that keeps lagging would pay for the whole log each time.
        let from = self
            .committed
            .partition_point(|recorded| recorded.at <= first);
        let to = self
            .committed
            .partition_point(|recorded| recorded.at <= last);
        self.committed[from..to]
            .iter()
            .map(|recorded| recorded.event.clone())
            .collect()
    }
}

impl fmt::Debug for Fanout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fanout")
            .field("watchers", &self.live.receiver_count())
            .finish_non_exhaustive()
    }
}

impl Fanout {
    /// A fanout over `inner`, keeping the events `history` already recorded and
    /// handing each new one to `forward` once it is kept.
    ///
    /// `inner` owns durability and `forward` is the frontend, or whatever else
    /// filed the event after the record did: the order is the log, then this
    /// fanout's record and broadcast, then that.
    ///
    /// `history` is what a resumed session's log folded to so far: without it a
    /// surface that opens an old session would start with no transcript.
    #[must_use]
    pub fn new(
        inner: Arc<dyn EventSink>,
        forward: Arc<dyn EventSink>,
        capacity: usize,
        history: Vec<Event>,
    ) -> Arc<Self> {
        let (live, _) = broadcast::channel(capacity.max(1));
        let (ended, _) = watch::channel(false);
        let committed = history
            .into_iter()
            .map(|event| Recorded { at: 0, event })
            .collect();
        Arc::new(Self {
            inner: Mutex::new(Some(inner)),
            forward: Mutex::new(Some(forward)),
            live,
            ended,
            record: Mutex::new(Record { sent: 0, committed }),
        })
    }

    /// The committed events, in the order the log has them.
    #[must_use]
    pub fn committed(&self) -> Vec<Event> {
        let record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        record
            .committed
            .iter()
            .map(|recorded| recorded.event.clone())
            .collect()
    }

    /// The committed events after `after`, which is what a replay owes a reader.
    #[must_use]
    pub fn committed_since(&self, after: Option<u64>) -> Vec<Event> {
        let after = after.unwrap_or(0);
        let record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        record
            .committed
            .iter()
            .map(|recorded| &recorded.event)
            .filter(|event| event.seq.is_some_and(|seq| seq > after))
            .cloned()
            .collect()
    }

    /// Let go of the log, and end every watcher's stream.
    ///
    /// Called when the session has ended: the writer is dropped here rather than
    /// when the last handle drops, because a frontend's `Arc` on this fanout is
    /// not the record's owner and must not hold the log's lock.
    pub fn release(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(sink) = inner.as_ref() {
            let _ = sink.sync();
        }
        inner.take();
        drop(inner);
        // The frontend goes with the log: a handle or a subscription a surface
        // still holds must not keep its writer, and whatever that writer flushes
        // on the way out, alive past the session that drew through it.
        self.forward
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        // `send_replace` rather than `send`: with no watcher yet the value is
        // still stored, so a handle that subscribes after the session ended sees
        // that it did instead of waiting on a stream nobody will write to.
        self.ended.send_replace(true);
    }

    /// Watch this session's events, from `since` or from now.
    ///
    /// `None` is live only, which is the surface that opened the session: it has
    /// the transcript from [`Fanout::committed`] and wants nothing twice. `Some(n)`
    /// replays what the log kept after `n` before it starts listening, so a surface
    /// whose stream broke loses nothing it could have recorded.
    #[must_use]
    pub fn subscribe(self: &Arc<Self>, since: Option<u64>) -> EventStream {
        // The receiver is created and the watermark taken inside one hold of the
        // history: a commit cannot land between them, so an event is either in the
        // replay or on the receiver and never in neither. Live only takes the
        // sequence it starts from, or a burst the reader falls behind on before its
        // first read would be replayed as if it had missed the whole transcript.
        let ended = self.ended.subscribe();
        let (live, backlog, watermark, seen) = {
            let record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
            // Taken before the receiver, under the same lock the next broadcast
            // assigns its slot under, so the slot this reader starts after is the
            // last one it could have been given.
            let seen = record.sent;
            let live = self.live.subscribe();
            let backlog: Vec<Event> = match since {
                Some(after) => record
                    .committed
                    .iter()
                    .map(|recorded| &recorded.event)
                    .filter(|event| event.seq.is_some_and(|seq| seq > after))
                    .cloned()
                    .collect(),
                None => Vec::new(),
            };
            let watermark = match since {
                Some(after) => backlog.last().and_then(|event| event.seq).or(Some(after)),
                None => record
                    .committed
                    .last()
                    .and_then(|recorded| recorded.event.seq),
            };
            drop(record);
            (live, backlog, watermark, seen)
        };
        let replay = backlog.into_iter().map(|event| StreamItem::Event {
            event: Box::new(event),
            queued_at: None,
        });
        let watching = Watching {
            fanout: Arc::clone(self),
            live,
            ended,
            watermark,
            seen,
            pending: VecDeque::new(),
        };
        stream::iter(replay)
            .chain(stream::unfold(watching, next_watched))
            .boxed()
    }
}

impl EventSink for Fanout {
    fn sync(&self) -> io::Result<()> {
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner
            .as_ref()
            .ok_or_else(|| io::Error::other("the session has ended"))?
            .sync()
    }

    fn write(&self, event: Event) -> io::Result<()> {
        // Held for the whole write, the history update, the broadcast and the hand
        // to the frontend, and it is the lock `release` takes: a close waits for
        // the write that is in flight instead of letting go of the log underneath
        // it. The same hold is what serializes two writers, so a transient event
        // cannot overtake a committed one between its write and its publication,
        // and two frontends are handed events in the order the log has them.
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let inner = inner
            .as_ref()
            .ok_or_else(|| io::Error::other("the session has ended"))?;
        // Written before it is recorded: a watcher that sees this event before
        // the log has it could be told about an event whose write then failed.
        inner.write(event.clone())?;
        // The slot is assigned, the event recorded, and the broadcast made under
        // one hold, so a subscriber that starts in between is on one side of it
        // rather than holding a watermark for a slot it will never be given.
        let mut record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        record.sent += 1;
        let at = record.sent;
        if event.seq.is_some() {
            record.committed.push(Recorded {
                at,
                event: event.clone(),
            });
        }
        let queued = Instant::now();
        let _ = self.live.send(Live {
            at,
            queued,
            event: event.clone(),
        });
        // The record is complete before the frontend is called: a sink that
        // reads the committed events from inside its own write must not wait on
        // this writer's hold of the record.
        drop(record);
        // Last, and after the record: a frontend that refuses this event, or
        // unwinds on it, is a surface that missed a drawing. The log has the
        // event, and both the snapshot and a replay still hand it back.
        //
        // A refusal is not an error here. This write already happened, and the
        // emitter latches the first error it is given as the log's failure: a
        // frontend whose writer is gone would stop the session recording its own
        // end. An unwind is not swallowed either -- it still ends the session,
        // which is what a bug in a frontend means -- but the sink is let go of
        // first, because the teardown that follows writes through this fanout and
        // a sink that panicked on the way in will panic on the way out.
        // One drawing at a time, so the hold stays across the write; the hold is
        // what has to be gone before the sink is taken, because the unwind below
        // re-enters this lock.
        let unwound = {
            let slot = self.forward.lock().unwrap_or_else(PoisonError::into_inner);
            match slot.as_ref() {
                Some(forward) => {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| forward.write(event)))
                        .err()
                }
                None => None,
            }
        };
        let Some(unwound) = unwound else {
            return Ok(());
        };
        // Let go of the sink before re-raising: `drive` answers the unwind by
        // finishing the turn it was in, and that repair writes through this
        // fanout to name the calls the log announced but never ran. A sink that
        // panicked on the way in would panic on the way out, and that second
        // unwind is outside the guard the turn's own was caught in -- it would
        // take the task with it, and the children it spawned and the session's
        // end hooks with it.
        self.forward
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        std::panic::resume_unwind(unwound)
    }
}

/// One subscriber's place in the stream.
struct Watching {
    fanout: Arc<Fanout>,
    live: broadcast::Receiver<Live>,
    /// Set when the session ends: the stream ends with it.
    ended: watch::Receiver<bool>,
    /// The last committed sequence handed out: what makes a live event either new
    /// or one the replay already covered.
    watermark: Option<u64>,
    /// The last broadcast slot the reader was given, so a lag can name the slots
    /// it missed rather than guessing from the buffer's capacity.
    seen: u64,
    /// Items owed to the reader that are not the next live event: the committed
    /// events a lag skipped, and the notice that follows them.
    pending: VecDeque<StreamItem>,
}

impl Watching {
    /// Catch up on the slots the buffer dropped before this reader was given
    /// them.
    ///
    /// The log can supply the committed events that occupied exactly those
    /// slots, and nothing else: an event still in the buffer arrives in its own
    /// place, in the order it was written, so replaying it here would put it
    /// ahead of the deltas written before it. What is left over is what the
    /// reader lost.
    fn lag(&mut self, dropped: u64) {
        let first = self.seen;
        let last = first.saturating_add(dropped);
        self.seen = last;
        let replayed = {
            let record = self
                .fanout
                .record
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            record.committed_between(first, last)
        };
        let count = u64::try_from(replayed.len()).unwrap_or(u64::MAX);
        for event in replayed {
            if let Some(seq) = event.seq {
                // A subscriber that started from a cursor already has these: the
                // replay answered them, and recovering them here would hand back
                // events it asked to start after.
                if self.watermark.is_some_and(|seen| seq <= seen) {
                    continue;
                }
                self.watermark = Some(seq);
            }
            self.pending.push_back(StreamItem::Event {
                event: Box::new(event),
                queued_at: None,
            });
        }
        if dropped > count {
            self.pending.push_back(StreamItem::Lagged {
                dropped: dropped - count,
            });
        }
    }

    /// Give the reader what the session's ending still owes it, then say the
    /// stream is over.
    ///
    /// A stream that ended on the release rather than on the queue drained would
    /// lose the events already written to it, which is exactly the tail a
    /// frontend needs: the last `turn.finished`, or the teardown error that
    /// explains why the session is gone.
    fn close_out(mut self) -> Option<(StreamItem, Watching)> {
        loop {
            match self.live.try_recv() {
                Ok(Live { at, queued, event }) => {
                    self.seen = at;
                    if let Some(seq) = event.seq {
                        if self.watermark.is_some_and(|seen| seq <= seen) {
                            continue;
                        }
                        self.watermark = Some(seq);
                    }
                    self.pending.push_back(StreamItem::Event {
                        event: Box::new(event),
                        queued_at: Some(queued),
                    });
                }
                // Ending the stream is not a reason to skip what the buffer
                // dropped before it ended: the log still has the committed ones.
                Err(broadcast::error::TryRecvError::Lagged(dropped)) => self.lag(dropped),
                Err(_) => break,
            }
        }
        let missed = self.fanout.committed_since(self.watermark);
        for event in missed {
            if let Some(seq) = event.seq {
                self.watermark = Some(self.watermark.map_or(seq, |at| at.max(seq)));
            }
            self.pending.push_back(StreamItem::Event {
                event: Box::new(event),
                queued_at: None,
            });
        }
        self.pending.pop_front().map(|item| (item, self))
    }
}

async fn next_watched(mut watching: Watching) -> Option<(StreamItem, Watching)> {
    loop {
        if let Some(item) = watching.pending.pop_front() {
            return Some((item, watching));
        }
        if *watching.ended.borrow() {
            return watching.close_out();
        }
        let received = tokio::select! {
            // Released, or dropped: either way the session is over. The stream
            // still owes what it was already given: ending is not a reason to
            // swallow the turn's last events.
            _ = watching.ended.changed() => return watching.close_out(),
            received = watching.live.recv() => received,
        };
        match received {
            Ok(Live { at, queued, event }) => {
                watching.seen = at;
                if let Some(seq) = event.seq {
                    if watching.watermark.is_some_and(|seen| seq <= seen) {
                        continue;
                    }
                    watching.watermark = Some(seq);
                }
                let item = StreamItem::Event {
                    event: Box::new(event),
                    queued_at: Some(queued),
                };
                return Some((item, watching));
            }
            Err(broadcast::error::RecvError::Lagged(dropped)) => watching.lag(dropped),
            Err(broadcast::error::RecvError::Closed) => return watching.close_out(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::{Mutex, mpsc};
    use std::thread;
    use std::time::Duration;

    use servo_agent_sdk::TurnReason;

    use super::*;

    #[derive(Default)]
    struct Recorder {
        events: Mutex<Vec<Event>>,
    }

    impl Recorder {
        fn events(&self) -> Vec<Event> {
            self.events
                .lock()
                .expect("no test poisons the lock")
                .clone()
        }
    }

    impl EventSink for Recorder {
        fn write(&self, event: Event) -> io::Result<()> {
            self.events
                .lock()
                .expect("no test poisons the lock")
                .push(event);
            Ok(())
        }
    }

    /// A sink that is full from the first event, standing in for a full disk.
    struct Full(Mutex<usize>);

    impl EventSink for Full {
        fn write(&self, _event: Event) -> io::Result<()> {
            *self.0.lock().expect("no test poisons the lock") += 1;
            Err(io::Error::new(io::ErrorKind::StorageFull, "no space left"))
        }
    }

    /// A sink that takes `accept` events and then fails every write, recording
    /// every attempt so a test can see whether anything followed the failure.
    struct DiesAfter {
        accept: usize,
        attempts: Mutex<Vec<Event>>,
    }

    impl DiesAfter {
        fn new(accept: usize) -> Arc<Self> {
            Arc::new(Self {
                accept,
                attempts: Mutex::new(Vec::new()),
            })
        }

        fn attempts(&self) -> Vec<Event> {
            self.attempts
                .lock()
                .expect("no test poisons the lock")
                .clone()
        }
    }

    impl EventSink for DiesAfter {
        fn write(&self, event: Event) -> io::Result<()> {
            let mut attempts = self.attempts.lock().expect("no test poisons the lock");
            attempts.push(event);
            if attempts.len() > self.accept {
                return Err(io::Error::new(io::ErrorKind::StorageFull, "no space left"));
            }
            Ok(())
        }
    }

    /// A sink that reads the emitter's failure from inside `write`, which is the
    /// re-entrant read a single shared lock would deadlock on.
    #[derive(Default)]
    struct ReadsFailureInsideWrite {
        emitter: Mutex<Option<Arc<Emitter>>>,
        seen: Mutex<Vec<bool>>,
    }

    impl EventSink for ReadsFailureInsideWrite {
        fn write(&self, _event: Event) -> io::Result<()> {
            let emitter = self
                .emitter
                .lock()
                .expect("no test poisons the lock")
                .clone()
                .expect("the emitter is installed before the first commit");
            let failed = emitter.failure().is_some();
            self.seen
                .lock()
                .expect("no test poisons the lock")
                .push(failed);
            Ok(())
        }
    }

    /// A sink whose write stays in flight until the test lets it finish, standing
    /// in for a log write that a close arrives while it is running.
    struct Gated {
        started: mpsc::Sender<()>,
        finish: Mutex<mpsc::Receiver<()>>,
    }

    impl EventSink for Gated {
        fn write(&self, _event: Event) -> io::Result<()> {
            let _ = self.started.send(());
            self.finish
                .lock()
                .expect("no test poisons the lock")
                .recv()
                .map_err(|_| io::Error::other("the test went away"))
        }
    }

    fn payload() -> EventPayload {
        EventPayload::Warning {
            code: "test".into(),
            message: "a warning".into(),
        }
    }

    fn recorder() -> Arc<Recorder> {
        Arc::new(Recorder::default())
    }

    #[test]
    fn a_close_waits_for_the_write_that_is_in_flight() {
        let (started, started_at) = mpsc::channel();
        let (finish, finishing) = mpsc::channel();
        let sink = Arc::new(Gated {
            started,
            finish: Mutex::new(finishing),
        });
        let fanout = Fanout::new(
            Arc::clone(&sink) as Arc<dyn EventSink>,
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        );
        let writing = Arc::clone(&fanout);
        let writer = thread::spawn(move || {
            writing
                .write(Event::transient(payload()))
                .expect("the write finishes")
        });
        started_at.recv().expect("the write started");
        let (closed, close_finished) = mpsc::channel();
        let closing = Arc::clone(&fanout);
        thread::spawn(move || {
            closing.release();
            let _ = closed.send(());
        });
        assert!(
            close_finished
                .recv_timeout(Duration::from_millis(200))
                .is_err(),
            "the close waits for the write in flight instead of letting go of the log"
        );
        finish.send(()).expect("the write is waiting");
        writer.join().expect("the writer finishes");
        close_finished
            .recv_timeout(Duration::from_secs(5))
            .expect("the close finishes once the write has");
    }

    #[test]
    fn committed_events_are_numbered_from_one_without_gaps() {
        let recorder = recorder();
        let emitter = Emitter::with_clock(recorder.clone(), || "1970-01-01T00:00:00.000Z".into());
        for _ in 0..3 {
            emitter.commit(payload());
        }
        let seqs: Vec<_> = recorder
            .events()
            .iter()
            .filter_map(|event| event.seq)
            .collect();
        assert_eq!(seqs, [1, 2, 3]);
        assert_eq!(emitter.next_seq(), 4);
    }

    #[test]
    fn a_transient_event_has_no_sequence_and_no_time() {
        let recorder = recorder();
        let emitter = Emitter::with_clock(recorder.clone(), || "unused".into());
        emitter.transient(payload());
        let event = recorder.events().remove(0);
        assert!(!event.is_committed());
        assert_eq!(event.seq, None);
        assert_eq!(event.ts, None);
    }

    #[test]
    fn numbering_can_continue_a_resumed_log() {
        let recorder = recorder();
        let emitter = Emitter::resume_from(recorder.clone(), 41);
        emitter.commit(payload());
        assert_eq!(recorder.events()[0].seq, Some(42));
    }

    /// A frontend that reads the committed events during its own write.
    #[derive(Default)]
    struct ReadsRecordDuringWrite {
        fanout: Mutex<Option<std::sync::Weak<Fanout>>>,
        record_was_free: AtomicBool,
    }

    impl EventSink for ReadsRecordDuringWrite {
        fn write(&self, _event: Event) -> io::Result<()> {
            let fanout = self
                .fanout
                .lock()
                .expect("no test poisons the lock")
                .as_ref()
                .and_then(std::sync::Weak::upgrade);
            if let Some(fanout) = fanout {
                self.record_was_free
                    .store(fanout.record.try_lock().is_ok(), Ordering::SeqCst);
            }
            Ok(())
        }
    }

    #[test]
    fn a_frontend_can_read_the_record_while_it_is_handed_the_event() {
        let frontend = Arc::new(ReadsRecordDuringWrite::default());
        let fanout = Fanout::new(
            recorder(),
            Arc::clone(&frontend) as Arc<dyn EventSink>,
            8,
            Vec::new(),
        );
        *frontend.fanout.lock().expect("no test poisons the lock") = Some(Arc::downgrade(&fanout));
        fanout
            .write(Event::transient(payload()))
            .expect("the write succeeds");
        assert!(
            frontend.record_was_free.load(Ordering::SeqCst),
            "the record stayed locked across the frontend's write"
        );
    }

    /// A frontend that unwinds, standing in for a surface bug mid-draw.
    struct Dies;

    impl EventSink for Dies {
        fn write(&self, _event: Event) -> io::Result<()> {
            panic!("the frontend unwound")
        }
    }

    /// A frontend that records the event and then unwinds on it, standing in for
    /// a drawing bug on the loop's own path.
    struct Interrupts {
        inner: Arc<dyn EventSink>,
    }

    impl EventSink for Interrupts {
        fn write(&self, event: Event) -> io::Result<()> {
            self.inner.write(event)?;
            panic!("the frontend unwound after drawing")
        }
    }

    /// A frontend that says it is gone when it is dropped, so a test can see
    /// whether the session let go of it.
    struct Vanishing(Arc<AtomicBool>);

    impl EventSink for Vanishing {
        fn write(&self, _event: Event) -> io::Result<()> {
            Ok(())
        }
    }

    impl Drop for Vanishing {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// The log first and the frontend last, so a frontend that unwinds costs the
    /// drawing, not the event: the record and both ways of reading it back still
    /// have it.
    #[test]
    fn a_frontend_that_unwinds_after_the_record_cannot_hide_the_event() {
        let log = recorder();
        let fanout = Fanout::new(
            Arc::clone(&log) as Arc<dyn EventSink>,
            Arc::new(Dies),
            8,
            Vec::new(),
        );
        let emitter = Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>);

        let unwound =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| emitter.commit(payload())));
        assert!(unwound.is_err(), "the frontend did not unwind");

        assert_eq!(log.events().len(), 1, "the log lost the event");
        let kept = fanout.committed();
        assert_eq!(kept.len(), 1, "the record lost the event");
        assert_eq!(kept[0].seq, Some(1));
        let replayed: Vec<Event> = fanout.committed_since(None);
        assert_eq!(replayed.len(), 1, "the replay lost the event");

        // The frontend's unwind does not end the record for what follows it.
        emitter.commit(payload());
        assert_eq!(fanout.committed().len(), 2, "a later event was lost");
    }

    /// A frontend that unwinds is let go of, not asked again: the teardown that
    /// follows a failure writes through the same fanout, and a sink that panicked
    /// on the way in would panic on the way out, taking the ending with it.
    #[test]
    fn a_frontend_that_unwinds_is_not_asked_again() {
        let log = recorder();
        let frontend = recorder();
        let fanout = Fanout::new(
            Arc::clone(&log) as Arc<dyn EventSink>,
            Arc::new(Interrupts {
                inner: Arc::clone(&frontend) as Arc<dyn EventSink>,
            }),
            8,
            Vec::new(),
        );
        let emitter = Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>);

        let unwound =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| emitter.commit(payload())));
        assert!(unwound.is_err(), "the frontend did not unwind");
        assert_eq!(frontend.events().len(), 1);

        // The write the teardown makes must not reach the sink again.
        emitter.commit(payload());
        assert_eq!(frontend.events().len(), 1, "the frontend was asked again");
        assert_eq!(
            log.events().len(),
            2,
            "the record lost the teardown's event"
        );
    }

    /// A frontend whose writer is gone stops the drawings, not the record: an
    /// error here would latch as the log's failure and the session would never
    /// record its own end.
    #[test]
    fn a_frontend_that_refuses_an_event_does_not_fail_the_log() {
        let log = recorder();
        let full = Arc::new(Full(Mutex::new(0)));
        let fanout = Fanout::new(
            Arc::clone(&log) as Arc<dyn EventSink>,
            Arc::clone(&full) as Arc<dyn EventSink>,
            8,
            Vec::new(),
        );
        let emitter = Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>);

        emitter.commit(payload());
        emitter.commit(payload());

        assert_eq!(*full.0.lock().unwrap(), 2, "the frontend was not offered");
        assert_eq!(log.events().len(), 2, "the log stopped taking events");
        assert!(
            emitter.failure().is_none(),
            "the frontend was taken for the log"
        );
    }

    /// A closed session lets go of the frontend it drew through, whatever else
    /// still holds the fanout: a surface's writer must not outlive the log it
    /// was drawing, or the resume that follows writes through a session that is
    /// over.
    #[test]
    fn a_close_lets_go_of_the_frontend_it_drew_through() {
        let gone = Arc::new(AtomicBool::new(false));
        let fanout = Fanout::new(
            recorder() as Arc<dyn EventSink>,
            Arc::new(Vanishing(Arc::clone(&gone))),
            8,
            Vec::new(),
        );
        let held = Arc::clone(&fanout);

        fanout.release();

        assert!(
            gone.load(Ordering::SeqCst),
            "the frontend outlived the session"
        );
        drop(held);
    }

    #[test]
    fn the_discarding_sink_keeps_nothing() {
        let emitter = Emitter::new(Arc::new(DiscardEvents));
        emitter.commit(payload());
        emitter.transient(payload());
        assert_eq!(emitter.next_seq(), 2);
    }

    /// The first failure is the one reported, and it stops the record: a write
    /// after a hole would let a later event make the log look complete.
    #[test]
    fn a_sink_failure_latches_the_first_error() {
        let full = Arc::new(Full(Mutex::new(0)));
        let emitter = Emitter::new(full.clone());
        emitter.commit(payload());
        emitter.commit(payload());

        let failure = emitter.failure().expect("the sink failed");
        assert_eq!(failure.kind(), io::ErrorKind::StorageFull);
        assert_eq!(*full.0.lock().unwrap(), 1);
    }

    /// A transient event is a live broadcast, not the record: losing it is not a
    /// reason to stop.
    #[test]
    fn a_transient_failure_does_not_latch() {
        let full = Arc::new(Full(Mutex::new(0)));
        let emitter = Emitter::new(full);
        emitter.transient(payload());
        assert!(emitter.failure().is_none());
    }

    /// The loop emits from more than one thread. Numbering and appending are the
    /// same critical section, so the sink sees one gap-free stream in order.
    #[test]
    fn concurrent_commits_are_numbered_without_gaps_in_sink_order() {
        const THREADS: u64 = 4;
        const EACH: u64 = 100;

        let recorder = recorder();
        let emitter = Emitter::with_clock(recorder.clone(), || "1970-01-01T00:00:00.000Z".into());
        thread::scope(|scope| {
            for _ in 0..THREADS {
                scope.spawn(|| {
                    for _ in 0..EACH {
                        emitter.commit(payload());
                    }
                });
            }
        });

        let seqs: Vec<u64> = recorder
            .events()
            .iter()
            .map(|event| event.seq.expect("a committed event is numbered"))
            .collect();
        assert_eq!(seqs, (1..=THREADS * EACH).collect::<Vec<_>>());
        assert_eq!(emitter.next_seq(), THREADS * EACH + 1);
    }

    /// A failure is latched once and is the last attempt: later commits are
    /// no-ops, so the record cannot be extended past its hole.
    #[test]
    fn a_failure_is_latched_once_and_stops_the_record() {
        let sink = DiesAfter::new(2);
        let emitter = Emitter::new(sink.clone());
        for _ in 0..5 {
            emitter.commit(payload());
        }

        let failure = emitter.failure().expect("the sink failed");
        assert_eq!(failure.kind(), io::ErrorKind::StorageFull);
        let attempts = sink.attempts();
        assert_eq!(
            attempts
                .iter()
                .filter_map(|event| event.seq)
                .collect::<Vec<_>>(),
            [1, 2, 3],
            "the third write failed and nothing followed it"
        );
        assert_eq!(emitter.next_seq(), 4);
    }

    /// The same guarantee under contention: whichever thread hits the failure,
    /// it latches there and no other thread appends or numbers after it.
    #[test]
    fn a_failure_under_contention_is_the_last_write() {
        const THREADS: usize = 4;
        const EACH: usize = 100;

        let sink = DiesAfter::new(5);
        let emitter = Emitter::with_clock(sink.clone(), || "1970-01-01T00:00:00.000Z".into());
        thread::scope(|scope| {
            for _ in 0..THREADS {
                scope.spawn(|| {
                    for _ in 0..EACH {
                        emitter.commit(payload());
                    }
                });
            }
        });

        let attempts = sink.attempts();
        assert_eq!(
            attempts
                .iter()
                .filter_map(|event| event.seq)
                .collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 6],
            "five accepted writes, then the failure, then nothing"
        );
        assert!(emitter.failure().is_some());
        assert_eq!(emitter.next_seq(), 7);
    }

    /// Reading the failure from inside a sink's `write` must not deadlock: that
    /// is why the write runs under its own gate, not the `failed` lock.
    #[test]
    fn a_sink_can_read_the_failure_while_it_is_being_written_to() {
        let sink = Arc::new(ReadsFailureInsideWrite::default());
        let emitter = Arc::new(Emitter::with_clock(sink.clone(), || "unused".into()));
        *sink.emitter.lock().expect("no test poisons the lock") = Some(emitter.clone());

        emitter.commit(payload());
        emitter.commit(payload());

        assert_eq!(
            *sink.seen.lock().expect("no test poisons the lock"),
            [false, false]
        );
        assert_eq!(emitter.next_seq(), 3);
    }

    /// A sink that tells a test whether it still exists, through the channel it
    /// holds open the way the log sink holds the session's log lock.
    struct Holds(mpsc::Sender<()>);

    impl EventSink for Holds {
        fn write(&self, _event: Event) -> io::Result<()> {
            let _ = self.0.send(());
            Ok(())
        }
    }

    /// A handle a plugin still holds on a child it started must not keep the
    /// child's log open after the child ended, or the child could not be
    /// resumed in this process.
    #[test]
    fn a_released_emitter_lets_go_of_what_it_wrote_to() {
        let (alive, held) = mpsc::channel();
        let emitter = Emitter::new(Arc::new(Holds(alive)));
        emitter.commit(payload());
        assert!(held.recv().is_ok(), "the sink is there to be written to");

        emitter.release();

        assert!(
            matches!(held.recv(), Err(mpsc::RecvError)),
            "a released emitter holds nothing open"
        );
        emitter.commit(payload());
        let failure = emitter.failure().expect("a commit after release latches");
        assert_eq!(failure.kind(), io::ErrorKind::Other);
        assert!(
            failure.to_string().contains("the session has ended"),
            "{failure}"
        );
    }

    struct SyncFails(Mutex<usize>);

    impl EventSink for SyncFails {
        fn write(&self, _event: Event) -> io::Result<()> {
            Ok(())
        }

        fn sync(&self) -> io::Result<()> {
            *self.0.lock().expect("no test poisons the lock") += 1;
            Err(io::Error::new(io::ErrorKind::Other, "flush failed"))
        }
    }

    /// Ending a session flushes the sink, and a failed flush is recorded rather
    /// than dropped with the sink.
    #[test]
    fn a_release_latches_a_failed_sync() {
        let sink = Arc::new(SyncFails(Mutex::new(0)));
        let emitter = Emitter::new(sink.clone());
        emitter.commit(payload());

        emitter.release();

        assert_eq!(*sink.0.lock().expect("no test poisons the lock"), 1);
        let failure = emitter.failure().expect("the failed flush is latched");
        assert!(failure.to_string().contains("flush failed"), "{failure}");
        emitter.commit(payload());
        assert_eq!(
            emitter.next_seq(),
            2,
            "nothing is written after the flush failed"
        );
    }

    /// A fanout over a recorder, with room for `capacity` live events.
    fn fanout(capacity: usize) -> Arc<Fanout> {
        Fanout::new(recorder(), Arc::new(DiscardEvents), capacity, Vec::new())
    }

    fn emitter_over(fanout: &Arc<Fanout>) -> Emitter {
        Emitter::with_clock(Arc::clone(fanout) as Arc<dyn EventSink>, || {
            "1970-01-01T00:00:00.000Z".into()
        })
    }

    /// A live-only subscription starts at what the surface already has: falling
    /// behind before its first read must not be answered with the transcript it
    /// was not asking for.
    #[tokio::test]
    async fn a_live_subscription_that_lags_before_its_first_read_replays_nothing_it_had() {
        let fanout = fanout(2);
        let emitter = emitter_over(&fanout);
        for _ in 0..5 {
            emitter.commit(payload());
        }
        let mut events = fanout.subscribe(None);
        // More than the buffer holds, so the receiver has lagged by the time the
        // reader asks for anything.
        for _ in 0..5 {
            emitter.commit(payload());
        }
        let first = tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
            .await
            .expect("the replay is already there")
            .expect("a stream with more to say");
        let seq = match first {
            StreamItem::Event { event, .. } => event.seq.expect("a committed event"),
            StreamItem::Lagged { dropped } => panic!("a gap reported before the replay: {dropped}"),
        };
        assert!(
            seq > 5,
            "the events the surface already had are not replayed: {seq}"
        );
    }

    /// The item says when the fanout handed it over, so a surface can time
    /// arrival to render from the queue rather than from its own loop.
    #[tokio::test]
    async fn a_live_event_carries_the_moment_it_was_handed_over() {
        let fanout = fanout(4);
        let emitter = emitter_over(&fanout);
        let mut events = fanout.subscribe(None);
        let before = Instant::now();
        emitter.transient(payload());
        let item = tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
            .await
            .expect("the event is waiting")
            .expect("a stream with more to say");
        match item {
            StreamItem::Event { queued_at, .. } => {
                let queued = queued_at.expect("a live event says when it was handed over");
                assert!(
                    queued >= before && queued <= Instant::now(),
                    "the moment is the one it was queued at"
                );
            }
            StreamItem::Lagged { dropped } => panic!("nothing was dropped: {dropped}"),
        }
    }

    /// An event replayed from the log never waited in a queue, so it says
    /// nothing about when it was handed over and is timed from the fold.
    #[tokio::test]
    async fn a_replayed_event_never_waited_in_a_queue() {
        let fanout = fanout(4);
        let emitter = emitter_over(&fanout);
        emitter.commit(payload());
        let mut events = fanout.subscribe(Some(0));
        let item = tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
            .await
            .expect("the replay is already there")
            .expect("a stream with more to say");
        match item {
            StreamItem::Event { event, queued_at } => {
                assert_eq!(event.seq, Some(1));
                assert!(queued_at.is_none(), "a replay has no moment of its own");
            }
            StreamItem::Lagged { dropped } => panic!("nothing was dropped: {dropped}"),
        }
    }

    /// The buffer evicts deltas and committed events alike, and only the log can
    /// give the committed ones back: what a reader is told it lost is the rest.
    #[tokio::test]
    async fn a_lag_counts_the_deltas_the_log_cannot_supply() {
        let fanout = fanout(2);
        let emitter = emitter_over(&fanout);
        let mut events = fanout.subscribe(None);
        // Two slots, four events: both deltas fall out of the buffer, and both
        // committed events are still in the log.
        emitter.transient(payload());
        emitter.transient(payload());
        emitter.commit(payload());
        emitter.commit(payload());
        let mut seen = Vec::new();
        for _ in 0..3 {
            let item = tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
                .await
                .expect("the replay is already there");
            seen.push(item.expect("a stream with more to say"));
        }
        match &seen[0] {
            StreamItem::Lagged { dropped } => assert_eq!(
                *dropped, 2,
                "the two deltas were lost and the two committed events were not"
            ),
            StreamItem::Event { event, .. } => {
                panic!("a gap is reported before the buffer: {event:?}")
            }
        }
        assert!(
            matches!(&seen[1], StreamItem::Event { event, .. } if event.seq == Some(1)),
            "what the buffer kept arrives in the order it was written"
        );
        assert!(matches!(&seen[2], StreamItem::Event { event, .. } if event.seq == Some(2)));
    }

    /// A subscriber that started from a cursor is not owed what the cursor
    /// already covered, even when the log can hand those events back after a
    /// lag: the replay skipped them, and so must the recovery.
    #[tokio::test]
    async fn a_lagged_recovery_does_not_deliver_events_before_the_cursor() {
        let fanout = fanout(2);
        let emitter = emitter_over(&fanout);
        // The log is empty, so both committed events that fall out of the buffer
        // are ones the cursor has already covered.
        let mut events = fanout.subscribe(Some(2));
        for _ in 0..4 {
            emitter.commit(payload());
        }
        let mut seen = Vec::new();
        for _ in 0..2 {
            let item = tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
                .await
                .expect("the buffer still has events");
            seen.push(item.expect("a stream with more to say"));
        }
        let seqs: Vec<_> = seen
            .iter()
            .map(|item| match item {
                StreamItem::Event { event, .. } => event.seq.expect("a committed event"),
                StreamItem::Lagged { dropped } => {
                    panic!("a gap at or before the cursor: {dropped}")
                }
            })
            .collect();
        assert_eq!(seqs, [3, 4], "only what the cursor left is delivered");
    }

    /// A replay must not overtake what the buffer still holds: only the slots
    /// that fell out are recovered from the log, so a delta written before a
    /// committed event is still delivered before it.
    #[tokio::test]
    async fn a_lag_replays_only_the_slots_that_fell_out() {
        let fanout = fanout(2);
        let emitter = emitter_over(&fanout);
        let mut events = fanout.subscribe(None);
        emitter.commit(payload());
        emitter.commit(payload());
        emitter.transient(payload());
        emitter.commit(payload());
        let mut seen = Vec::new();
        for _ in 0..4 {
            let item = tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
                .await
                .expect("the stream answers");
            seen.push(item.expect("a stream with more to say"));
        }
        let seqs: Vec<Option<u64>> = seen
            .iter()
            .map(|item| match item {
                StreamItem::Event { event, .. } => event.seq,
                StreamItem::Lagged { dropped } => panic!("nothing was lost: {dropped}"),
            })
            .collect();
        assert_eq!(
            seqs,
            vec![Some(1), Some(2), None, Some(3)],
            "the write order survives the recovery"
        );
    }

    /// Ending the session is not a reason to drop what the stream already had:
    /// the events written before the release are read, and then the stream ends.
    #[tokio::test]
    async fn releasing_still_delivers_the_events_already_written() {
        let fanout = fanout(4);
        let emitter = emitter_over(&fanout);
        let mut events = fanout.subscribe(None);
        emitter.commit(payload());
        emitter.transient(payload());
        fanout.release();
        let mut seen = Vec::new();
        while let Some(item) =
            tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
                .await
                .expect("the stream ends rather than waiting")
        {
            seen.push(item);
        }
        assert!(
            matches!(&seen[0], StreamItem::Event { event, .. } if event.seq == Some(1)),
            "the committed event written before the release is read"
        );
        assert!(
            matches!(&seen[1], StreamItem::Event { event, .. } if event.seq.is_none()),
            "and the delta after it"
        );
        assert_eq!(seen.len(), 2, "then the stream ends");
    }

    /// A release overtaking a lag still owes the committed events the buffer
    /// dropped: closing out is not a second chance to lose them.
    #[tokio::test]
    async fn a_release_after_a_lag_still_delivers_the_committed_events() {
        let fanout = fanout(2);
        let emitter = emitter_over(&fanout);
        let mut events = fanout.subscribe(None);
        // Four committed events into two slots: the reader was never given any
        // of them, and the release comes before its first read.
        for _ in 0..4 {
            emitter.commit(payload());
        }
        fanout.release();
        let mut seqs = Vec::new();
        while let Some(item) =
            tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
                .await
                .expect("the stream ends rather than waiting")
        {
            match item {
                StreamItem::Event { event, .. } => seqs.extend(event.seq),
                StreamItem::Lagged { dropped } => panic!("nothing was lost: {dropped}"),
            }
        }
        assert_eq!(seqs, vec![1, 2, 3, 4], "every committed event survives");
    }

    /// A handle that subscribes after the session ended is told so immediately,
    /// rather than waiting for events nobody will write.
    #[tokio::test]
    async fn a_subscription_after_the_session_ended_ends_at_once() {
        let fanout = fanout(4);
        fanout.release();
        let mut events = fanout.subscribe(None);
        let ended = tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
            .await
            .expect("the stream ends rather than hanging")
            .is_none();
        assert!(ended, "an ended session owes nothing");
    }

    /// A session that has ended lets go of what it held, and its watchers end
    /// with it: a stream that waited on a broadcast nobody may send to again would
    /// never finish.
    #[tokio::test]
    async fn releasing_the_fanout_ends_every_stream_and_refuses_later_writes() {
        let fanout = fanout(4);
        let recorder = Arc::clone(&fanout) as Arc<dyn EventSink>;
        let emitter = emitter_over(&fanout);
        emitter.commit(payload());
        let mut events = fanout.subscribe(None);
        fanout.release();
        let ended = tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
            .await
            .expect("the stream ends rather than waiting")
            .is_none();
        assert!(ended, "the stream ends when the session does");
        emitter.commit(payload());
        assert!(
            emitter.failure().is_some(),
            "a write after the session ended is refused rather than recorded"
        );
        drop(recorder);
    }

    #[test]
    fn a_turn_reason_survives_the_round_trip_through_a_sink() {
        let recorder = recorder();
        let emitter = Emitter::new(recorder.clone());
        emitter.commit(EventPayload::TurnFinished {
            turn_id: servo_agent_sdk::TurnId::new("turn_1"),
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        let events = recorder.events();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            events[0].payload,
            EventPayload::TurnFinished {
                reason: TurnReason::Completed,
                ..
            }
        ));
    }

    fn temp_log(
        level: crate::config::LogLevel,
    ) -> (
        tempfile::TempDir,
        crate::logging::LocalLog,
        crate::logging::LocalLogHandle,
    ) {
        let dir = tempfile::tempdir().expect("temp");
        let log = crate::logging::LocalLog::at(dir.path());
        let handle = log.session(level, false, Vec::new());
        (dir, log, handle)
    }

    #[test]
    fn logging_observes_only_events_whose_durable_write_succeeded() {
        let (dir, _log, handle) = temp_log(crate::config::LogLevel::Info);
        let failed = Arc::new(Full(Mutex::new(0)));
        let emitter = Emitter::new(failed);
        emitter.attach_logging(&handle, &servo_agent_sdk::SessionId::from("ses_1"));
        emitter.commit(payload());
        assert!(!dir.path().join("logs").join("servo.log").exists());

        let recorder = recorder();
        let emitter = Emitter::with_clock(recorder.clone(), || "1970-01-01T00:00:00.000Z".into());
        emitter.attach_logging(&handle, &servo_agent_sdk::SessionId::from("ses_1"));
        emitter.commit(payload());
        let text = std::fs::read_to_string(dir.path().join("logs").join("servo.log")).expect("log");
        assert!(text.contains("warning code=\"test\""), "{text}");
        assert!(text.contains("session_id=\"ses_1\""), "{text}");
        assert_eq!(text.matches("session_id=").count(), 1, "{text}");
        assert_eq!(recorder.events().len(), 1);
    }

    #[test]
    fn a_logging_failure_reports_one_warning_without_failing_the_emitter() {
        let dir = tempfile::tempdir().expect("temp");
        let home = dir.path().join("home-is-a-file");
        std::fs::write(&home, "blocker").expect("blocker");
        let log = crate::logging::LocalLog::at(&home);
        assert!(!log.initialize());
        let handle = log.session(crate::config::LogLevel::Info, true, Vec::new());
        let recorder = recorder();
        let emitter = Emitter::new(recorder.clone());
        let session = servo_agent_sdk::SessionId::from("ses_visible");
        emitter.attach_logging(&handle, &session);
        emitter.commit(payload());
        assert!(
            emitter.failure().is_none(),
            "file failure must not fail the session"
        );
        let events = recorder.events();
        assert_eq!(events.len(), 2, "the event and its one logging warning");
        assert!(matches!(
            &events[1].payload,
            EventPayload::Warning { code, .. } if code == LOGGING_WARNING_CODE
        ));
        emitter.commit(payload());
        assert_eq!(recorder.events().len(), 3, "the warning is never repeated");
        assert_eq!(
            log.take_shutdown_warning(),
            None,
            "the visible session consumed it"
        );
    }

    #[test]
    fn a_child_emitter_logs_but_does_not_consume_the_process_warning() {
        let dir = tempfile::tempdir().expect("temp");
        let home = dir.path().join("home-is-a-file");
        std::fs::write(&home, "blocker").expect("blocker");
        let log = crate::logging::LocalLog::at(&home);
        assert!(!log.initialize());
        let handle = log.session(crate::config::LogLevel::Info, false, Vec::new());
        let child_recorder = recorder();
        let child = Emitter::new(child_recorder.clone());
        child.attach_logging_with_warning(
            &handle,
            &servo_agent_sdk::SessionId::from("ses_child"),
            false,
        );
        child.commit(payload());
        assert_eq!(
            child_recorder.events().len(),
            1,
            "the child records no warning"
        );

        let visible_recorder = recorder();
        let visible = Emitter::new(visible_recorder.clone());
        visible.attach_logging(&handle, &servo_agent_sdk::SessionId::from("ses_visible"));
        visible.commit(payload());
        let events = visible_recorder.events();
        assert_eq!(events.len(), 2);
        assert!(matches!(
            &events[1].payload,
            EventPayload::Warning { code, .. } if code == LOGGING_WARNING_CODE
        ));
        assert_eq!(log.take_shutdown_warning(), None);
    }

    #[test]
    fn an_unclaimed_logging_failure_prints_once_at_shutdown() {
        let dir = tempfile::tempdir().expect("temp");
        let home = dir.path().join("home-is-a-file");
        std::fs::write(&home, "blocker").expect("blocker");
        let log = crate::logging::LocalLog::at(&home);
        assert!(!log.initialize());
        let handle = log.session(crate::config::LogLevel::Info, false, Vec::new());
        let recorder = recorder();
        let child = Emitter::new(recorder.clone());
        child.attach_logging_with_warning(
            &handle,
            &servo_agent_sdk::SessionId::from("ses_child"),
            false,
        );
        child.commit(payload());
        assert_eq!(
            log.take_shutdown_warning(),
            Some(crate::logging::LOGGING_WARNING_MESSAGE)
        );
        assert_eq!(log.take_shutdown_warning(), None);
    }

    #[test]
    fn hook_spans_write_their_boundaries_to_the_local_log() {
        let (dir, _log, handle) = temp_log(crate::config::LogLevel::Debug);
        let recorder = recorder();
        let emitter = Emitter::new(recorder);
        emitter.attach_logging(&handle, &servo_agent_sdk::SessionId::from("ses_1"));
        let span = emitter.start_hook_span(servo_agent_sdk::HookPoint::ToolBefore, "guard");
        span.finish("continue", false, Some("hidden"));
        let text = std::fs::read_to_string(dir.path().join("logs").join("servo.log")).expect("log");
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(
            text.contains(
                "DEBUG hook.started hook.point=\"tool_before\" plugin=\"guard\" session_id=\"ses_1\""
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "DEBUG hook.finished hook.point=\"tool_before\" plugin=\"guard\" outcome=\"continue\" session_id=\"ses_1\""
            ),
            "{text}"
        );
        assert!(!text.contains("hidden"), "{text}");
    }

    /// Both the emitter and the fanout describe themselves without exposing what
    /// they are writing to, and name the numbers a stuck session would show.
    #[test]
    fn an_emitter_and_a_fanout_describe_themselves() {
        let fanout = fanout(4);
        let emitter = emitter_over(&fanout);
        emitter.commit(payload());

        let printed = format!("{emitter:?}");
        assert!(
            printed.starts_with("Emitter { next_seq: 2, .. }"),
            "{printed}"
        );
        let printed = format!("{fanout:?}");
        assert!(
            printed.starts_with("Fanout { watchers: 0, .. }"),
            "{printed}"
        );
    }
}
