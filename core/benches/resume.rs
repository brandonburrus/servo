//! Resume benchmarks: opening a session whose log holds a thousand events and
//! running recovery over what was read. The scenarios are listed in
//! `spec/tech/quality.md` under Performance targets.

use std::fs;
use std::io::Write as _;

use criterion::{Criterion, criterion_group, criterion_main};
use servo_agent_core::{EVENTS_FILE, SessionStore, fold, recovery};
use servo_agent_sdk::{BlobRef, CommittedPayload, ContentPart, Event, MsgId, SessionId, Sha256Hex};

const EVENTS: usize = 1_000;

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
            msg_id: MsgId::from(format!("msg_{seq}")),
            content: vec![ContentPart::Text {
                text: format!("message {seq}"),
            }],
            steered: false,
        },
    )
}

fn fixture() -> (tempfile::TempDir, SessionStore, SessionId) {
    let home = tempfile::tempdir().expect("temp dir");
    let store = SessionStore::new(home.path());
    let id = SessionId::from("01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned());
    let dir = store.dir(&id).expect("session path");
    fs::create_dir_all(&dir).expect("session directory");
    let mut log = Vec::new();
    serde_json::to_writer(&mut log, &created(&id)).expect("encode created");
    log.push(b'\n');
    for seq in 2..=EVENTS as u64 {
        serde_json::to_writer(&mut log, &user(seq)).expect("encode user");
        log.push(b'\n');
    }
    let mut file = fs::File::create(dir.join(EVENTS_FILE)).expect("create log");
    file.write_all(&log).expect("write log");
    (home, store, id)
}

fn resume(c: &mut Criterion) {
    let (_home, store, id) = fixture();
    let mut group = c.benchmark_group("resume");
    group.bench_function("1k_events", |b| {
        b.iter(|| {
            let open = store.open(&id).expect("resume");
            let recovered = recovery(open.events());
            let snapshot = fold(open.events().iter().cloned());
            std::hint::black_box((open, recovered, snapshot))
        });
    });
    group.finish();
}

criterion_group!(benches, resume);
criterion_main!(benches);
