//! What a report says of sessions that are deleted.

use serde_json::Value;

use super::*;

/// Write the log `records` as the session `id`, each on a day of its own from the 11th on.
fn stored(store: &SessionStore, id: &str, cwd: &str, forked_at: Option<u64>, records: &[Value]) {
    let mut created = json!({"type": "session.created", "schema_version": 11,
        "session_id": id, "depth": 0, "cwd": cwd, "model": "scenario", "provider": "mock",
        "api": "chat_completions", "executor": "none", "servo_version": "0.0.0", "plugins": [],
        "system_prompt_sha256": "abc", "system_prompt_blob": "sha256:abc"});
    if let Some(seq) = forked_at {
        created["forked_from"] = json!({"session_id": "01SOURCE", "turn": 1, "seq": seq});
    }
    let lines = std::iter::once(&created).chain(records).enumerate();
    let text: String = lines
        .map(|(index, record)| {
            let mut record = record.clone();
            record["seq"] = json!(index + 1);
            record["ts"] = json!(format!("2026-12-{}T10:00:00.000Z", 11 + index / 4));
            format!("{record}\n")
        })
        .collect();
    let dir = store.root().join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(EVENTS_FILE), text).unwrap();
}

fn turn(id: &str) -> Value {
    json!({"type": "turn.started", "turn_id": id})
}

fn finished(id: &str) -> Value {
    json!({"type": "turn.finished", "turn_id": id, "reason": "completed"})
}

fn request(turn: &str, req: &str, attempt: u32) -> Value {
    json!({"type": "model.request", "turn_id": turn, "req_id": req, "attempt": attempt,
        "provider": "mock", "api": "chat_completions", "encoder_version": 1,
        "model": "scenario", "message_ids": [], "params": {}, "system_prompt_sha256": "abc",
        "body_sha256": "def", "body_len": 400, "cache_ttl": "1h"})
}

fn reply(req: &str, usage: Value) -> Value {
    json!({"type": "model.response", "req_id": req, "msg_id": "msg_9", "text": "a secret plan",
        "tool_calls": [], "finish_reason": "stop", "usage": usage, "latency_ms": 1,
        "reply_blob": "sha256:abc", "interrupted": false})
}

fn unfinished(req: &str, purpose: Option<&str>) -> Value {
    let mut record = json!({"type": "model.unfinished", "req_id": req, "provider": "mock",
        "model": "scenario", "usage": {"input_tokens": 100, "output_tokens": 7}});
    if let Some(purpose) = purpose {
        record["purpose"] = json!(purpose);
    }
    record
}

fn beside(purpose: &str) -> Value {
    json!({"type": "model.side_request", "req_id": format!("side_{purpose}"),
        "purpose": purpose, "provider": "mock", "model": "other", "finish_reason": "stop",
        "usage": {"input_tokens": 30, "output_tokens": 3}, "latency_ms": 1})
}

/// One of everything a log can say of a request.
fn everything() -> Vec<Value> {
    vec![
        turn("turn_1"),
        beside("title"),
        request("turn_1", "req_1", 1),
        unfinished("req_1", None),
        request("turn_1", "req_2", 2),
        unfinished("req_2", None),
        request("turn_1", "req_3", 3),
        reply(
            "req_3",
            json!({"input_tokens": 5000, "output_tokens": 50, "cached_tokens": 4000,
                "cache_write_tokens": 500}),
        ),
        request("turn_1", "req_4", 1),
        finished("turn_1"),
        beside("btw"),
        unfinished("side_9", Some("btw")),
        turn("turn_2"),
        beside("compaction"),
        request("turn_2", "req_5", 1),
        unfinished("req_5", None),
        reply("req_5", json!({"input_tokens": 0, "output_tokens": 0})),
        request("turn_2", "req_6", 1),
        reply("req_6", json!({"input_tokens": 0, "output_tokens": 0})),
        finished("turn_2"),
    ]
}

fn json_of(store: &SessionStore, access: Access) -> Value {
    let said = said_to(access, store, &priced_with_cache_rates(), None, None, true);
    assert!(said.warnings.is_empty(), "{:?}", said.warnings);
    serde_json::from_str(&said.stdout).expect("one JSON object")
}

fn delete(store: &SessionStore, id: &str) {
    let locked = store.lock_only(&SessionId::from(id)).expect("the lock");
    let unkept = store.remove(locked).expect("removed");
    assert!(unkept.is_none(), "{unkept:?}");
}

fn deleted(report: &Value) -> [&Value; 2] {
    let scope = &report["scope"];
    [&scope["sessions"], &scope["deleted_sessions"]]
}

fn kept_text(home: &Path) -> String {
    std::fs::read_to_string(kept::path(home)).expect("what is kept")
}

