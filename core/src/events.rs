//! Where events go, and how the core numbers and times them.
//!
//! `servo-protocol` defines the events but deliberately owns no clock and no
//! counter, so the core stamps them here: `seq` starts at 1 and is gap-free over
//! the committed events only, and a transient delta carries neither.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use servo_protocol::{Event, EventPayload};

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

/// RFC 3339 UTC with millisecond precision, the only timestamp shape the log
/// stores. A time before 1970 is reported as 1970, which cannot happen from the
/// wall clock and keeps the formatter total.
#[must_use]
pub fn rfc3339_millis(time: SystemTime) -> String {
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since_epoch.as_secs();
    let millis = since_epoch.subsec_millis();
    let (year, month, day) = civil_from_days((secs / 86_400) as i64);
    let second_of_day = secs % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        second_of_day / 3_600,
        (second_of_day % 3_600) / 60,
        second_of_day % 60
    )
}

fn utc_now() -> String {
    rfc3339_millis(SystemTime::now())
}

/// Days since the unix epoch to a proleptic Gregorian date, by Howard Hinnant's
/// `civil_from_days`. It is the whole of the calendar arithmetic needed for
/// RFC 3339, which is cheaper than a dependency.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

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
    fn the_timestamp_shape_is_pinned() {
        let epoch = rfc3339_millis(UNIX_EPOCH);
        assert_eq!(epoch, "1970-01-01T00:00:00.000Z");
        let later = rfc3339_millis(UNIX_EPOCH + Duration::from_millis(1_771_000_000_123));
        assert_eq!(later, "2026-02-13T16:26:40.123Z");
    }

    #[test]
    fn leap_days_and_year_boundaries_land_on_the_right_date() {
        // 2024-02-29 and the last second of 2023 in UTC.
        let leap = UNIX_EPOCH + Duration::from_secs(1_709_164_800);
        assert_eq!(rfc3339_millis(leap), "2024-02-29T00:00:00.000Z");
        let boundary = UNIX_EPOCH + Duration::from_secs(1_704_067_199);
        assert_eq!(rfc3339_millis(boundary), "2023-12-31T23:59:59.000Z");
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
