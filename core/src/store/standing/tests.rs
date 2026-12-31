use serde_json::json;

use super::*;

#[test]
fn the_model_in_use_is_the_one_the_owner_chose_last() {
    let home = tempfile::tempdir().expect("a home");
    let store = SessionStore::new(home.path());
    let id = SessionId::from("01JB0000000000000000000000");
    let dir = store.root().join(id.as_str());
    std::fs::create_dir_all(&dir).expect("a folder");
    let mut records = vec![
        json!({"type": "session.created", "schema_version": 1, "session_id": id, "depth": 0,
            "cwd": "/work", "model": "first", "provider": "mock", "api": "chat_completions",
            "executor": "none", "servo_version": "0.0.0", "plugins": [],
            "system_prompt_sha256": "abc", "system_prompt_blob": "sha256:abc",
            "reasoning_effort": "low"}),
        json!({"type": "model.changed", "provider": "other", "model": "second",
            "api": "messages"}),
        json!({"type": "reasoning.changed", "reasoning_effort": "high"}),
        json!({"type": "model.request", "turn_id": "turn_1", "req_id": "req_1", "attempt": 1,
            "provider": "other", "api": "messages", "encoder_version": 1, "model": "second",
            "message_ids": [], "params": {}, "system_prompt_sha256": "abc",
            "body_sha256": "def", "body_len": 10}),
        json!({"type": "model.response", "req_id": "req_1", "msg_id": "msg_2", "text": "ok",
            "tool_calls": [], "finish_reason": "stop",
            "usage": {"input_tokens": 10, "output_tokens": 2}, "latency_ms": 1,
            "reply_blob": "sha256:abc", "interrupted": false}),
    ];
    let write = |records: &[serde_json::Value]| {
        let lines = records.iter().enumerate().map(|(index, record)| {
            let mut record = record.clone();
            record["seq"] = json!(index + 1);
            record["ts"] = json!("2026-12-18T10:00:00.000Z");
            format!("{record}\n")
        });
        let log = dir.join(super::super::EVENTS_FILE);
        std::fs::write(log, lines.collect::<String>()).expect("written");
    };
    write(&records);
    let now = store.model_in_use(&id).expect("it is read");
    assert_eq!((&*now.provider, &*now.model), ("other", "second"));
    assert_eq!(now.effort, Some("high".parse().expect("a level")));
    assert_eq!(now.used, Some(10));

    // What the last request came to says nothing of another context.
    records.push(json!({"type": "context.edit", "op": "drop", "msg_ids": ["msg_2"]}));
    write(&records);
    assert_eq!(store.model_in_use(&id).expect("it is read").used, None);

    // A resume that names no level goes on with the one that was chosen.
    records.push(
        json!({"type": "session.resumed", "schema_version": 1, "recovered_events": 0,
        "dropped_bytes": 0, "servo_version": "0.0.0", "system_prompt_sha256": "abc",
        "system_prompt_blob": "sha256:abc"}),
    );
    write(&records);
    let now = store.model_in_use(&id).expect("it is read");
    assert_eq!(now.effort, Some("high".parse().expect("a level")));

    // The model that a reload brought has no levels.
    records.push(
        json!({"type": "session.reloaded", "system_prompt_sha256": "abc",
        "system_prompt_blob": "sha256:abc", "plugins": [], "reasoning_effort_cleared": true}),
    );
    write(&records);
    assert_eq!(store.model_in_use(&id).expect("it is read").effort, None);
}
