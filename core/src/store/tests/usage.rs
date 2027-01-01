use std::os::unix::fs::PermissionsExt as _;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::usage_file;
use servo_agent_plugin_sdk::{EVENTS_FILE, SESSION_USAGE_FILE};

use super::*;

fn line(seq: u64, mut value: Value) -> String {
    value["seq"] = json!(seq);
    value["ts"] = json!(format!("2026-12-{}T10:00:00.000Z", 10 + seq));
    format!("{value}\n")
}

fn created(id: &str) -> Value {
    json!({"type": "session.created", "schema_version": 11, "session_id": id, "depth": 0,
        "cwd": "/work", "model": "scenario", "provider": "mock", "api": "chat_completions",
        "executor": "none", "servo_version": "0.0.0", "plugins": [],
        "system_prompt_sha256": "abc", "system_prompt_blob": "sha256:abc"})
}

fn request(turn: &str, req: &str) -> Value {
    json!({"type": "model.request", "turn_id": turn, "req_id": req, "attempt": 1,
        "provider": "mock", "api": "chat_completions", "encoder_version": 1,
        "model": "scenario", "message_ids": [], "params": {}, "system_prompt_sha256": "abc",
        "body_sha256": "def", "body_len": 10})
}

fn reply(req: &str, input: u64, output: u64) -> Value {
    json!({"type": "model.response", "req_id": req, "msg_id": "msg_2", "text": "ok",
        "tool_calls": [], "finish_reason": "stop",
        "usage": {"input_tokens": input, "output_tokens": output}, "latency_ms": 1,
        "reply_blob": "sha256:abc", "interrupted": false})
}

fn write_log(store: &SessionStore, id: &str, records: &[Value]) {
    let dir = store.root().join(id);
    fs::create_dir_all(&dir).unwrap();
    let text: String = records
        .iter()
        .enumerate()
        .map(|(index, value)| line(1 + index as u64, value.clone()))
        .collect();
    fs::write(dir.join(EVENTS_FILE), text).unwrap();
}

fn log_of(id: &str) -> Vec<Value> {
    vec![
        created(id),
        json!({"type": "turn.started", "turn_id": "turn_1"}),
        request("turn_1", "req_1"),
        reply("req_1", 500, 20),
        json!({"type": "turn.finished", "turn_id": "turn_1", "reason": "completed"}),
    ]
}

#[test]
fn a_session_that_closed_saves_its_requests_beside_its_log() {
    let (_home, store) = store();
    write_log(&store, "01AAA", &log_of("01AAA"));

    store
        .save_usage_if_closed(&SessionId::from("01AAA"))
        .expect("saved");

    let dir = store.root().join("01AAA");
    let saved = usage_file::read(&dir).expect("a saved summary");
    assert_eq!(saved.requests.len(), 1);
    let request = &saved.requests[0];
    assert_eq!((request.turn, request.round), (Some(1), Some(1)));
    assert_eq!(
        request
            .usage
            .map(|usage| (usage.input_tokens, usage.output_tokens)),
        Some((500, 20))
    );
    assert!(saved.describes(&dir.join(EVENTS_FILE)));
    assert!(usage_file::read_for(&dir, &dir.join(EVENTS_FILE)).is_some());
    let mode = fs::metadata(dir.join(SESSION_USAGE_FILE))
        .expect("the saved file")
        .permissions();
    assert_eq!(mode.mode() & 0o777, 0o600);
}

#[test]
fn opening_a_session_keeps_its_saved_usage_while_the_log_still_matches() {
    let (_home, store) = store();
    write_log(&store, "01AAA", &log_of("01AAA"));
    store
        .save_usage_if_closed(&SessionId::from("01AAA"))
        .expect("saved");
    let dir = store.root().join("01AAA");
    assert!(usage_file::read(&dir).is_some());

    let open = store.open(&SessionId::from("01AAA")).expect("opens");
    assert!(usage_file::read(&dir).is_some());
    assert!(usage_file::read_for(&dir, &dir.join(EVENTS_FILE)).is_some());
    drop(open);
}

