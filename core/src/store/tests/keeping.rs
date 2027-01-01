use std::os::unix::fs::PermissionsExt as _;

use servo_agent_plugin_sdk::kept::{self, KeptUsage};

use super::*;

fn event(seq: u64, payload: serde_json::Value) -> Event {
    let mut record = payload;
    record["seq"] = serde_json::json!(seq);
    record["ts"] = serde_json::json!("2026-12-26T23:59:59.000Z");
    serde_json::from_value(record).expect("an event")
}

fn asked(seq: u64) -> Event {
    event(
        seq,
        serde_json::json!({"type": "model.request", "turn_id": "turn_1", "req_id": "req_1",
            "attempt": 1, "provider": "mock", "api": "chat_completions", "encoder_version": 1,
            "model": "scenario", "message_ids": [], "params": {}, "system_prompt_sha256": "abc",
            "body_sha256": "def", "body_len": 400}),
    )
}

fn side(seq: u64) -> Event {
    event(
        seq,
        serde_json::json!({"type": "model.side_request", "req_id": "side_1", "purpose": "title",
            "provider": "mock", "model": "scenario", "finish_reason": "stop",
            "usage": {"input_tokens": 3, "output_tokens": 1}, "latency_ms": 1}),
    )
}

/// A session in `cwd` that used what `rest` says.
fn used(store: &SessionStore, cwd: &str, rest: &[Event]) -> SessionId {
    let open = store.create(new_session(cwd)).expect("a session");
    let id = open.meta().id;
    let events: Vec<Event> = [created(&id, cwd)]
        .into_iter()
        .chain(rest.iter().cloned())
        .collect();
    append(open.dir(), &jsonl(&events));
    id
}

fn removed(store: &SessionStore, id: &SessionId) -> Option<StoreError> {
    let locked = store.lock_only(id).expect("the lock");
    store.remove(locked).expect("removed")
}

fn kept_in(home: &tempfile::TempDir) -> Vec<KeptUsage> {
    kept::read(home.path()).expect("it reads").usage
}

#[test]
fn a_session_that_sent_nothing_leaves_nothing() {
    let (home, store) = store();
    let id = used(&store, "/work", &[]);
    assert!(removed(&store, &id).is_none());
    assert!(!home.path().join("usage").exists());
}

#[test]
fn a_request_that_was_out_when_its_process_was_killed_is_estimated() {
    let (home, store) = store();
    let id = used(&store, "/work", &[asked(2)]);
    assert!(removed(&store, &id).is_none());
    let [usage] = kept_in(&home).try_into().expect("one line");
    assert_eq!(usage.session, Some(id));
    assert_eq!(usage.folder.as_deref(), Some("/work"));
    let [request, tried] = usage.requests.try_into().expect("the request and its try");
    assert_eq!(
        (request.turn, request.round, request.usage),
        (Some(1), Some(1), None)
    );
    assert_eq!(
        (tried.turn, tried.round, tried.estimated),
        (Some(1), Some(1), true)
    );
    assert_eq!(tried.usage.expect("an estimate").input_tokens, 100);
    assert_eq!(tried.day, "2026-12-26");
    let mode = fs::metadata(kept::path(home.path()))
        .expect("it is there")
        .permissions();
    assert_eq!(mode.mode() & 0o777, 0o600);
}

#[test]
fn a_session_goes_also_when_what_it_used_cannot_be_kept() {
    let (home, store) = store();
    let id = used(&store, "/work", &[side(2)]);
    fs::write(home.path().join("usage"), "in the way").expect("a file");
    assert!(removed(&store, &id).is_some());
    assert!(matches!(store.lock_only(&id), Err(StoreError::NotFound(_))));

    fs::remove_file(home.path().join("usage")).expect("gone");
    let id = used(&store, "/work", &[side(2)]);
    fs::write(
        store.dir(&id).expect("an id").join(EVENTS_FILE),
        "nonsense\n",
    )
    .expect("a log");
    assert!(removed(&store, &id).is_some());
    assert!(kept_in(&home).is_empty());
}

#[test]
fn a_line_that_was_cut_short_is_replaced_by_the_next_one() {
    let (home, store) = store();
    let first = used(&store, "/work", &[side(2)]);
    removed(&store, &first);
    let path = kept::path(home.path());
    let whole = fs::read_to_string(&path).expect("a line");
    // Longer than what is read at a time to find where the last line ends.
    fs::write(&path, format!("{whole}{{\"v\":1,{}", "x".repeat(20_000))).expect("a torn line");
    let second = used(&store, "/work", &[side(2)]);
    removed(&store, &second);
    let sessions: Vec<_> = kept_in(&home).into_iter().map(|it| it.session).collect();
    assert_eq!(sessions, [Some(first), Some(second)]);
    assert_eq!(
        fs::read_to_string(&path)
            .expect("two lines")
            .lines()
            .count(),
        2
    );
}

#[test]
fn sessions_that_go_at_once_each_leave_a_line() {
    let (home, store) = store();
    let ids: Vec<_> = (0..8).map(|_| used(&store, "/work", &[side(2)])).collect();
    thread::scope(|scope| {
        for id in &ids {
            let store = &store;
            scope.spawn(move || assert!(removed(store, id).is_none()));
        }
    });
    let kept = kept_in(&home);
    assert_eq!(kept.len(), ids.len());
    assert!(
        ids.iter()
            .all(|id| kept.iter().any(|it| it.session.as_ref() == Some(id)))
    );
}
