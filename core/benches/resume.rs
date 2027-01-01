//! Resume benchmarks: opening a session whose log holds a thousand events and
//! running recovery over what was read, and resuming a ten-thousand-row one the
//! way the CLI does. The scenarios are listed in `spec/tech/quality.md` under
//! Performance targets.

mod common;

use std::fs;
use std::io::Write as _;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use servo_agent_core::{EVENTS_FILE, SessionStore, fold, recovery};
use servo_agent_plugin_sdk::{CommittedPayload, ContentPart, Event, MsgId, SessionId};

use common::{Scripted, created, fanout, long_log, resumed};

const EVENTS: usize = 1_000;

fn user(seq: u64) -> Event {
    Event::committed(
        seq,
        "2026-12-09T10:00:01.000Z",
        CommittedPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from(format!("msg_{seq}")),
            content: vec![ContentPart::Text {
                text: format!("message {seq}"),
            }],
            steered: false,
            queue_id: None,
        },
    )
}

fn stored(events: &[Event]) -> (tempfile::TempDir, SessionStore, SessionId) {
    let home = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(home.path());
    let id = SessionId::from("01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned());
    let dir = store.dir(&id).expect("session path");
    fs::create_dir_all(&dir).expect("session directory");
    let mut log = Vec::new();
    for event in events {
        serde_json::to_writer(&mut log, event).expect("encode event");
        log.push(b'\n');
    }
    let mut file = fs::File::create(dir.join(EVENTS_FILE)).expect("create log");
    file.write_all(&log).expect("write log");
    (home, store, id)
}

fn resume(c: &mut Criterion) {
    let id = SessionId::from("01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned());
    let small: Vec<Event> = std::iter::once(created(&id))
        .chain((2..=EVENTS as u64).map(user))
        .collect();
    let (_home, store, id) = stored(&small);
    let mut group = c.benchmark_group("resume");
    group.bench_function("1k_events", |b| {
        b.iter(|| {
            let open = store.open(&id).expect("resume");
            let recovered = recovery(open.events());
            let snapshot = fold(open.events().iter().cloned());
            std::hint::black_box((open, recovered, snapshot))
        });
    });
    let long = long_log(&id);
    let (_home, store, id) = stored(&long);
    group.sample_size(20);
    group.bench_function("10k_rows", |b| {
        b.iter(|| {
            let mut open = store.open(&id).expect("resume");
            let log = open.take_log();
            let surface = fanout(Vec::new());
            let session = resumed(&id, &log, surface.clone(), Arc::new(Scripted { deltas: 0 }));
            surface.restore_history(log.events);
            std::hint::black_box((open, surface, session))
        });
    });
    group.finish();
}

criterion_group!(benches, resume);
criterion_main!(benches);
