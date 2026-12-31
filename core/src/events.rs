//! Where events go, and how the core numbers and times them.
//!
//! `servo-agent-sdk` defines the events but deliberately owns no clock and no
//! counter, so the core stamps them here: `seq` starts at 1 and is gap-free over
//! the committed events only, and a transient delta carries neither.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use futures::StreamExt;
use futures::stream;
use servo_agent_sdk::{
    ApprovalId, CommittedPayload, Error, Event, EventPayload, QueuedInput, SessionId,
    SessionSnapshot, TranscriptEntry, TransientPayload, UnsentInput,
};
use servo_agent_sdk::{EventStream, HistoryPage, Moment, StreamItem, WatchFrom, Watched};
use tokio::sync::{broadcast, watch};

mod history;
mod live;
mod viewing;

use crate::attention::by_owner;
use crate::clock::utc_now;
use crate::fold::record_ref;
use crate::logging::{LOGGING_WARNING_CODE, LocalLogHandle};
use crate::metering::{Gauge, Outstanding};
use crate::store::StoreError;
use crate::telemetry::{SessionTrace, TELEMETRY_WARNING_CODE, Telemetry};
use crate::title::retitle;
use crate::warn_once::WarnOnce;
use history::{History, Recorded, Span, Starts, fitting};

pub(crate) use history::LogSpan;
pub use servo_agent_sdk::{DiscardEvents, EventSink};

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
    /// What `failed` was when the sink was let go of.
    closed: OnceLock<Option<SinkError>>,
    trace: Mutex<Option<TraceAttachment>>,
    logging: Mutex<Option<LogAttachment>>,
    /// The history of what has been committed. Kept here because every writer
    /// of the session's record goes through this emitter, and not every sink
    /// keeps what it was given.
    history: Mutex<SessionSnapshot>,
    /// Told each committed payload after it is written, in the order of the log.
    follower: Mutex<Option<Follower>>,
    /// The requests that are out, and how large the last ones were. Kept here because
    /// whoever sends one records what it used through this emitter.
    outstanding: Outstanding,
    gauge: Mutex<Gauge>,
}

