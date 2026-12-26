//! Session listing benchmarks: walking a store of a thousand sessions. The
//! scenarios are listed in `spec/tech/quality.md` under Performance targets.

use std::fs;

use criterion::{Criterion, criterion_group, criterion_main};
use servo_agent_core::{EVENTS_FILE, META_FILE, SessionStore, new_session_id};
use servo_agent_sdk::{
    BlobRef, CommittedPayload, ContentPart, Event, MsgId, SessionId, SessionMeta, SessionStatus,
    Sha256Hex,
};

const SESSIONS: usize = 1_000;

fn created(id: &SessionId) -> Event {
    Event::committed(
        1,
        "2026-12-09T10:00:00.000Z",
        CommittedPayload::SessionCreated {
            schema_version: 1,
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
        },
    )
}

fn user(seq: u64) -> Event {
    Event::committed(
        seq,
        "2026-12-09T10:00:01.000Z",
        CommittedPayload::UserMessage {
            typed: None,
            msg_id: MsgId::from(format!("msg_{seq}")),
            content: vec![ContentPart::Text {
                text: "hello".to_owned(),
            }],
            steered: false,
            queue_id: None,
        },
    )
}

fn fixture() -> (tempfile::TempDir, SessionStore) {
    let home = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(home.path());
    let root = store.root().to_path_buf();
    fs::create_dir_all(&root).expect("sessions directory");
    for index in 0..SESSIONS {
        let id = new_session_id();
        let dir = root.join(id.as_str());
        fs::create_dir_all(&dir).expect("session directory");
        let mut log = Vec::new();
        for event in [created(&id), user(2)] {
            serde_json::to_writer(&mut log, &event).expect("encode event");
            log.push(b'\n');
        }
        fs::write(dir.join(EVENTS_FILE), log).expect("write log");
        let meta = SessionMeta::new(
            id,
            "/work".to_owned(),
            None,
            "2026-12-09T10:00:00.000Z".to_owned(),
            format!("2026-12-09T10:{:02}:{:02}.000Z", index / 60, index % 60),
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
    (home, store)
}

fn sessions(c: &mut Criterion) {
    let (_home, store) = fixture();
    let mut group = c.benchmark_group("sessions");
    group.bench_function("1k_list", |b| {
        b.iter(|| std::hint::black_box(store.list(None).expect("list")));
    });
    group.finish();
}

criterion_group!(benches, sessions);
criterion_main!(benches);
