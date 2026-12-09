//! Where events go, and how the core numbers and times them.
//!
//! `servo-protocol` defines the events but deliberately owns no clock and no
//! counter, so the core stamps them here: `seq` starts at 1 and is gap-free over
//! the committed events only, and a transient delta carries neither.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use servo_protocol::{Event, EventPayload};

use crate::clock::utc_now;

/// The one exit for every event a session emits.
///
/// A running process broadcasts each event to the frontend and appends the
/// committed ones to `events.jsonl`; a test records them. Both see the same
/// stream in the same order, which is what lets the live path and the fold agree.
pub trait EventSink: Send + Sync {
    /// Take ownership of one stamped event. Must not block: it runs on the loop.
    fn write(&self, event: Event);
}

/// A sink that throws events away, for a caller that only wants the result.
#[derive(Clone, Copy, Debug, Default)]
pub struct DiscardEvents;

impl EventSink for DiscardEvents {
    fn write(&self, _event: Event) {}
}

/// Stamps events and hands them to a sink.
///
/// The counter is atomic, so a shared `&Emitter` is enough: the loop's retry
/// callback and its request path can both emit while one borrows the other, and
/// the turn's future stays `Send` for a caller that spawns it.
pub struct Emitter {
    sink: Arc<dyn EventSink>,
    next_seq: AtomicU64,
    clock: Arc<dyn Fn() -> String + Send + Sync>,
}

impl fmt::Debug for Emitter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Emitter")
            .field("next_seq", &self.next_seq.load(Ordering::Relaxed))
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
            sink,
            next_seq: AtomicU64::new(1),
            clock: Arc::new(clock),
        }
    }

    /// Continue numbering from a resumed log, which already used `events`.
    pub fn resume_from(sink: Arc<dyn EventSink>, events: u64) -> Self {
        let emitter = Self::new(sink);
        emitter.next_seq.store(events + 1, Ordering::Relaxed);
        emitter
    }

    /// Stamp a payload committed to the log and pass it on.
    pub fn commit(&self, payload: EventPayload) {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        self.sink
            .write(Event::committed(seq, (self.clock)(), payload));
    }

    /// Pass on an event that is broadcast only, and never numbered.
    pub fn transient(&self, payload: EventPayload) {
        self.sink.write(Event::transient(payload));
    }

    /// The number the next committed event will carry.
    #[must_use]
    pub fn next_seq(&self) -> u64 {
        self.next_seq.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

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
        fn write(&self, event: Event) {
            self.events
                .lock()
                .expect("no test poisons the lock")
                .push(event);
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