/// Hears what a session commits. It runs while the commit is held, so it may not
/// commit anything itself.
pub(crate) type Follower = Arc<dyn Fn(&EventPayload) + Send + Sync>;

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
                closed: OnceLock::new(),
                trace: Mutex::new(None),
                logging: Mutex::new(None),
                history: Mutex::new(SessionSnapshot::default()),
                follower: Mutex::new(None),
                outstanding: Outstanding::default(),
                gauge: Mutex::default(),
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

    /// Tell `follower` everything that is committed from now on, in place of any
    /// other.
    pub(crate) fn follow(&self, follower: Follower) {
        *self
            .inner
            .follower
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(follower);
    }

    /// Take up the history of a resumed log, ahead of anything committed here.
    pub(crate) fn adopt_history(&self, events: &[Event]) {
        let mut earlier = SessionSnapshot::default();
        let mut gauge = self.gauge();
        for event in events {
            crate::fold::record_ref(&mut earlier, &event.payload);
            gauge.note(&event.payload);
        }
        drop(gauge);
        let mut history = self.history_guard();
        earlier.turns.append(&mut history.turns);
        earlier.warnings.append(&mut history.warnings);
        earlier.model_errors.append(&mut history.model_errors);
        earlier.retries.append(&mut history.retries);
        earlier.reaped.append(&mut history.reaped);
        earlier.edits.append(&mut history.edits);
        earlier.approvals.append(&mut history.approvals);
        earlier.questions.append(&mut history.questions);
        *history = earlier;
    }

    /// The turns, warnings, model errors, retries, reaped commands, and context
    /// edits committed so far, in a snapshot that says nothing else.
    pub(crate) fn history(&self) -> SessionSnapshot {
        self.history_guard().clone()
    }

    /// The context edits committed so far.
    pub(crate) fn edits(&self) -> Vec<servo_agent_sdk::ContextEdit> {
        self.history_guard().edits.clone()
    }

    /// How many context edits were committed so far.
    pub(crate) fn edit_count(&self) -> usize {
        self.history_guard().edits.len()
    }

    /// How the newest turn ended, if there is one and it has.
    pub(crate) fn newest_turn(&self) -> Option<servo_agent_sdk::TurnReason> {
        self.history_guard().turns.last()?.reason
    }

    pub(crate) fn outstanding(&self) -> &Outstanding {
        &self.inner.outstanding
    }

    pub(crate) fn gauge(&self) -> std::sync::MutexGuard<'_, Gauge> {
        self.inner
            .gauge
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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
    pub fn commit(&self, payload: CommittedPayload) {
        self.commit_numbered(payload);
    }

    /// [`commit`](Self::commit), saying the `seq` the record has in the log. `None` when it
    /// could not be written.
    pub(crate) fn commit_numbered(&self, payload: CommittedPayload) -> Option<u64> {
        let seq = self.commit_durable(payload)?;
        self.deliver_telemetry_warning();
        self.deliver_logging_warning();
        Some(seq)
    }

    fn commit_durable(&self, payload: CommittedPayload) -> Option<u64> {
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
        self.write_committed(payload)
    }

    /// Number and write one event. The caller holds the commit gate.
    fn write_committed(&self, payload: CommittedPayload) -> Option<u64> {
        if self.failure().is_some() {
            return None;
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
        let follower = self
            .inner
            .follower
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        // One conversion serves both the observers and the history, and only
        // events that need either pay for it.
        let observed = (attachment.is_some()
            || logging.is_some()
            || follower.is_some()
            || Gauge::reads(&payload)
            || is_history_committed(&payload))
        .then(|| EventPayload::from(payload.clone()));
        let written = sink.map_or_else(
            || Err(io::Error::other("the session has ended")),
            |sink| sink.write(Event::committed(seq, (self.inner.clock)(), payload)),
        );
        if let Err(error) = written {
            self.latch(SinkError::from(error));
            return None;
        }
        if let Some(payload) = observed {
            if let Some(follower) = follower {
                follower(&payload);
            }
            self.gauge().note(&payload);
            record_ref(&mut self.history_guard(), &payload);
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
        Some(seq)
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
        let payload = CommittedPayload::Warning {
            code: LOGGING_WARNING_CODE.to_owned(),
            message: crate::logging::LOGGING_WARNING_MESSAGE.to_owned(),
            hint: Some(
                "check that the session directory is writable and has free space, then restart servo"
                    .to_owned(),
            ),
        };
        self.tell_once(attachment.log.warning(), &attachment.session, payload);
    }

    /// Commit `payload`, which tells `warning`, unless another session does or did.
    fn tell_once(&self, warning: &WarnOnce, session: &SessionId, payload: CommittedPayload) {
        if warning.claim(session) {
            warning.settle(session, self.commit_durable(payload).is_some());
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
        let payload = CommittedPayload::Warning {
            code: TELEMETRY_WARNING_CODE.to_owned(),
            message: crate::telemetry::TELEMETRY_WARNING_MESSAGE.to_owned(),
            hint: Some(
                "check the otlp endpoint configuration and that the collector is reachable"
                    .to_owned(),
            ),
        };
        self.tell_once(attachment.telemetry.warning(), &attachment.session, payload);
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
    pub fn transient(&self, payload: TransientPayload) {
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
        self.release_after(None);
    }

    /// The same, with `last` committed first. Nothing is committed after it, because
    /// the gate is held until the sink is gone.
    pub(crate) fn release_after(&self, last: Option<CommittedPayload>) {
        self.release_after_with(last, || {});
    }

    /// [`release_after`](Self::release_after), with `after` run once the last record
    /// is written and synced, while the sink still holds what keeps anyone else out.
    pub(crate) fn release_after_with(&self, last: Option<CommittedPayload>, after: impl FnOnce()) {
        let _gate = self
            .inner
            .commit_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(last) = last {
            self.write_committed(last);
        }
        let sink = self
            .inner
            .sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(sink) = &sink
            && let Err(error) = sink.sync()
        {
            self.latch(SinkError::from(error));
        }
        let _ = self.inner.closed.set(self.failure());
        after();
        drop(sink);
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

    /// The first event that the log lost while it was open.
    ///
    /// [`failure`](Self::failure) also names a write that came after the
    /// [`release`](Self::release), for whoever tried it. The log is whole all the same.
    pub(crate) fn log_failure(&self) -> Option<SinkError> {
        let closed = self.inner.closed.get().cloned();
        closed.unwrap_or_else(|| self.failure())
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
        span.finish_hook(outcome, failed, reason, self.content);
    }
}

/// Now on the wall clock, which is how a stream item says when it was queued: a
/// reader in another process can compare it with its own. It never goes back in this
/// process, whatever the clock does, so that items can be told apart by it too.
pub(crate) fn unix_us() -> u64 {
    static LATEST: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| u64::try_from(since.as_micros()).unwrap_or(u64::MAX))
        .unwrap_or_default();
    no_earlier(&LATEST, now)
}

/// `now`, or the latest there has been if that is later.
fn no_earlier(latest: &AtomicU64, now: u64) -> u64 {
    latest.fetch_max(now, Ordering::Relaxed).max(now)
}

fn is_logging_warning(payload: &EventPayload) -> bool {
    matches!(
        payload,
        EventPayload::Warning { code, .. } if code == LOGGING_WARNING_CODE
    )
}

/// Whether [`record_ref`] would add a committed payload to the history, without converting it
/// first. A test holds the two to each other for every kind of event.
pub(crate) fn is_history_committed(payload: &CommittedPayload) -> bool {
    matches!(
        payload,
        CommittedPayload::TurnStarted { .. }
            | CommittedPayload::TurnFinished { .. }
            | CommittedPayload::CommandReaped { .. }
            | CommittedPayload::Warning { .. }
            | CommittedPayload::ModelError { .. }
            | CommittedPayload::ModelRetry { .. }
            | CommittedPayload::ContextEdit { .. }
            | CommittedPayload::ApprovalRequested { .. }
            | CommittedPayload::ApprovalResolved { .. }
            | CommittedPayload::QuestionRequested { .. }
            | CommittedPayload::QuestionResolved { .. }
    )
}

/// The most the events of a page hold, as JSON, unless one turn alone is longer. A page
/// is one message to a surface in another process, which takes no more than so much.
const PAGE_BYTES: usize = 8 * 1024 * 1024;

/// How many events a subscriber may fall behind before it is told it lagged.
///
/// Big enough for a burst of streamed deltas between two redraws of a surface,
/// small enough that a subscriber nobody reads cannot grow the process without
/// bound.
pub const FANOUT_CAPACITY: usize = 1024;

/// How many events a fanout for a session in another process holds at least, once it was
/// given more.
const JOINED_EVENTS: usize = 2048;

/// A sink that records a session's events and hands them to every watcher.
///
/// It writes to the sink that owns durability first, so an event a watcher sees
/// is one the log has, and an event whose write failed is neither recorded nor
/// broadcast. What it hands the event to next is the frontend, and that is last:
/// a frontend that refuses the event can cost the session its drawing, not the
/// record of it, and it is already kept here by then. The newest committed events
/// are also kept here: a surface that opens a resumed session has no watcher of its
/// own yet, and its first page is answered from them. Older ones are read back from
/// the log when something asks for them (see [`Fanout::set_log`]).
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
    /// Where the log this fanout records for is kept, once the session that owns it
    /// says. A fanout over no file, which is every one a test builds, has none.
    log: OnceLock<PathBuf>,
}

/// What a watcher receives: the event, the slot it was broadcast in so a reader
/// that lagged can say exactly which slots it missed, and when it was handed
/// over, which is where a surface's arrival-to-render measurement starts.
#[derive(Clone)]
struct Live {
    at: u64,
    queued_at_unix_us: u64,
    event: Arc<Event>,
}

struct Record {
    /// How many events have been broadcast through `live`.
    sent: u64,
    committed: History,
    /// When each approval was asked for, in milliseconds since the Unix epoch. The
    /// transcript is folded from payloads, and only the events say when.
    asked_at: HashMap<ApprovalId, Option<u64>>,
    /// The transcript the committed events fold to, kept up to date as they
    /// land so a snapshot does not refold the log on every call.
    transcript: servo_agent_sdk::Transcript,
    /// What is under way and not in `committed` yet, for a watcher that joins late.
    live: live::Live,
    /// The slot the list of waiting messages was last broadcast in.
    queue_told: u64,
    /// What last wanted the owner's attention, and the slot it was broadcast in.
    attention_told: Option<(u64, Arc<Event>)>,
    title: Title,
    /// Whether the owner did any of it.
    used: bool,
}

/// What a listing calls the session, kept as its events land.
#[derive(Default)]
struct Title {
    text: Option<String>,
    named: bool,
}

impl Title {
    fn apply(&mut self, payload: &EventPayload) {
        retitle(&mut self.text, &mut self.named, payload);
    }

    fn of<'a>(events: impl IntoIterator<Item = &'a Event>) -> Self {
        let mut title = Self::default();
        for event in events {
            title.apply(&event.payload);
        }
        title
    }
}

impl Record {
    /// Where a page of about `limit` events that ends at index `end` starts.
    fn page_start(&self, end: usize, limit: usize) -> usize {
        page_start(|at| self.committed.starts(at), end, limit)
    }

    /// Remember when an approval was asked for.
    fn note_asked(&mut self, event: &Event) {
        if let EventPayload::ApprovalRequested { approval_id, .. } = &event.payload {
            let stamp = event.stamp.as_ref();
            let at = stamp.and_then(|at| crate::clock::millis_of(&at.ts));
            self.asked_at.insert(approval_id.clone(), at);
        }
    }
}

/// Where a page of about `limit` events that ends at index `end` starts, `at` saying
/// whether one can start at an index.
///
/// A page is folded on its own, so it may not start inside a call. It starts at a turn or a
/// person's command where one is near enough, and otherwise, in a turn longer than a page,
/// at one of its requests: by then every call before it has its result.
fn page_start(at: impl Fn(usize) -> Starts, end: usize, limit: usize) -> usize {
    let target = end.saturating_sub(limit.max(1));
    let far = target.saturating_sub(limit);
    let nearest = |from: usize, starts: fn(Starts) -> bool| {
        (from..=target).rev().find(|index| starts(at(*index)))
    };
    if target == 0 {
        return 0;
    }
    nearest(far, |starts| starts == Starts::Work)
        .or_else(|| nearest(0, |starts| starts != Starts::Nothing))
        .unwrap_or(0)
}

/// The page of about `limit` events of the log at `path`, or fewer that are long: the newest,
/// or those around the one numbered `around`. It starts where a page may, so what is there can
/// be folded on its own.
///
/// Only the events of the page are held, however long the log is.
pub(crate) fn stored_page(
    path: &Path,
    around: Option<u64>,
    limit: usize,
) -> Result<HistoryPage, StoreError> {
    let log = History::of_log(path)?;
    let (through, before, after) = match around {
        Some(seq) => (log.up_to(seq), limit / 2, limit / 2),
        None => (log.len(), limit, 0),
    };
    let start = page_start(|at| log.starts(at), through, before);
    let start = log.fits_from(start, through);
    // What comes after it is counted by itself.
    let from = if around.is_some() { through } else { log.len() };
    let mut size = 0;
    let more = (from..log.len()).take(after).take_while(|at| {
        size += log.old_size(*at);
        size <= PAGE_BYTES
    });
    let end = from + more.count();
    let events = log
        .stored_span(start, end, path)
        .map_err(|error| StoreError::io(path, error))?;
    Ok(HistoryPage::new(events, start > 0))
}

/// Whether this event opens a turn or a person's command, so nothing before it is
/// still open. A turn's message is recorded just ahead of its `turn.started`.
fn opens_work(payload: &EventPayload) -> bool {
    matches!(
        payload,
        EventPayload::UserMessage { steered: false, .. }
            | EventPayload::OutsideMessage { steered: false, .. }
            | EventPayload::DeveloperMessage { .. }
            | EventPayload::ShellStarted { .. }
    )
}

/// Whether this is the first request of a round.
fn asks_anew(payload: &EventPayload) -> bool {
    matches!(payload, EventPayload::ModelRequest { attempt: 1, .. })
}

/// A page of the newest of `events` that fit in one, with `more` before them or not.
/// Made after the lock on the record is let go, since it copies them.
fn page_of(events: &[Arc<Event>], more: bool) -> HistoryPage {
    let sizes = events.iter().enumerate().rev();
    let sizes = sizes.map(|(at, event)| (at, written(event), Starts::of(&event.payload)));
    let start = fitting(sizes).unwrap_or(0);
    HistoryPage::new(
        events[start..]
            .iter()
            .map(|event| (**event).clone())
            .collect(),
        more || start > 0,
    )
}

/// How many bytes `event` is as JSON.
fn written(event: &Event) -> usize {
    /// Counts what is written to it.
    struct Count(usize);

    impl io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut count = Count(0);
    // What cannot be written is not sent either.
    let _ = serde_json::to_writer(&mut count, event);
    count.0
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
        let transcript = servo_agent_sdk::Transcript::from_events_ref(&history);
        let title = Title::of(&history);
        let used = history.iter().any(|event| by_owner(&event.payload));
        let mut record = Record {
            sent: 0,
            committed: History::default(),
            asked_at: HashMap::new(),
            transcript,
            live: live::Live::default(),
            queue_told: 0,
            attention_told: None,
            title,
            used,
        };
        history.iter().for_each(|event| record.note_asked(event));
        record.committed = History::stored(history);
        Arc::new(Self {
            inner: Mutex::new(Some(inner)),
            forward: Mutex::new(Some(forward)),
            live,
            ended,
            record: Mutex::new(record),
            log: OnceLock::new(),
        })
    }

    /// A fanout that goes on from `moment`, which another process gave of its session.
    ///
    /// Its log is that process's, so this one writes nowhere: whoever hears what the other
    /// says writes it here, for the watchers there are in this process.
    #[must_use]
    pub(crate) fn joined(moment: Moment) -> Arc<Self> {
        let fanout = Self::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            FANOUT_CAPACITY,
            moment.page.events,
        );
        {
            let mut record = fanout.record.lock().unwrap_or_else(PoisonError::into_inner);
            let queue = Event::transient(TransientPayload::QueueChanged {
                queue: moment.queue,
                unsent: moment.unsent,
            });
            for event in moment.waiting.into_iter().chain(moment.live).chain([queue]) {
                record.live.apply(&Arc::new(event));
            }
        }
        fanout
    }

    /// Hold only the newest events once there are many, and give the `seq` of the first that
    /// is left when some went. Only for a fanout that is [`joined`](Self::joined), whose
    /// log another process has.
    pub(crate) fn let_go_of_old(&self) -> Option<u64> {
        let mut record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        let len = record.committed.len();
        if len < 2 * JOINED_EVENTS {
            return None;
        }
        // What is left is folded on its own, so it starts where a page may.
        let start = record.page_start(len, JOINED_EVENTS);
        let first = record.committed.forget(start)?;
        let held = record.committed.held();
        record.transcript = servo_agent_sdk::Transcript::from_events_ref(held);
        Some(first)
    }

    /// Say that `dropped` events were lost on their way here. A watcher is told with the
    /// next one.
    pub(crate) fn lost(&self, dropped: u64) {
        let mut record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        record.sent += dropped;
    }

    /// Put a stored session's history ahead of whatever was committed here since
    /// it was built. Only the newest are held when the log has been [set](Fanout::set_log).
    pub fn restore_history(&self, history: Vec<Event>) {
        self.restore_history_of(history, &[]);
    }

    /// The same for a session that holds `entries`, which are not held a second time.
    pub fn restore_history_of(&self, history: Vec<Event>, entries: &[Arc<TranscriptEntry>]) {
        let mut transcript = servo_agent_sdk::Transcript::new();
        // Not only at the end: by then it would have been in memory twice.
        for some in history.chunks(256) {
            for event in some {
                transcript.apply(&event.payload);
            }
            transcript.share(entries);
        }
        transcript.finish();
        let mut title = Title::of(&history);
        let mut record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        for event in record.committed.held() {
            transcript.apply(&event.payload);
            title.apply(&event.payload);
        }
        record.transcript = transcript;
        record.title = title;
        record.used |= history.iter().any(|event| by_owner(&event.payload));
        history.iter().for_each(|event| record.note_asked(event));
        record.committed.restore(history, self.log());
    }

    /// The snapshot the committed events fold to, without refolding them.
    #[must_use]
    pub fn snapshot(&self) -> SessionSnapshot {
        let record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        let mut snapshot = record.transcript.snapshot();
        for approval in &mut snapshot.approvals {
            let asked = record.asked_at.get(&approval.approval_id);
            approval.at_unix_ms = asked.copied().flatten();
        }
        snapshot
    }

    /// Hold the conversation together with the session it is of, whose `entries` these are,
    /// where both say the same.
    pub(crate) fn share(&self, entries: &[Arc<TranscriptEntry>]) {
        let mut record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        record.transcript.share(entries);
    }

    /// What the session is doing now, in a few words, from the last thing it
    /// committed. `None` between turns.
    #[must_use]
    pub fn activity(&self) -> Option<String> {
        let record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        record
            .committed
            .newest()
            .find_map(|payload| match payload {
                EventPayload::TurnFinished { .. } => Some(None),
                EventPayload::ToolStarted {
                    command,
                    description,
                    ..
                } => Some(Some(if description.trim().is_empty() {
                    command.lines().next().unwrap_or_default().to_owned()
                } else {
                    description.clone()
                })),
                EventPayload::ToolFinished { .. }
                | EventPayload::ModelRequest { .. }
                | EventPayload::TurnStarted { .. } => Some(Some("thinking".to_owned())),
                EventPayload::ModelRetry { .. } => Some(Some("retrying a request".to_owned())),
                _ => None,
            })
            .flatten()
    }

    /// What `read` makes of the newest committed event that it makes anything of, among
    /// those held in memory.
    pub(crate) fn newest<T>(&self, read: impl FnMut(&EventPayload) -> Option<T>) -> Option<T> {
        let record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        record.committed.newest().find_map(read)
    }

    /// The messages nobody has read: those that wait, and those that were not sent.
    pub(crate) fn queue(&self) -> (Vec<QueuedInput>, Vec<UnsentInput>) {
        let record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        record.live.queue()
    }

    /// Whether the session has let go of its log, which is the last thing it does.
    #[must_use]
    pub fn released(&self) -> bool {
        *self.ended.borrow()
    }

    /// How long the current turn has been running, when one is.
    #[must_use]
    pub fn turn_ms(&self) -> Option<u64> {
        let record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        record.live.turn_ms()
    }

    /// When the current turn started, in milliseconds since the Unix epoch.
    #[must_use]
    pub fn turn_started_at_ms(&self) -> Option<u64> {
        let record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        record.live.turn_started_at_ms()
    }

    /// What a listing calls the session, once something has given it a title.
    #[must_use]
    pub fn title(&self) -> Option<String> {
        let record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        record.title.text.clone()
    }

    /// Call the session `title` before its log says so.
    pub(crate) fn call(&self, title: &str) {
        let mut record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        record.title.apply(&EventPayload::SessionRenamed {
            title: title.to_owned(),
            generated: false,
        });
    }

    /// Whether the session has recorded something its owner did.
    pub(crate) fn used(&self) -> bool {
        self.record
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .used
    }

    /// Say where the log this fanout records for is kept, so a surface that shows
    /// the session as it is stored can read the lines behind the events. Said once:
    /// a later call is ignored, because the log does not move.
    ///
    /// The log must hold every event committed here, one to a line, once the write of it
    /// is done: old events are let go of, and read from there.
    pub fn set_log(&self, path: PathBuf) {
        let _ = self.log.set(path);
    }

    /// Where the log is kept, when the session said.
    #[must_use]
    pub fn log(&self) -> Option<&Path> {
        self.log.get().map(PathBuf::as_path)
    }

    /// The committed events, in the order the log has them. Reads the log of a long
    /// session.
    #[must_use]
    pub fn committed(&self) -> Vec<Event> {
        self.committed_since(None)
    }

    /// The committed events after `after`, which is what a replay owes a reader.
    #[must_use]
    pub fn committed_since(&self, after: Option<u64>) -> Vec<Event> {
        let span = {
            let record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
            self.span_since(&record, after.unwrap_or(0))
        };
        span.into_events()
    }

    fn span_since(&self, record: &Record, after: u64) -> Span {
        let committed = &record.committed;
        committed.span(committed.up_to(after), committed.len(), self.log())
    }

    /// The session at one moment, and its events from exactly there.
    pub fn watch(self: &Arc<Self>, from: WatchFrom) -> Result<Watched, Error> {
        let ended = self.ended.subscribe();
        let (page, moment, watching) = {
            // One hold for the page, what is under way, and the receiver, so no event
            // falls between what the watcher is told now and what it is told next.
            let record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
            let position = record.committed.position();
            let start = match from {
                WatchFrom::Newest(limit) => record.page_start(record.committed.len(), limit),
                WatchFrom::After(seq) if seq > position => {
                    return Err(Error::Invalid(format!(
                        "the session's last event is {position}, which is before {seq}"
                    )));
                }
                WatchFrom::After(seq) => record.committed.up_to(seq),
                _ => {
                    return Err(Error::Invalid(
                        "a session cannot be watched from there".to_owned(),
                    ));
                }
            };
            let (queue, unsent) = record.live.queue();
            let moment = Moment::new(HistoryPage::default(), position)
                .with_live(record.live.events())
                .with_waiting(record.live.waiting())
                .with_queue(queue)
                .with_unsent(unsent);
            let watching = Watching {
                fanout: Arc::clone(self),
                live: self.live.subscribe(),
                ended,
                watermark: Some(position),
                seen: record.sent,
                pending: VecDeque::new(),
            };
            let end = record.committed.len();
            let page = record.committed.page_span(start, end, self.log());
            (page, moment, watching)
        };
        let mut moment = moment;
        let (page, more) = page.read();
        moment.page = page_of(&page, more);
        Ok(Watched::new(
            moment,
            stream::unfold(watching, next_watched).fuse().boxed(),
        ))
    }

    /// The page of about `limit` committed events, or fewer that are long, that ends just
    /// before `before`.
    #[must_use]
    pub fn history(&self, before: u64, limit: usize) -> HistoryPage {
        let span = {
            let record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
            let end = record.committed.up_to(before.saturating_sub(1));
            let start = record.page_start(end, limit);
            record.committed.page_span(start, end, self.log())
        };
        let (events, more) = span.read();
        page_of(&events, more)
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
            let position = record.committed.position();
            let backlog = since.map(|after| self.span_since(&record, after));
            let watermark = since.map_or(position, |after| after.max(position));
            drop(record);
            (live, backlog, watermark, seen)
        };
        let backlog = backlog.unwrap_or_default().into_events();
        let replay = backlog.into_iter().map(|event| StreamItem::Event {
            event: Box::new(event),
            queued_at_unix_us: None,
        });
        let watching = Watching {
            fanout: Arc::clone(self),
            live,
            ended,
            watermark: Some(watermark),
            seen,
            pending: VecDeque::new(),
        };
        stream::iter(replay)
            .chain(stream::unfold(watching, next_watched))
            // An unfold panics when it is read after its end.
            .fuse()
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
        if event.seq().is_some() || inner.wants_transient() {
            inner.write(event.clone())?;
        }
        // The slot is assigned, the event recorded, and the broadcast made under
        // one hold, so a subscriber that starts in between is on one side of it
        // rather than holding a watermark for a slot it will never be given.
        let shared = Arc::new(event);
        let mut record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        record.sent += 1;
        let at = record.sent;
        record.live.apply(&shared);
        match &shared.payload {
            EventPayload::Transient(TransientPayload::QueueChanged { .. }) => {
                record.queue_told = at;
            }
            EventPayload::Transient(TransientPayload::Attention { .. }) => {
                record.attention_told = Some((at, Arc::clone(&shared)));
            }
            _ => {}
        }
        if shared.seq().is_some() {
            record.transcript.apply(&shared.payload);
            record.title.apply(&shared.payload);
            record.used |= by_owner(&shared.payload);
            record.note_asked(&shared);
            let recorded = Recorded {
                at,
                event: Arc::clone(&shared),
            };
            record.committed.push(recorded, self.log());
        }
        let queued_at_unix_us = unix_us();
        let _ = self.live.send(Live {
            at,
            queued_at_unix_us,
            event: Arc::clone(&shared),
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
                Some(forward) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    forward.write(Arc::try_unwrap(shared).unwrap_or_else(|event| (*event).clone()))
                }))
                .err(),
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
        let (replayed, again) = {
            let record = self
                .fanout
                .record
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            // Broadcast only, but not a piece of anything later: a reader that missed
            // the last list would go on showing the one before it, and one that missed
            // the last call for the owner would never pass it on.
            let lost = |at: u64| first < at && at <= last;
            let queue = lost(record.queue_told).then(|| {
                let (queue, unsent) = record.live.queue();
                Event::transient(TransientPayload::QueueChanged { queue, unsent })
            });
            let attention = record.attention_told.as_ref();
            let attention = attention.filter(|(at, _)| lost(*at));
            let attention = attention.map(|(_, event)| Event::clone(event));
            let again: Vec<Event> = queue.into_iter().chain(attention).collect();
            // The slots only go up as events arrive, so the two ends are found by search.
            let committed = &record.committed;
            let (from, to) = (committed.up_to_slot(first), committed.up_to_slot(last));
            (committed.span(from, to, self.fanout.log()), again)
        };
        let replayed = replayed.into_events();
        let count = u64::try_from(replayed.len() + again.len()).unwrap_or(u64::MAX);
        for event in replayed {
            if let Some(seq) = event.seq() {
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
                queued_at_unix_us: None,
            });
        }
        if dropped > count {
            self.pending.push_back(StreamItem::Lagged {
                dropped: dropped - count,
            });
        }
        for event in again {
            self.pending.push_back(StreamItem::Event {
                event: Box::new(event),
                queued_at_unix_us: None,
            });
        }
    }

    /// Owe the reader the next event, unless the replay already gave it.
    fn take(&mut self, live: Live) {
        // The slots between it and the last one hold what never reached the fanout.
        let skipped = live.at.saturating_sub(self.seen + 1);
        if skipped > 0 {
            self.lag(skipped);
        }
        self.seen = live.at;
        if let Some(seq) = live.event.seq() {
            if self.watermark.is_some_and(|seen| seq <= seen) {
                return;
            }
            self.watermark = Some(seq);
        }
        self.pending.push_back(StreamItem::Event {
            event: Box::new((*live.event).clone()),
            queued_at_unix_us: Some(live.queued_at_unix_us),
        });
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
                Ok(live) => self.take(live),
                // Ending the stream is not a reason to skip what the buffer
                // dropped before it ended: the log still has the committed ones.
                Err(broadcast::error::TryRecvError::Lagged(dropped)) => self.lag(dropped),
                Err(_) => break,
            }
        }
        let missed = self.fanout.committed_since(self.watermark);
        for event in missed {
            if let Some(seq) = event.seq() {
                self.watermark = Some(self.watermark.map_or(seq, |at| at.max(seq)));
            }
            self.pending.push_back(StreamItem::Event {
                event: Box::new(event),
                queued_at_unix_us: None,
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
            Ok(live) => watching.take(live),
            Err(broadcast::error::RecvError::Lagged(dropped)) => watching.lag(dropped),
            Err(broadcast::error::RecvError::Closed) => return watching.close_out(),
        }
    }
}

#[cfg(test)]
mod tests;
