use futures::StreamExt as _;
use servo_agent_plugin_sdk::{ContentPart, MsgId, StreamItem, WatchFrom};

use super::super::*;
use super::*;
use crate::store::{EVENTS_FILE, NewSession, OpenSession, SessionStore};

/// A session on disk, a fanout that lets go of what the log has, and one that holds all of
/// it, given the same events.
struct Pair {
    _home: tempfile::TempDir,
    log: PathBuf,
    open: Arc<OpenSession>,
    long: Arc<Fanout>,
    whole: Arc<Fanout>,
}

fn over(open: &Arc<OpenSession>) -> Arc<Fanout> {
    let fanout = Fanout::new(open.append_only(), Arc::new(DiscardEvents), 8, Vec::new());
    fanout.set_log(open.dir().join(EVENTS_FILE));
    fanout
}

impl Pair {
    fn new() -> Self {
        let home = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(home.path());
        let open = store.create(NewSession {
            cwd: "/work".to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat_completions".to_owned(),
            servo_version: "0.0.0".to_owned(),
        });
        let open = Arc::new(open.expect("the session is made"));
        let whole = Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        );
        Self {
            _home: home,
            log: open.dir().join(EVENTS_FILE),
            long: over(&open),
            whole,
            open,
        }
    }

    /// Commit the turns numbered `turns`, each with a message of about `size` bytes.
    fn turns(&self, turns: std::ops::Range<u64>, size: usize) {
        for turn in turns {
            let said = CommittedPayload::UserMessage {
                keyed: Vec::new(),
                typed: None,
                drafted: false,
                msg_id: MsgId::from(format!("msg_{turn}")),
                content: vec![ContentPart::Text {
                    text: "é\n".repeat(size / 4),
                }],
                steered: false,
                queue_id: None,
            };
            let warned = CommittedPayload::Warning {
                code: "test".to_owned(),
                message: format!("turn {turn}"),
                hint: None,
            };
            for (index, payload) in [said, warned].into_iter().enumerate() {
                let seq = 2 * turn + index as u64 + 1;
                let event = Event::committed(seq, "2026-12-09T10:00:00.000Z", payload);
                self.whole.write(event.clone()).expect("it is kept");
                self.long.write(event).expect("it is written");
            }
        }
    }

    fn check(&self, fanout: &Fanout) {
        let all = self.whole.committed();
        assert_eq!(fanout.committed(), all);
        let last = all.len() as u64;
        for seq in [0, 1, 7, last / 2, last - 3, last] {
            let since = fanout.committed_since(Some(seq));
            assert_eq!(since, self.whole.committed_since(Some(seq)), "{seq}");
            let page = fanout.history(seq + 1, 50);
            assert_eq!(page, self.whole.history(seq + 1, 50), "{seq}");
        }
        assert_eq!(
            fanout.history(u64::MAX, usize::MAX),
            self.whole.history(u64::MAX, usize::MAX),
            "a page is cut at the same place"
        );
        assert_eq!(fanout.snapshot().messages, self.whole.snapshot().messages);
    }
}

fn held(fanout: &Fanout) -> usize {
    let record = fanout.record.lock().expect("no test poisons the lock");
    record.committed.held.len()
}

#[test]
fn old_events_are_read_from_the_log() {
    let pair = Pair::new();
    pair.turns(0..3_000, 4_000);
    assert!(held(&pair.long) < 1_000, "{}", held(&pair.long));
    pair.check(&pair.long);
}

/// Pages are 8 MiB, which is less than this log, so the cut falls among the old ones.
#[test]
fn a_restored_session_holds_no_more_than_one_that_went_on() {
    let pair = Pair::new();
    pair.turns(0..1_500, 8_000);
    let again = over(&pair.open);
    again.restore_history(pair.whole.committed());
    assert!(held(&again) < 1_000, "{}", held(&again));
    pair.check(&again);
}

#[test]
fn a_short_session_is_held_whole() {
    let pair = Pair::new();
    pair.turns(0..200, 1_000);
    assert_eq!(held(&pair.long), 400);
    pair.check(&pair.long);
}

/// However long they are, or a page of the newest would always go to the disk.
#[test]
fn the_newest_events_are_held() {
    let pair = Pair::new();
    pair.turns(0..64, 400_000);
    assert_eq!(held(&pair.long), HOT_EVENTS);
    pair.check(&pair.long);
}

#[test]
fn what_the_log_no_longer_has_leaves_no_hole() {
    let pair = Pair::new();
    pair.turns(0..3_000, 4_000);
    std::fs::remove_file(&pair.log).expect("the log is removed");
    let left = pair.long.committed();
    assert_eq!(left.len(), held(&pair.long));
    assert_eq!(left.last(), pair.whole.committed().last());
    let page = pair.long.history(u64::MAX, usize::MAX);
    assert!(page.more, "it says that there was something before it");
}

/// The session itself has to go on whatever happens to its log.
#[test]
fn events_stay_where_the_log_does_not_have_them() {
    let pair = Pair::new();
    let fanout = Fanout::new(
        Arc::new(DiscardEvents),
        Arc::new(DiscardEvents),
        8,
        Vec::new(),
    );
    fanout.set_log(pair.log.with_file_name("none.jsonl"));
    pair.turns(0..3_000, 4_000);
    for event in pair.whole.committed() {
        fanout.write(event).expect("it is kept");
    }
    assert_eq!(held(&fanout), 6_000);
}

#[tokio::test]
async fn a_reader_that_fell_far_behind_is_given_the_old_events() {
    let pair = Pair::new();
    pair.turns(0..1, 10);
    let mut from_now = pair.long.subscribe(None);
    let watched = pair.long.watch(WatchFrom::After(0)).expect("it is live");
    let mut watched = watched.events;
    pair.turns(1..3_000, 4_000);
    for events in [&mut from_now, &mut watched] {
        for event in &pair.whole.committed()[2..] {
            match events.next().await {
                Some(StreamItem::Event { event: given, .. }) => assert_eq!(*given, *event),
                other => panic!("{other:?}"),
            }
        }
    }
}

/// A page of a stored log is cut by what each record says of itself, and one of a running
/// session by the events.
#[test]
fn a_page_can_start_at_the_same_events_in_a_log() {
    let mut steered = serde_json::json!({"type": "user.message", "msg_id": "msg_1",
        "content": [], "steered": true});
    let mut events = crate::observation::every_event();
    events.push(steered.clone());
    steered["type"] = "outside.message".into();
    steered["from"] = "a chat".into();
    events.push(steered);
    let mut again = events
        .iter()
        .find(|event| event["type"] == "model.request")
        .expect("a request")
        .clone();
    again["attempt"] = 2.into();
    events.push(again);

    let home = tempfile::tempdir().expect("temp");
    let path = home.path().join(EVENTS_FILE);
    let mut lines = String::new();
    let mut expected = Vec::new();
    for (seq, mut event) in (1..).zip(events) {
        let payload: CommittedPayload = serde_json::from_value(event.clone()).expect("a payload");
        expected.push(Starts::of(&EventPayload::from(payload)));
        event["seq"] = seq.into();
        event["ts"] = "2026-12-31T10:00:00.000Z".into();
        lines.push_str(&format!("{event}\n"));
    }
    std::fs::write(&path, lines).expect("a log");

    let history = History::of_log(&path).expect("it is read");
    let found: Vec<Starts> = (0..history.len()).map(|at| history.starts(at)).collect();
    assert_eq!(found, expected);
}