#[test]
fn renaming_or_moving_a_session_keeps_its_saved_usage_up_to_date() {
    let (_home, store) = store();
    write_log(&store, "01AAA", &log_of("01AAA"));
    let id = SessionId::from("01AAA");
    let dir = store.root().join("01AAA");
    let log = dir.join(EVENTS_FILE);
    store.save_usage_if_closed(&id).expect("saved");
    let before = usage_file::read_for(&dir, &log)
        .expect("saved")
        .requests
        .len();

    store.rename(&id, "a new name").expect("renamed");
    let saved = usage_file::read_for(&dir, &log).expect("saved after rename");
    assert_eq!(saved.requests.len(), before);

    let open = store.open(&id).expect("opens to move");
    store.record_move(open, "/moved").expect("moved");
    let saved = usage_file::read_for(&dir, &log).expect("saved after move");
    assert_eq!(saved.requests.len(), before);
}

#[test]
fn a_log_that_grew_no_longer_matches_the_saved_usage_until_it_is_saved_again() {
    let (_home, store) = store();
    write_log(&store, "01AAA", &log_of("01AAA"));
    store
        .save_usage_if_closed(&SessionId::from("01AAA"))
        .expect("saved");
    let dir = store.root().join("01AAA");
    let log = dir.join(EVENTS_FILE);

    let mut text = fs::read_to_string(&log).unwrap();
    let more = [
        json!({"type": "turn.started", "turn_id": "turn_2"}),
        request("turn_2", "req_2"),
        reply("req_2", 300, 10),
        json!({"type": "turn.finished", "turn_id": "turn_2", "reason": "completed"}),
    ];
    for (offset, value) in more.into_iter().enumerate() {
        text.push_str(&line(6 + offset as u64, value));
    }
    fs::write(&log, text).unwrap();

    assert!(usage_file::read_for(&dir, &log).is_none());
    store
        .save_usage_if_closed(&SessionId::from("01AAA"))
        .expect("saved");
    assert_eq!(
        usage_file::read_for(&dir, &log)
            .expect("saved")
            .requests
            .len(),
        2
    );
}

#[test]
fn a_session_that_sent_nothing_saves_an_empty_summary() {
    let (_home, store) = store();
    write_log(&store, "01AAA", &[created("01AAA")]);

    store
        .save_usage_if_closed(&SessionId::from("01AAA"))
        .expect("saved");

    let dir = store.root().join("01AAA");
    let saved = usage_file::read_for(&dir, &dir.join(EVENTS_FILE)).expect("an empty summary");
    assert!(saved.requests.is_empty());
}

#[test]
fn a_summary_leaves_out_the_estimate_of_a_killed_request() {
    let (_home, store) = store();
    write_log(
        &store,
        "01AAA",
        &[created("01AAA"), request("turn_1", "req_1")],
    );

    store
        .save_usage_if_closed(&SessionId::from("01AAA"))
        .expect("saved");

    let dir = store.root().join("01AAA");
    let saved = usage_file::read_for(&dir, &dir.join(EVENTS_FILE)).expect("a summary");
    assert_eq!(saved.requests.len(), 1);
    assert!(!saved.requests[0].estimated);
}

#[test]
fn a_log_that_does_not_read_keeps_no_saved_usage() {
    let (_home, store) = store();
    write_log(&store, "01AAA", &log_of("01AAA"));
    store
        .save_usage_if_closed(&SessionId::from("01AAA"))
        .expect("saved");
    let dir = store.root().join("01AAA");
    fs::write(dir.join(EVENTS_FILE), "not json\n").unwrap();

    let error = store.save_usage_if_closed(&SessionId::from("01AAA"));
    assert!(error.is_err());
    assert!(!usage_file::path(&dir).exists());
}

#[test]
fn saving_after_a_report_writes_only_for_a_free_session() {
    let (_home, store) = store();
    write_log(&store, "01AAA", &log_of("01AAA"));
    let id = SessionId::from("01AAA");
    let dir = store.root().join("01AAA");

    let held = store.lock_only(&id).expect("the lock");
    assert!(store.save_usage_if_closed(&id).is_err());
    assert!(!usage_file::path(&dir).exists());
    drop(held);

    store.save_usage_if_closed(&id).expect("saved");
    assert!(usage_file::read_for(&dir, &dir.join(EVENTS_FILE)).is_some());
}

#[test]
fn saving_after_a_report_ignores_a_log_that_does_not_read() {
    let (_home, store) = store();
    write_log(&store, "01AAA", &log_of("01AAA"));
    let id = SessionId::from("01AAA");
    let dir = store.root().join("01AAA");
    fs::write(dir.join(EVENTS_FILE), "not json\n").unwrap();

    assert!(store.save_usage_if_closed(&id).is_err());
    assert!(!usage_file::path(&dir).exists());
}