#[test]
fn every_figure_is_the_same_after_a_deletion() {
    let (home, store) = store_with(&[("01STAYS", None)]);
    stored(&store, "01EVERY", "/work", None, &everything());
    // The first turn is the source's, the second its own.
    stored(&store, "01FORK", "/work", Some(11), &everything());

    for access in [Access::Human, Access::AgentBash] {
        let before = json_of(&store, access);
        assert_eq!(deleted(&before), [3, 0]);
        assert_eq!(before["total"]["turns"], 4, "{before}");
        assert_eq!(before["estimated_requests"], 6, "{before}");
        let mut after = {
            let copy = tempfile::tempdir().unwrap();
            let there = SessionStore::new(copy.path());
            store_session(there.root(), "01STAYS", None, "task for 01STAYS");
            stored(&there, "01EVERY", "/work", None, &everything());
            stored(&there, "01FORK", "/work", Some(11), &everything());
            delete(&there, "01EVERY");
            delete(&there, "01FORK");
            json_of(&there, access)
        };
        assert_eq!(deleted(&after), [1, 2]);
        after["scope"] = before["scope"].clone();
        assert_eq!(after, before);
    }

    delete(&store, "01EVERY");
    let text = kept_text(home.path());
    assert_eq!(text.lines().count(), 1);
    for said in ["secret", "msg_", "req_", "scenario\",\"text"] {
        assert!(!text.contains(said), "{said}: {text}");
    }
}

#[test]
fn the_first_line_counts_deleted_sessions_and_one_of_them_cannot_be_asked_for() {
    let (_home, store) = store_with(&[("01AAA", None), ("01BBB", None), ("01CCC", None)]);
    let first = |store: &SessionStore, since| {
        let said = said(store, &priced(), None, since, false).stdout;
        said.lines().next().expect("a line").to_owned()
    };
    assert_eq!(first(&store, None), "Usage across all 3 sessions");
    delete(&store, "01AAA");
    assert_eq!(
        first(&store, None),
        "Usage across all 2 sessions and 1 deleted one"
    );
    delete(&store, "01BBB");
    assert_eq!(
        first(&store, Some("2026-12-01")),
        "Usage across all 1 session and 2 deleted ones since 2026-12-01"
    );
    let refused = gather(&store, Some("01AAA"), None, None);
    assert!(refused.is_err());
}

/// A crash after the line is written leaves the session with it.
#[test]
fn a_session_that_is_still_stored_is_counted_once() {
    let (home, store) = store_with(&[("01AAA", None)]);
    delete(&store, "01AAA");
    let kept = kept_text(home.path());
    store_session(store.root(), "01AAA", None, "task");
    let report = json_of(&store, Access::Human);
    assert_eq!(deleted(&report), [1, 0]);
    assert_eq!(report["total"]["requests"], 1);

    // The deletion is done again, which adds a line.
    delete(&store, "01AAA");
    assert_eq!(kept_text(home.path()), format!("{kept}{kept}"));
    let report = json_of(&store, Access::Human);
    assert_eq!(deleted(&report), [0, 1]);
    assert_eq!(report["total"]["requests"], 1);
}

#[test]
fn a_project_has_its_deleted_sessions_also_from_a_worktree_that_is_gone() {
    let (home, store) = store_with(&[]);
    let root = home.path().canonicalize().unwrap();
    let (shop, other, gone) = (root.join("shop"), root.join("other"), root.join("gone"));
    for checkout in [&shop, &other] {
        std::fs::create_dir_all(checkout.join(".git")).unwrap();
    }
    let text = |path: &Path| path.display().to_string();
    store_session_in(store.root(), "01TOP", None, "one", &text(&shop));
    store_session_in(store.root(), "01AGENT", Some("01TOP"), "two", &text(&gone));
    store_session_in(store.root(), "01OTHER", None, "three", &text(&other));
    store_session_in(store.root(), "01LOST", None, "four", &text(&gone));
    // An agent goes after the session that started it.
    for id in ["01TOP", "01AGENT", "01OTHER", "01LOST"] {
        delete(&store, id);
    }
    let here = |folder: &Path| {
        let asked = Asked {
            session: None,
            inside: None,
            here: Some(folder),
        };
        let said = say(&store, &priced(), asked, None, false, Access::Human).expect("a report");
        said.stdout.lines().next().expect("a line").to_owned()
    };
    assert_eq!(
        here(&shop),
        format!(
            "Usage across 0 sessions and 2 deleted ones in {}",
            text(&shop)
        )
    );
    assert_eq!(
        here(&other),
        format!(
            "Usage across 0 sessions and 1 deleted one in {}",
            text(&other)
        )
    );
}

#[test]
fn what_is_kept_and_does_not_read_is_named_and_the_rest_still_counts() {
    let (home, store) = store_with(&[("01AAA", None), ("01BBB", None)]);
    delete(&store, "01AAA");
    let text = kept_text(home.path());
    std::fs::write(kept::path(home.path()), format!("nonsense\n{text}")).unwrap();

    let said = said(&store, &priced(), None, None, true);
    let report: Value = serde_json::from_str(&said.stdout).expect("one JSON object");
    assert_eq!(deleted(&report), [1, 1]);
    assert_eq!(report["skipped_sessions"][0]["id"], "usage/kept.jsonl");
    let [warning] = said.warnings.as_slice() else {
        panic!("{:?}", said.warnings);
    };
    assert_eq!(
        warning.message,
        "what some deleted sessions used could not be read and is not counted, in \
         usage/kept.jsonl: line 1 is broken, or from a newer Servo"
    );
}
