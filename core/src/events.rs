//! Where events go, and how the core numbers and times them.
//!
//! `servo-protocol` defines the events but deliberately owns no clock and no
//! counter, so the core stamps them here: `seq` starts at 1 and is gap-free over
//! the committed events only, and a transient delta carries neither.

use std::fmt;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use servo_protocol::{Event, EventPayload};

use crate::clock::utc_now;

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
    sink: Arc<dyn EventSink>,
    next_seq: AtomicU64,
    clock: Arc<dyn Fn() -> String + Send + Sync>,
    /// Held for the whole of a [`Emitter::commit`]: the failure check, the
    /// numbering, the sink write and the latch.
    ///
    /// It is deliberately not the `failed` lock, which the sink is allowed to
    /// take (via [`Emitter::failure`]) while it is being written to.
    commit_gate: Mutex<()>,
    failed: Mutex<Option<SinkError>>,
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
                sink,
                next_seq: AtomicU64::new(1),
                clock: Arc::new(clock),
                commit_gate: Mutex::new(()),
                failed: Mutex::new(None),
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

    /// Stamp a payload committed to the log and pass it on.
    ///
    /// A sink failure does not surface here: every caller of `commit` is in the
    /// middle of the record it is writing, and the loop asks
    /// [`Emitter::failure`] before it does the next piece of work. Once a write
    /// has failed, no later one is attempted. A `turn.finished` that landed
    /// after a lost `tool.finished` would make the log look complete, and
    /// recovery would never synthesize the result it is missing.
    pub fn commit(&self, payload: EventPayload) {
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
            return;
        }
        // Only the gate holder numbers, so the mutex's release/acquire edge is
        // what orders commits; the counter is atomic only so `next_seq` and
        // `adopt_seq` can stay lock-free.
        let seq = self.inner.next_seq.fetch_add(1, Ordering::Relaxed);
        if let Err(error) =
            self.inner
                .sink
                .write(Event::committed(seq, (self.inner.clock)(), payload))
        {
            self.latch(SinkError::from(error));
        }
    }

    /// Pass on an event that is broadcast only, and never numbered.
    ///
    /// Best-effort by definition: a transient event is for a frontend that is
    /// watching live, and it is not part of the record, so losing one is not a
    /// reason to stop the session.
    pub fn transient(&self, payload: EventPayload) {
        let _ = self.inner.sink.write(Event::transient(payload));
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

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::thread;

    use servo_protocol::TurnReason;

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

    #[test]
    fn a_turn_reason_survives_the_round_trip_through_a_sink() {
        let recorder = recorder();
        let emitter = Emitter::new(recorder.clone());
        emitter.commit(EventPayload::TurnFinished {
            turn_id: servo_protocol::TurnId::new("turn_1"),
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
}
