use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::Duration;

use servo_agent_plugin_sdk::{
    ChildKind, ChildSpawnSpec, CommittedPayload, TransientPayload, TurnReason,
};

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

fn payload() -> CommittedPayload {
    CommittedPayload::Warning {
        code: "test".into(),
        message: "a warning".into(),
        hint: Some("try again".into()),
    }
}

fn transient_payload() -> TransientPayload {
    TransientPayload::ToolOutput {
        call_id: "call_test".into(),
        data: "a chunk".into(),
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
            .write(Event::transient(transient_payload()))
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
        .filter_map(|event| event.seq())
        .collect();
    assert_eq!(seqs, [1, 2, 3]);
    assert_eq!(emitter.next_seq(), 4);
}

#[test]
fn a_transient_event_has_no_sequence_and_no_time() {
    let recorder = recorder();
    let emitter = Emitter::with_clock(recorder.clone(), || "unused".into());
    emitter.transient(transient_payload());
    let event = recorder.events().remove(0);
    assert!(!event.is_committed());
    assert_eq!(event.seq(), None);
    assert_eq!(event.ts(), None);
}

#[test]
fn numbering_can_continue_a_resumed_log() {
    let recorder = recorder();
    let emitter = Emitter::resume_from(recorder.clone(), 41);
    emitter.commit(payload());
    assert_eq!(recorder.events()[0].seq(), Some(42));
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
        .write(Event::transient(transient_payload()))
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
    assert_eq!(kept[0].seq(), Some(1));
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

/// Whoever takes what is there already does not learn that nothing more comes.
#[tokio::test]
async fn a_stream_that_has_ended_can_be_read_again() {
    let fanout = Fanout::new(recorder(), recorder(), 8, Vec::new());
    let watched = fanout.watch(WatchFrom::Newest(8)).expect("it is watched");
    fanout.release();
    for mut stream in [
        fanout.subscribe(None),
        fanout.subscribe(Some(0)),
        watched.events,
    ] {
        for _ in 0..3 {
            assert!(stream.next().await.is_none());
        }
    }
}

#[test]
fn the_discarding_sink_keeps_nothing() {
    let emitter = Emitter::new(Arc::new(DiscardEvents));
    emitter.commit(payload());
    emitter.transient(transient_payload());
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
    emitter.transient(transient_payload());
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
        .map(|event| event.seq().expect("a committed event is numbered"))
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
            .filter_map(|event| event.seq())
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
            .filter_map(|event| event.seq())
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
    assert!(emitter.log_failure().is_none(), "the log lost nothing");
}

struct SyncFails(Mutex<usize>);

impl EventSink for SyncFails {
    fn write(&self, _event: Event) -> io::Result<()> {
        Ok(())
    }

    fn sync(&self) -> io::Result<()> {
        *self.0.lock().expect("no test poisons the lock") += 1;
        Err(io::Error::other("flush failed"))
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
    let lost = emitter.log_failure().expect("the log is short");
    assert_eq!(lost.to_string(), failure.to_string());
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
        StreamItem::Event { event, .. } => event.seq().expect("a committed event"),
        StreamItem::Lagged { dropped } => panic!("a gap reported before the replay: {dropped}"),
        _ => panic!("unexpected stream item"),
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
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("a clock past the epoch")
            .as_micros()
    };
    let before = now();
    emitter.transient(transient_payload());
    let item = tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
        .await
        .expect("the event is waiting")
        .expect("a stream with more to say");
    match item {
        StreamItem::Event {
            queued_at_unix_us, ..
        } => {
            let queued = queued_at_unix_us.expect("a live event says when it was handed over");
            assert!(
                (before..=now()).contains(&u128::from(queued)),
                "the moment is the one it was queued at"
            );
        }
        StreamItem::Lagged { dropped } => panic!("nothing was dropped: {dropped}"),
        _ => panic!("unexpected stream item"),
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
        StreamItem::Event {
            event,
            queued_at_unix_us,
        } => {
            assert_eq!(event.seq(), Some(1));
            assert!(
                queued_at_unix_us.is_none(),
                "a replay has no moment of its own"
            );
        }
        StreamItem::Lagged { dropped } => panic!("nothing was dropped: {dropped}"),
        _ => panic!("unexpected stream item"),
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
    emitter.transient(transient_payload());
    emitter.transient(transient_payload());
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
        _ => panic!("unexpected stream item"),
    }
    assert!(
        matches!(&seen[1], StreamItem::Event { event, .. } if event.seq() == Some(1)),
        "what the buffer kept arrives in the order it was written"
    );
    assert!(matches!(&seen[2], StreamItem::Event { event, .. } if event.seq() == Some(2)));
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
            StreamItem::Event { event, .. } => event.seq().expect("a committed event"),
            StreamItem::Lagged { dropped } => {
                panic!("a gap at or before the cursor: {dropped}")
            }
            _ => panic!("unexpected stream item"),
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
    emitter.transient(transient_payload());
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
            StreamItem::Event { event, .. } => event.seq(),
            StreamItem::Lagged { dropped } => panic!("nothing was lost: {dropped}"),
            _ => panic!("unexpected stream item"),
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
    emitter.transient(transient_payload());
    fanout.release();
    let mut seen = Vec::new();
    while let Some(item) = tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
        .await
        .expect("the stream ends rather than waiting")
    {
        seen.push(item);
    }
    assert!(
        matches!(&seen[0], StreamItem::Event { event, .. } if event.seq() == Some(1)),
        "the committed event written before the release is read"
    );
    assert!(
        matches!(&seen[1], StreamItem::Event { event, .. } if event.seq().is_none()),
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
    while let Some(item) = tokio::time::timeout(std::time::Duration::from_secs(5), events.next())
        .await
        .expect("the stream ends rather than waiting")
    {
        match item {
            StreamItem::Event { event, .. } => seqs.extend(event.seq()),
            StreamItem::Lagged { dropped } => panic!("nothing was lost: {dropped}"),
            _ => panic!("unexpected stream item"),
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

/// Whoever took what a stream had in hand cannot tell its end from a moment without news,
/// and reads on.
#[tokio::test]
async fn a_stream_that_is_over_stays_over() {
    let fanout = fanout(4);
    emitter_over(&fanout).commit(payload());
    let watched = fanout.watch(WatchFrom::Newest(1)).expect("it is live");
    let subscribed = fanout.subscribe(Some(0));
    fanout.release();
    for (mut events, had) in [(watched.events, 0), (subscribed, 1)] {
        assert_eq!(events.by_ref().count().await, had);
        assert!(events.next().await.is_none(), "it says so again");
    }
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
    emitter.commit(CommittedPayload::TurnFinished {
        turn_id: servo_agent_plugin_sdk::TurnId::new("turn_1"),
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
    let (dir, log, handle) = temp_log(crate::config::LogLevel::Info);
    let failed = Arc::new(Full(Mutex::new(0)));
    let emitter = Emitter::new(failed);
    emitter.attach_logging(&handle, &servo_agent_plugin_sdk::SessionId::from("ses_1"));
    emitter.commit(payload());
    assert!(!dir.path().join("logs").join("servo.log").exists());

    let recorder = recorder();
    let emitter = Emitter::with_clock(recorder.clone(), || "1970-01-01T00:00:00.000Z".into());
    emitter.attach_logging(&handle, &servo_agent_plugin_sdk::SessionId::from("ses_1"));
    emitter.commit(payload());
    log.flush();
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
    let session = servo_agent_plugin_sdk::SessionId::from("ses_visible");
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
        &servo_agent_plugin_sdk::SessionId::from("ses_child"),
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
    visible.attach_logging(
        &handle,
        &servo_agent_plugin_sdk::SessionId::from("ses_visible"),
    );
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
        &servo_agent_plugin_sdk::SessionId::from("ses_child"),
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
    let (dir, log, handle) = temp_log(crate::config::LogLevel::Debug);
    let recorder = recorder();
    let emitter = Emitter::new(recorder);
    emitter.attach_logging(&handle, &servo_agent_plugin_sdk::SessionId::from("ses_1"));
    let span = emitter.start_hook_span(servo_agent_plugin_sdk::HookPoint::ToolBefore, "guard");
    span.finish("continue", false, Some("hidden"));
    log.flush();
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

fn warned(seq: u64, message: &str) -> Event {
    Event::committed(
        seq,
        "2026-12-09T10:00:00.000Z",
        CommittedPayload::Warning {
            code: "test".into(),
            message: message.into(),
            hint: Some("try again".into()),
        },
    )
}

/// A resume commits its own records before the history it was built from is
/// handed over, and a reader still sees the history first.
#[test]
fn a_restored_history_goes_ahead_of_what_was_committed_since() {
    let history = vec![warned(1, "first"), warned(2, "second")];
    let given = Fanout::new(recorder(), recorder(), 8, history.clone());
    let restored = Fanout::new(recorder(), recorder(), 8, Vec::new());
    for fanout in [&given, &restored] {
        fanout.write(warned(3, "third")).expect("write");
    }

    restored.restore_history(history);

    assert_eq!(restored.committed(), given.committed());
    assert_eq!(restored.snapshot(), given.snapshot());
    assert_eq!(restored.committed_since(Some(2)), vec![warned(3, "third")]);
}

#[test]
fn restoring_no_history_changes_nothing() {
    let fanout = Fanout::new(recorder(), recorder(), 8, Vec::new());
    fanout.write(warned(1, "only")).expect("write");

    fanout.restore_history(Vec::new());

    assert_eq!(fanout.committed(), vec![warned(1, "only")]);
    assert_eq!(fanout.snapshot().warnings, ["only"]);
}

fn asked(text: &str) -> CommittedPayload {
    CommittedPayload::UserMessage {
        keyed: Vec::new(),
        typed: None,
        drafted: false,
        msg_id: "msg_1".into(),
        content: vec![servo_agent_plugin_sdk::ContentPart::Text {
            text: text.to_owned(),
        }],
        steered: false,
        queue_id: None,
    }
}

fn started(turn: u32) -> CommittedPayload {
    CommittedPayload::TurnStarted {
        turn_id: format!("turn_{turn}").into(),
    }
}

fn finished(turn: u32) -> CommittedPayload {
    CommittedPayload::TurnFinished {
        turn_id: format!("turn_{turn}").into(),
        reason: servo_agent_plugin_sdk::TurnReason::Completed,
        stopped_by: None,
    }
}

/// Commit `turns` turns of four events each: a message, a start, a warning, an end.
fn commit_turns(emitter: &Emitter, turns: std::ops::RangeInclusive<u32>) {
    for turn in turns {
        emitter.commit(asked("go"));
        emitter.commit(started(turn));
        emitter.commit(payload());
        emitter.commit(finished(turn));
    }
}

fn seqs(events: &[Event]) -> Vec<u64> {
    events.iter().filter_map(Event::seq).collect()
}

/// The `seq` of each event the stream has ready, with `None` for one that has none.
async fn ready(events: &mut EventStream) -> Vec<Option<u64>> {
    let mut seen = Vec::new();
    while let Some(Some(item)) = futures::FutureExt::now_or_never(events.next()) {
        match item {
            StreamItem::Event { event, .. } => seen.push(event.seq()),
            other => panic!("nothing was lost: {other:?}"),
        }
    }
    seen
}

/// The page, what is under way, and the stream meet with nothing missed between them
/// and nothing given twice.
#[tokio::test]
async fn a_watcher_is_given_one_moment_and_then_what_follows_it() {
    let fanout = fanout(8);
    let emitter = emitter_over(&fanout);
    commit_turns(&emitter, 1..=1);
    emitter.transient(transient_payload());
    let mut watched = fanout.watch(WatchFrom::Newest(100)).expect("it is live");
    assert_eq!(seqs(&watched.moment.page.events), [1, 2, 3, 4]);
    assert!(!watched.moment.page.more);
    assert_eq!(watched.moment.position, 4);
    assert_eq!(
        watched.moment.live,
        [Event::transient(transient_payload())],
        "the piece that is in no log"
    );
    assert_eq!(ready(&mut watched.events).await, []);
    emitter.transient(transient_payload());
    emitter.commit(asked("more"));
    assert_eq!(ready(&mut watched.events).await, [None, Some(5)]);
}

#[test]
fn a_page_starts_where_a_turn_does() {
    let fanout = fanout(8);
    commit_turns(&emitter_over(&fanout), 1..=5);
    // Six events back from the end is inside the fourth turn, whose message is 13.
    let page = fanout
        .watch(WatchFrom::Newest(6))
        .expect("it is live")
        .moment
        .page;
    assert_eq!(seqs(&page.events), (13..=20).collect::<Vec<_>>());
    assert!(page.more);
}

fn from_elsewhere(steered: bool) -> CommittedPayload {
    CommittedPayload::OutsideMessage {
        msg_id: "msg_1".into(),
        content: Vec::new(),
        from: "acme/app#7".to_owned(),
        steered,
        queue_id: None,
    }
}

#[test]
fn a_page_starts_where_a_turn_for_text_from_elsewhere_does() {
    let fanout = fanout(8);
    let emitter = emitter_over(&fanout);
    commit_turns(&emitter, 1..=2);
    emitter.commit(from_elsewhere(false));
    emitter.commit(started(3));
    emitter.commit(from_elsewhere(true));
    emitter.commit(payload());
    assert_eq!(seqs(&fanout.history(u64::MAX, 3).events), [9, 10, 11, 12]);
}

#[test]
fn pages_read_backwards_cover_the_log_once() {
    let fanout = fanout(8);
    commit_turns(&emitter_over(&fanout), 1..=5);
    let mut pages = Vec::new();
    let mut before = u64::MAX;
    loop {
        let page = fanout.history(before, 6);
        before = page.events[0].seq().expect("a page holds committed events");
        pages.push(seqs(&page.events));
        if !page.more {
            break;
        }
    }
    pages.reverse();
    assert_eq!(pages.concat(), (1..=20).collect::<Vec<_>>());
    assert!(pages.len() > 1, "the log is more than one page: {pages:?}");
}

#[test]
fn a_page_of_a_very_long_turn_starts_at_a_request() {
    let fanout = fanout(8);
    let emitter = emitter_over(&fanout);
    emitter.commit(asked("go"));
    emitter.commit(started(1));
    for _ in 0..20 {
        emitter.commit(request());
        emitter.commit(payload());
        emitter.commit(payload());
    }
    let page = fanout.history(u64::MAX, 7);
    assert!(
        matches!(
            page.events[0].payload,
            EventPayload::ModelRequest { attempt: 1, .. }
        ),
        "{:?}",
        page.events[0]
    );
    assert!(page.events.len() >= 7 && page.events.len() < 11);
}

fn request() -> CommittedPayload {
    serde_json::from_value(serde_json::json!({
        "type": "model.request", "turn_id": "turn_1", "req_id": "req_1", "attempt": 1,
        "provider": "p", "api": "a", "encoder_version": 1, "model": "m",
        "message_count": 1, "message_ids_hash": 0, "params": {},
        "system_prompt_sha256": "0", "body_sha256": "0", "body_len": 1,
    }))
    .expect("a request")
}

#[test]
fn a_page_before_the_first_event_is_empty() {
    let fanout = fanout(8);
    commit_turns(&emitter_over(&fanout), 1..=1);
    assert_eq!(fanout.history(1, 10), HistoryPage::default());
    assert_eq!(fanout.history(0, 10), HistoryPage::default());
}

#[tokio::test]
async fn a_watcher_that_was_here_before_is_given_what_it_missed() {
    let fanout = fanout(8);
    let emitter = emitter_over(&fanout);
    commit_turns(&emitter, 1..=2);
    let mut watched = fanout.watch(WatchFrom::After(6)).expect("it is live");
    assert_eq!(seqs(&watched.moment.page.events), [7, 8]);
    assert!(watched.moment.page.more);
    emitter.commit(payload());
    assert_eq!(ready(&mut watched.events).await, [Some(9)]);
}

#[test]
fn a_position_the_session_never_reached_is_refused() {
    let fanout = fanout(8);
    commit_turns(&emitter_over(&fanout), 1..=1);
    let refused = fanout
        .watch(WatchFrom::After(5))
        .expect_err("there is no 5");
    assert!(matches!(refused, Error::Invalid(_)), "{refused}");
    assert!(fanout.watch(WatchFrom::After(4)).is_ok());
}

#[tokio::test]
async fn a_watcher_of_a_session_that_ended_is_given_all_of_it() {
    let fanout = fanout(8);
    commit_turns(&emitter_over(&fanout), 1..=1);
    fanout.release();
    let mut watched = fanout.watch(WatchFrom::Newest(10)).expect("it is kept");
    assert_eq!(watched.moment.position, 4);
    assert!(watched.events.next().await.is_none(), "nothing follows");
}

#[test]
fn a_session_with_nothing_in_it_can_be_watched() {
    let watched = fanout(8).watch(WatchFrom::Newest(0)).expect("it is live");
    assert_eq!(watched.moment, Moment::default());
}

#[test]
fn the_title_is_a_persons_name_before_a_generated_one_before_the_first_message() {
    let fanout = fanout(8);
    let emitter = emitter_over(&fanout);
    let renamed = |title: &str, generated| CommittedPayload::SessionRenamed {
        title: title.to_owned(),
        generated,
    };
    assert_eq!(fanout.title(), None);
    emitter.commit(asked("fix the build\nplease"));
    assert_eq!(fanout.title().as_deref(), Some("fix the build"));
    emitter.commit(renamed("Build fix", true));
    assert_eq!(fanout.title().as_deref(), Some("Build fix"));
    emitter.commit(renamed("mine", false));
    emitter.commit(renamed("Another guess", true));
    assert_eq!(fanout.title().as_deref(), Some("mine"));
}

#[test]
fn a_restored_history_brings_its_title() {
    let stored = fanout(8);
    emitter_over(&stored).commit(asked("the old question"));
    let resumed = fanout(8);
    resumed.restore_history(stored.committed());
    assert_eq!(resumed.title().as_deref(), Some("the old question"));
}

/// The list of what waits is broadcast only, so a reader that lost the last one would
/// go on showing the one before it.
#[tokio::test]
async fn a_reader_that_lost_the_last_queue_is_given_it_again() {
    let fanout = fanout(2);
    let emitter = emitter_over(&fanout);
    let queue = |texts: &[&str]| TransientPayload::QueueChanged {
        queue: texts
            .iter()
            .map(|text| {
                servo_agent_plugin_sdk::QueuedInput::new("queue_1".into(), "turn_2".into(), *text)
            })
            .collect(),
        unsent: vec![servo_agent_plugin_sdk::UnsentInput::new(
            "queue_0".into(),
            "left",
        )],
    };
    let mut events = fanout.subscribe(None);
    emitter.transient(queue(&["waits"]));
    emitter.transient(queue(&[]));
    for _ in 0..3 {
        emitter.transient(transient_payload());
    }
    let mut seen = Vec::new();
    while let Some(Some(item)) = futures::FutureExt::now_or_never(events.next()) {
        seen.push(item);
    }
    let StreamItem::Lagged { dropped } = seen[0] else {
        panic!("it lagged first: {seen:?}");
    };
    let StreamItem::Event { event, .. } = &seen[1] else {
        panic!("then the queue as it is: {seen:?}");
    };
    assert_eq!(event.payload, EventPayload::Transient(queue(&[])));
    assert_eq!(dropped, 2, "the list it was given again is not lost");
    assert_eq!(seen.len(), 4, "and what the buffer still held");

    // One that is still in the buffer arrives in its place, and only there.
    let mut events = fanout.subscribe(None);
    for _ in 0..3 {
        emitter.transient(transient_payload());
    }
    emitter.transient(queue(&["waits"]));
    let mut lists = 0;
    while let Some(Some(item)) = futures::FutureExt::now_or_never(events.next()) {
        if let StreamItem::Event { event, .. } = item
            && matches!(
                event.payload,
                EventPayload::Transient(TransientPayload::QueueChanged { .. })
            )
        {
            lists += 1;
        }
    }
    assert_eq!(lists, 1);
}

/// A fanout that is itself fed from a stream passes on what that stream lost.
#[tokio::test]
async fn a_reader_is_told_what_the_fanout_never_got() {
    let fanout = fanout(8);
    let emitter = emitter_over(&fanout);
    let mut events = fanout.subscribe(None);
    let mut released = fanout.subscribe(None);
    emitter.transient(transient_payload());
    fanout.lost(3);
    emitter.commit(payload());
    emitter.commit(payload());
    let seen = |item: Option<StreamItem>| match item {
        Some(StreamItem::Event { event, .. }) => Ok(event.seq()),
        Some(StreamItem::Lagged { dropped }) => Err(dropped),
        other => panic!("unexpected stream item: {other:?}"),
    };
    let expected = [Ok(None), Err(3), Ok(Some(1)), Ok(Some(2))];
    for wanted in expected {
        assert_eq!(seen(events.next().await), wanted);
    }
    fanout.release();
    for wanted in expected {
        assert_eq!(seen(released.next().await), wanted, "also once it is over");
    }
    assert!(released.next().await.is_none());
}

/// A surface in another process is given a moment, and holds a fanout of its own from
/// there on.
#[tokio::test]
async fn a_fanout_goes_on_from_a_moment_of_another() {
    let theirs = fanout(8);
    let emitter = emitter_over(&theirs);
    emitter.commit(asked("go"));
    emitter.transient(transient_payload());
    emitter.transient(TransientPayload::QueueChanged {
        queue: vec![servo_agent_plugin_sdk::QueuedInput::new(
            "queue_1".into(),
            "turn_2".into(),
            "waits",
        )],
        unsent: vec![servo_agent_plugin_sdk::UnsentInput::new(
            "queue_2".into(),
            "was left",
        )],
    });
    emitter.commit(CommittedPayload::QuestionRequested {
        question_id: "q_1".into(),
        call_id: "call_1".into(),
        question: "Which?".to_owned(),
        title: None,
        choices: Vec::new(),
        multiple: false,
        allow_blank: false,
        own_words: false,
        look: servo_agent_plugin_sdk::QuestionLook::default(),
        page: None,
        agent: None,
        steps: Vec::new(),
        later: false,
    });
    let moment = theirs.watch(WatchFrom::Newest(9)).unwrap().moment;
    assert!(!moment.live.is_empty() && !moment.waiting.is_empty());
    assert!(!moment.unsent.is_empty());

    let ours = Fanout::joined(moment.clone());
    let mut watched = ours.watch(WatchFrom::Newest(9)).unwrap();
    assert_eq!(watched.moment, moment);
    assert_eq!(ours.title().as_deref(), Some("go"));
    assert_eq!(ours.queue(), (moment.queue, moment.unsent));
    let next = Event::transient(transient_payload());
    ours.write(next.clone()).expect("it takes what follows");
    let item = watched.events.next().await;
    assert!(
        matches!(&item, Some(StreamItem::Event { event, .. }) if **event == next),
        "nothing of the moment is given again: {item:?}"
    );
}

#[test]
fn the_newest_event_that_says_something_is_found() {
    let fanout = fanout(8);
    let emitter = emitter_over(&fanout);
    let said = |payload: &EventPayload| match payload {
        EventPayload::UserMessage { content, .. } => Some(format!("{content:?}")),
        _ => None,
    };
    assert_eq!(fanout.newest(said), None);
    emitter.commit(asked("one"));
    emitter.commit(asked("two"));
    emitter.commit(payload());
    assert!(fanout.newest(said).is_some_and(|said| said.contains("two")));
}

/// Nothing else says it later, and the owner is most likely away when a reader falls behind.
#[tokio::test]
async fn a_reader_that_lost_what_wants_the_owner_is_told_the_last_of_it() {
    let fanout = fanout(2);
    let emitter = emitter_over(&fanout);
    let wants = |line: &str| TransientPayload::Attention {
        kind: servo_agent_plugin_sdk::AttentionKind::NeedsYou,
        line: line.to_owned(),
        work_ms: None,
        agents: None,
    };
    let told = |mut events: EventStream| {
        let mut told = Vec::new();
        while let Some(Some(item)) = futures::FutureExt::now_or_never(events.next()) {
            if let StreamItem::Event { event, .. } = item
                && let EventPayload::Transient(TransientPayload::Attention { line, .. }) =
                    event.payload
            {
                told.push(line);
            }
        }
        told
    };
    let behind = fanout.subscribe(None);
    emitter.transient(wants("Needs you: question"));
    emitter.transient(wants("Needs you: permission"));
    for _ in 0..3 {
        emitter.transient(transient_payload());
    }
    assert_eq!(told(behind), ["Needs you: permission"]);

    // What was said before a reader came is not news to it, however far it falls behind.
    let later = fanout.subscribe(None);
    for _ in 0..3 {
        emitter.transient(transient_payload());
    }
    assert_eq!(told(later), [""; 0]);

    // One that is still in the buffer arrives in its place, and only there.
    let behind = fanout.subscribe(None);
    for _ in 0..3 {
        emitter.transient(transient_payload());
    }
    emitter.transient(wants("Needs you: approval"));
    assert_eq!(told(behind), ["Needs you: approval"]);
}

/// Commit one turn for each of `turns`, of a message of `size` bytes and an end.
fn commit_long_turns(emitter: &Emitter, turns: std::ops::RangeInclusive<u32>, size: usize) {
    for turn in turns {
        emitter.commit(asked(&"x".repeat(size)));
        emitter.commit(finished(turn));
    }
}

fn size_of(page: &HistoryPage) -> usize {
    page.events.iter().map(written).sum()
}

#[test]
fn an_event_is_measured_as_it_is_written() {
    let event = Event::transient(transient_payload());
    let json = serde_json::to_string(&event).expect("it is JSON");
    assert_eq!(written(&event), json.len());
}

/// A surface away for long enough misses more than one message can carry. It is given
/// the newest of it, and pages back to where it was.
#[test]
fn what_was_missed_is_cut_to_what_one_message_carries() {
    let fanout = fanout(8);
    commit_long_turns(&emitter_over(&fanout), 1..=10, PAGE_BYTES * 3 / 10);
    let watched = fanout.watch(WatchFrom::After(4)).expect("it is live");
    let page = watched.moment.page;
    assert_eq!(watched.moment.position, 20);
    assert_eq!(seqs(&page.events), (15..=20).collect::<Vec<_>>());
    assert!(page.more);
    assert!(size_of(&page) <= PAGE_BYTES);

    let mut pages = vec![seqs(&page.events)];
    while pages.last().expect("one")[0] > 5 {
        let page = fanout.history(pages.last().expect("one")[0], 4_000);
        assert!(size_of(&page) <= PAGE_BYTES);
        pages.push(seqs(&page.events));
    }
    pages.reverse();
    let read: Vec<u64> = pages.concat().into_iter().filter(|seq| *seq > 4).collect();
    assert_eq!(read, (5..=20).collect::<Vec<_>>());
}

#[test]
fn the_newest_page_is_cut_the_same_way() {
    let fanout = fanout(8);
    commit_long_turns(&emitter_over(&fanout), 1..=5, PAGE_BYTES * 3 / 10);
    let page = fanout
        .watch(WatchFrom::Newest(4_000))
        .expect("it is live")
        .moment
        .page;
    assert_eq!(seqs(&page.events), (5..=10).collect::<Vec<_>>());
    assert!(page.more);
}

/// The page of a log that holds `events`.
fn page_of_log(events: &[Event], around: Option<u64>, limit: usize) -> HistoryPage {
    let home = tempfile::tempdir().expect("temp");
    let path = home.path().join("events.jsonl");
    let lines = events.iter().map(|event| {
        let mut line = serde_json::to_string(event).expect("json");
        line.push('\n');
        line
    });
    std::fs::write(&path, lines.collect::<String>()).expect("a log");
    stored_page(&path, around, limit).expect("it is read")
}

fn page_around(events: Vec<Event>, seq: u64, limit: usize) -> HistoryPage {
    page_of_log(&events, Some(seq), limit)
}

/// A stored session shows the page that it showed while it ran.
#[test]
fn the_newest_page_of_a_log_is_the_one_of_a_live_session() {
    let fanout = fanout(8);
    commit_turns(&emitter_over(&fanout), 1..=20);
    let all = fanout.history(u64::MAX, 4_000).events;
    for limit in [1, 7, 12, 4_000] {
        let live = fanout.history(u64::MAX, limit);
        let stored = page_of_log(&all, None, limit);
        assert_eq!(seqs(&stored.events), seqs(&live.events), "{limit}");
        assert_eq!(stored.more, live.more, "{limit}");
    }
}

/// It starts where a turn does, ends where it has to, and says whether something is before it.
#[test]
fn a_page_around_an_event_has_what_is_before_and_after_it() {
    let fanout = fanout(8);
    commit_turns(&emitter_over(&fanout), 1..=20);
    let all = fanout.history(u64::MAX, 4_000).events;
    let last = all.len() as u64;
    assert_eq!(seqs(&page_around(all.clone(), 5, 4_000).events), seqs(&all));
    for seq in 1..=last + 3 {
        let page = page_around(all.clone(), seq, 12);
        let read = seqs(&page.events);
        assert!(read.contains(&seq.min(last)), "{seq}: {read:?}");
        assert!(read.windows(2).all(|two| two[0] + 1 == two[1]), "{read:?}");
        assert_eq!(page.more, read[0] > 1, "{seq}: {read:?}");
        assert!(read.len() < 24, "{seq}: {read:?}");
        assert!(matches!(
            page.events[0].payload,
            EventPayload::UserMessage { .. } | EventPayload::SessionCreated { .. }
        ));
    }
    assert!(page_around(Vec::new(), 5, 12).events.is_empty());
}

/// What comes after it is as long as a page may be, and no longer.
#[test]
fn a_page_around_an_event_is_not_too_long() {
    let fanout = fanout(8);
    commit_long_turns(&emitter_over(&fanout), 1..=9, PAGE_BYTES * 3 / 10);
    let all = fanout.history(u64::MAX, 4_000);
    let mut events = all.events;
    while events[0].seq() != Some(1) {
        let before = events[0].seq().expect("it is committed");
        let mut older = fanout.history(before, 4_000).events;
        older.append(&mut events);
        events = older;
    }
    let page = page_around(events, 9, 4_000);
    assert!(size_of(&page) <= 2 * PAGE_BYTES);
    assert!(seqs(&page.events).contains(&9));
}

/// Cutting it would leave a page nobody can fold, and one of nothing would never end.
#[test]
fn a_turn_too_long_for_a_page_is_given_whole() {
    let fanout = fanout(8);
    let emitter = emitter_over(&fanout);
    commit_turns(&emitter, 1..=1);
    commit_long_turns(&emitter, 2..=2, PAGE_BYTES + 1);
    let page = fanout.history(u64::MAX, 400);
    assert_eq!(seqs(&page.events), [5, 6]);
    assert!(page.more);
    assert_eq!(seqs(&fanout.history(5, 400).events), [1, 2, 3, 4]);
}

/// A turn of many rounds is cut between two of them.
#[test]
fn a_turn_of_long_rounds_is_cut_at_a_request() {
    let fanout = fanout(8);
    let emitter = emitter_over(&fanout);
    emitter.commit(asked("go"));
    emitter.commit(started(1));
    for _ in 0..4 {
        emitter.commit(request());
        emitter.commit(CommittedPayload::Warning {
            code: "long".to_owned(),
            message: "x".repeat(PAGE_BYTES * 3 / 10),
            hint: None,
        });
    }
    let page = fanout.history(u64::MAX, 400);
    assert_eq!(seqs(&page.events), (5..=10).collect::<Vec<_>>());
    assert!(page.more);
    assert_eq!(seqs(&fanout.history(5, 400).events), [1, 2, 3, 4]);
}

#[test]
fn a_clock_that_is_set_back_takes_no_time_with_it() {
    let latest = AtomicU64::new(0);
    let times = [100, 98, 99, 101].map(|now| no_earlier(&latest, now));
    assert_eq!(times, [100, 100, 100, 101]);
}

/// Something a plugin started can still commit while the session closes: it comes
/// before the last event or not at all.
#[test]
fn nothing_is_committed_after_the_last_event() {
    for _ in 0..50 {
        let log = recorder();
        let emitter = Emitter::new(Arc::clone(&log) as Arc<dyn EventSink>);
        thread::scope(|scope| {
            let late = scope.spawn(|| {
                while emitter.failure().is_none() {
                    emitter.commit(payload());
                }
            });
            let last = CommittedPayload::RunResult {
                result: servo_agent_plugin_sdk::protocol::AnswerResult::fits(true.into()),
            };
            emitter.release_after(Some(last));
            late.join().expect("it ends");
        });
        let events = log.events();
        let last = &events.last().expect("an event").payload;
        assert!(matches!(last, EventPayload::RunResult { .. }), "{last:?}");
    }
}

/// Opening a session is nothing its owner did in it, and neither is what it writes on
/// its own, such as a title it made up.
#[test]
fn a_session_is_used_once_it_holds_something_its_owner_did() {
    let renamed = |generated| CommittedPayload::SessionRenamed {
        title: "a name".to_owned(),
        generated,
    };
    let mode = servo_agent_plugin_sdk::PermissionMode::All;
    let mut wrong = Vec::new();
    for (payload, used) in [
        (started(1), false),
        (renamed(true), false),
        (renamed(false), true),
        (asked("hello"), true),
        (CommittedPayload::PermissionModeChanged { mode }, true),
        (
            CommittedPayload::ModelChanged {
                provider: "p".to_owned(),
                model: "m".to_owned(),
                api: "chat_completions".to_owned(),
                reason: servo_agent_plugin_sdk::ModelChangeReason::Owner,
                from: None,
                error_kind: None,
            },
            true,
        ),
        (
            CommittedPayload::ShellStarted {
                shell_id: "shell_1".into(),
                command: "ls".to_owned(),
                timeout_s: 120,
            },
            true,
        ),
        (
            CommittedPayload::AgentQueued {
                id: "1".to_owned(),
                label: "helper".to_owned(),
                spec: ChildSpawnSpec::new("look around"),
            },
            true,
        ),
        (
            CommittedPayload::ChildSpawned {
                child_id: "sess_child".into(),
                kind: ChildKind::Child,
                spec: ChildSpawnSpec::new("look around"),
                agent_id: None,
            },
            true,
        ),
        (
            CommittedPayload::PermissionRemembered {
                kind: servo_agent_plugin_sdk::PermissionKind::Command,
                pattern: "git *".to_owned(),
                access: None,
            },
            true,
        ),
        (
            CommittedPayload::PermissionForgotten {
                kind: None,
                pattern: None,
                access: None,
            },
            true,
        ),
        (
            CommittedPayload::SessionReloaded {
                system_prompt_layout: None,
                system_prompt_sha256: servo_agent_plugin_sdk::Sha256Hex::new("abc"),
                system_prompt_blob: servo_agent_plugin_sdk::BlobRef::new("sha256:abc"),
                plugins: Vec::new(),
                api: None,
                executor: None,
                reasoning_effort_cleared: false,
            },
            true,
        ),
        (
            CommittedPayload::MessageQueued {
                keyed: Vec::new(),
                reader: None,
                typed: None,
                queue_id: "queue_1".into(),
                text: "later".to_owned(),
                attachments: Vec::new(),
                expand: Vec::new(),
                excerpts: Vec::new(),
                beside: Vec::new(),
                steering: false,
                front: false,
                from: None,
            },
            true,
        ),
        (from_elsewhere(false), true),
        // A resume and a change of model write it as well.
        (
            CommittedPayload::ReasoningChanged {
                reasoning_effort: None,
            },
            false,
        ),
    ] {
        let said = format!("{payload:?}");
        let event = Event::committed(1, "2026-12-24T10:00:00.000Z", payload);
        let live = Fanout::new(recorder(), recorder(), 8, Vec::new());
        assert!(!live.used(), "nothing is in it");
        live.write(event.clone()).expect("write");
        let given = Fanout::new(recorder(), recorder(), 8, vec![event.clone()]);
        let restored = Fanout::new(recorder(), recorder(), 8, Vec::new());
        restored.restore_history(vec![event]);
        if [live, given, restored].map(|fanout| fanout.used()) != [used; 3] {
            wrong.push(said);
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}

/// The fold reads payloads, and only the event a rerun was asked for in says when.
#[test]
fn a_snapshot_says_when_a_rerun_was_asked_for() {
    let asked = |seq: u64, id: &str| {
        Event::committed(
            seq,
            "2026-12-09T10:00:00.250Z",
            CommittedPayload::ApprovalRequested {
                approval_id: servo_agent_plugin_sdk::ApprovalId::new(id),
                call_id: servo_agent_plugin_sdk::CallId::new("call_1"),
                detail: servo_agent_plugin_sdk::Escalation::new(None, Vec::new(), None),
            },
        )
    };
    let fanout = Fanout::new(recorder(), recorder(), 8, vec![asked(1, "apr_1")]);
    fanout.write(asked(2, "apr_2")).expect("write");
    let snapshot = fanout.snapshot();
    let at = crate::clock::millis_of("2026-12-09T10:00:00.250Z");
    assert!(at.is_some());
    let when: Vec<_> = snapshot
        .approvals
        .iter()
        .map(|one| one.at_unix_ms)
        .collect();
    assert_eq!(when, [at, at]);
}

/// What is left can be folded and paged on its own, and goes on as before.
#[tokio::test]
async fn a_joined_session_lets_go_of_old_events() {
    let host = fanout(8);
    let emitter = emitter_over(&host);
    commit_turns(&emitter, 1..=2);
    let here = Fanout::joined(host.watch(WatchFrom::After(0)).expect("it is live").moment);
    let mut given = 8;
    let mut first = None;
    for turn in 3..=2_000 {
        commit_turns(&emitter, turn..=turn);
        for event in host.committed_since(Some(given)) {
            given += 1;
            here.write(event).expect("it is kept");
            first = here.let_go_of_old().or(first);
        }
        let held = here.committed().len();
        assert!(held < 2 * JOINED_EVENTS, "{held}");
    }
    let first = first.expect("some went");
    let held = here.committed();
    assert!(held.len() >= JOINED_EVENTS);
    assert_eq!(held, host.committed_since(Some(first - 1)));
    assert!(matches!(held[0].payload, EventPayload::UserMessage { .. }));

    here.restore_history(host.history(first, usize::MAX).events);
    assert_eq!(here.committed(), host.committed());
    assert_eq!(here.snapshot(), host.snapshot());
}
