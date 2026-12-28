//! Session benchmarks: listing a store of a thousand and of five thousand sessions, and searching 1 GB of logs. The
//! scenarios are listed in `spec/tech/quality.md` under Performance targets.

use std::fs;
use std::io::{BufWriter, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use criterion::{Criterion, criterion_group, criterion_main};
use servo_agent_core::search::{Query, search};
use servo_agent_core::{EVENTS_FILE, META_FILE, SessionIndex, SessionStore, new_session_id};
use servo_agent_sdk::{
    BlobRef, CommittedPayload, ContentPart, EVENT_SCHEMA_VERSION, Event, MsgId, SessionId,
    SessionMeta, SessionStatus, Sha256Hex,
};

const SESSIONS: usize = 1_000;

/// As many as an app is still to list without a wait.
const MANY: usize = 5_000;

fn created(id: &SessionId) -> Event {
    Event::committed(
        1,
        "2026-12-09T10:00:00.000Z",
        CommittedPayload::SessionCreated {
            schema_version: EVENT_SCHEMA_VERSION,
            session_id: id.clone(),
            parent_id: None,
            depth: 0,
            cwd: "/work".to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat_completions".to_owned(),
            executor: "none".to_owned(),
            servo_version: "0.9.0".to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            system_prompt_blob: BlobRef::new("sha256:abc"),
            reasoning_effort: None,
            forked_from: None,
            automation: None,
        },
    )
}

fn user(seq: u64) -> Event {
    said(seq, "hello")
}

fn said(seq: u64, text: &str) -> Event {
    Event::committed(
        seq,
        "2026-12-09T10:00:01.000Z",
        CommittedPayload::UserMessage {
            typed: None,
            msg_id: MsgId::from(format!("msg_{seq}")),
            content: vec![ContentPart::Text {
                text: text.to_owned(),
            }],
            steered: false,
            queue_id: None,
        },
    )
}

/// The file a session is listed from, so that its log is not read for it.
fn write_meta(dir: &Path, id: SessionId, index: usize) {
    let meta = SessionMeta::new(
        id,
        "/work".to_owned(),
        None,
        "2026-12-09T10:00:00.000Z".to_owned(),
        format!(
            "2026-12-09T10:{:02}:{:02}.000Z",
            index / 60 % 60,
            index % 60
        ),
        "m".to_owned(),
        "p".to_owned(),
        "chat_completions".to_owned(),
        None,
        0,
        None,
        SessionStatus::Idle,
        "0.9.0".to_owned(),
    );
    fs::write(
        dir.join(META_FILE),
        serde_json::to_vec(&meta).expect("encode meta"),
    )
    .expect("write meta");
}

fn fixture(sessions: usize) -> (tempfile::TempDir, SessionStore) {
    let home = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(home.path());
    let root = store.root().to_path_buf();
    fs::create_dir_all(&root).expect("sessions directory");
    for index in 0..sessions {
        let id = new_session_id();
        let dir = root.join(id.as_str());
        fs::create_dir_all(&dir).expect("session directory");
        let mut log = Vec::new();
        for event in [created(&id), user(2)] {
            serde_json::to_writer(&mut log, &event).expect("encode event");
            log.push(b'\n');
        }
        fs::write(dir.join(EVENTS_FILE), log).expect("write log");
        write_meta(&dir, id, index);
    }
    (home, store)
}

fn sessions(c: &mut Criterion) {
    let (_home, store) = fixture(SESSIONS);
    let (_many, many) = fixture(MANY);
    let mut group = c.benchmark_group("sessions");
    group.bench_function("1k_list", |b| {
        b.iter(|| std::hint::black_box(store.list(None).expect("list")));
    });
    group.sample_size(20);
    group.bench_function("5k_list", |b| {
        b.iter(|| std::hint::black_box(many.list(None).expect("list")));
    });
    let index = SessionIndex::default();
    group.bench_function("5k_list_again", |b| {
        b.iter(|| std::hint::black_box(many.list_again(&index).expect("list")));
    });
    group.finish();
}

/// How many sessions hold the 1 GB that is searched.
const LARGE: usize = 200;

/// Logs that are mostly output, as real ones are, with the word in every tenth session.
fn large() -> (tempfile::TempDir, SessionStore) {
    let home = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(home.path());
    let output = "a line of output that nobody looks for\\n".repeat(400);
    let finished = format!(
        "{{\"seq\":3,\"ts\":\"2026-12-09T10:00:02.000Z\",\"type\":\"tool.finished\",\"output_inline\":\"{output}\"}}\n"
    );
    for index in 0..LARGE {
        let id = new_session_id();
        let dir = store.root().join(id.as_str());
        fs::create_dir_all(&dir).expect("session directory");
        let log = fs::File::create(dir.join(EVENTS_FILE)).expect("a log");
        let mut log = BufWriter::new(log);
        let said = match index % 10 {
            0 => said(2, "where is the Needle?"),
            _ => user(2),
        };
        let said = serde_json::to_string(&said).expect("encode event");
        writeln!(
            log,
            "{}",
            serde_json::to_string(&created(&id)).expect("encode")
        )
        .expect("write");
        writeln!(log, "{said}").expect("write");
        for _ in 0..5_000_000 / finished.len() {
            log.write_all(finished.as_bytes()).expect("write");
        }
        // A listing reads back from the end to the last event, to know when it was used.
        let last = serde_json::to_string(&user(4)).expect("encode event");
        writeln!(log, "{last}").expect("write");
        log.flush().expect("write");
        write_meta(&dir, id, index);
    }
    (home, store)
}

fn searching(c: &mut Criterion) {
    let (_home, store) = large();
    let query = Query::new("needle").expect("a word");
    let run = |first: bool| {
        let stop = AtomicBool::new(false);
        let mut found = 0;
        let skipped = search(
            &store,
            &query,
            |_| false,
            false,
            &stop,
            |_| {
                found += 1;
                stop.store(first, Ordering::Relaxed);
            },
        )
        .expect("a search");
        assert!(skipped.is_empty(), "{:?}", skipped[0].error);
        assert_eq!(found, if first { 1 } else { LARGE / 10 });
    };
    let mut group = c.benchmark_group("sessions");
    group.sample_size(10);
    group.bench_function("1gb_search_first", |b| b.iter(|| run(true)));
    group.bench_function("1gb_search_all", |b| b.iter(|| run(false)));
    group.finish();
}

criterion_group!(benches, sessions, searching);
criterion_main!(benches);
