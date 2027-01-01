//! A report over saved usage matches one read from the whole log.

use std::fs;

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
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(EVENTS_FILE), text).unwrap();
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
fn rich() -> Vec<Value> {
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

/// A log with a resume partway through, on later days.
fn resumed() -> Vec<Value> {
    vec![
        turn("turn_1"),
        request("turn_1", "req_1", 1),
        reply(
            "req_1",
            json!({"input_tokens": 900, "output_tokens": 40, "cached_tokens": 200}),
        ),
        finished("turn_1"),
        json!({"type": "session.resumed", "schema_version": 11, "recovered_events": 5,
            "dropped_bytes": 0, "servo_version": "0.0.0", "system_prompt_sha256": "abc",
            "system_prompt_blob": "sha256:abc"}),
        turn("turn_2"),
        request("turn_2", "req_2", 1),
        unfinished("req_2", None),
        request("turn_2", "req_3", 2),
        reply(
            "req_3",
            json!({"input_tokens": 1200, "output_tokens": 70, "cached_tokens": 800,
                "cache_write_tokens": 100}),
        ),
        finished("turn_2"),
    ]
}

fn priced_differently() -> PriceTable {
    PriceTable::new().with_model(
        "mock",
        "scenario",
        Pricing::new(Rates::per_mtok(50.0, 200.0, Some(5.0), Some(90.0)).unwrap()),
    )
}

fn next_seq(text: &str) -> u64 {
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|record| record["seq"].as_u64())
        .max()
        .unwrap_or(0)
        + 1
}

fn every_id(store: &SessionStore) -> Vec<servo_agent_plugin_sdk::SessionId> {
    let mut ids: Vec<_> = fs::read_dir(store.root())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .map(servo_agent_plugin_sdk::SessionId::from)
        .collect();
    ids.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    ids
}

fn save_all(store: &SessionStore) {
    // A real session that closed has a meta.json beside its log; make one so a
    // listing does not have to parse the log for a title.
    for id in every_id(store) {
        let _ = store.open(&id).expect("a valid session opens");
    }
    for id in every_id(store) {
        store.save_usage_if_closed(&id).expect("saved");
    }
}

fn remove_saved(store: &SessionStore) {
    for id in every_id(store) {
        let _ = fs::remove_file(
            store
                .dir(&id)
                .unwrap()
                .join(servo_agent_plugin_sdk::SESSION_USAGE_FILE),
        );
    }
}

fn saved_count(store: &SessionStore) -> usize {
    every_id(store)
        .into_iter()
        .filter(|id| {
            store
                .dir(id)
                .unwrap()
                .join(servo_agent_plugin_sdk::SESSION_USAGE_FILE)
                .exists()
        })
        .count()
}

/// The report as text and JSON for several prices, scopes, dates, and readers.
fn outputs(store: &SessionStore) -> Vec<(String, Vec<String>)> {
    let cases = [
        (priced_with_cache_rates(), Access::Human, None, None, false),
        (priced_with_cache_rates(), Access::Human, None, None, true),
        (PriceTable::new(), Access::Human, None, None, true),
        (
            priced_differently(),
            Access::Human,
            None,
            Some("2026-12-12"),
            true,
        ),
        (
            priced_with_cache_rates(),
            Access::AgentBash,
            None,
            None,
            true,
        ),
        (
            priced_with_cache_rates(),
            Access::Human,
            Some("01EVERY"),
            None,
            true,
        ),
        (
            priced_with_cache_rates(),
            Access::Human,
            Some("01FORK"),
            None,
            false,
        ),
        (
            priced_differently(),
            Access::Human,
            Some("01RESUMED"),
            Some("2026-12-13"),
            true,
        ),
    ];
    cases
        .into_iter()
        .map(|(prices, access, requested, since, json)| {
            let said = said_to(access, store, &prices, requested, since, json);
            let warnings = said
                .warnings
                .into_iter()
                .map(|warning| warning.message)
                .collect();
            (said.stdout, warnings)
        })
        .collect()
}

fn fixtures(store: &SessionStore) {
    store_session(store.root(), "01STAYS", None, "task for 01STAYS");
    stored(store, "01EVERY", "/work", None, &rich());
    stored(store, "01FORK", "/work", Some(11), &rich());
    stored(store, "01RESUMED", "/work", None, &resumed());
}

#[test]
fn every_figure_is_the_same_from_saved_usage_as_from_the_log() {
    let (_home, store) = store_with(&[]);
    fixtures(&store);

    let log_only = outputs(&store);
    save_all(&store);
    assert_eq!(saved_count(&store), 4, "every session saved its own usage");
    let from_saved = outputs(&store);
    assert_eq!(from_saved, log_only);

    // Opening a session whose log has not changed keeps its summary, and the report
    // still agrees.
    store
        .open(&servo_agent_plugin_sdk::SessionId::from("01EVERY"))
        .unwrap();
    let dir = store.root().join("01EVERY");
    assert!(
        servo_agent_plugin_sdk::usage_file::read_for(&dir, &dir.join(EVENTS_FILE)).is_some(),
        "opening a session keeps the summary that describes its log"
    );
    assert_eq!(outputs(&store)[0], log_only[0]);
}

#[test]
fn saved_usage_is_used_without_reading_the_log() {
    let (_home, store) = store_with(&[]);
    fixtures(&store);
    save_all(&store);
    let expected = outputs(&store);

    // The log keeps its length and time but can no longer be read: a report that
    // succeeds did not read it.
    let log = store.root().join("01EVERY").join(EVENTS_FILE);
    let meta = fs::metadata(&log).unwrap();
    let modified = meta.modified().unwrap();
    let len = meta.len();
    fs::write(&log, vec![b'x'; usize::try_from(len).unwrap()]).unwrap();
    let file = fs::File::options().write(true).open(&log).unwrap();
    file.set_modified(modified).unwrap();
    drop(file);
    assert_eq!(outputs(&store), expected);
}

#[test]
fn a_saved_summary_of_an_older_log_is_not_used() {
    let (_home, store) = store_with(&[]);
    fixtures(&store);
    save_all(&store);

    // As after a resume that crashed before it closed: a new request is in the log.
    let log = store.root().join("01EVERY").join(EVENTS_FILE);
    let mut text = fs::read_to_string(&log).unwrap();
    let next = self::next_seq(&text);
    for (offset, record) in [
        turn("turn_3"),
        request("turn_3", "req_9", 1),
        reply("req_9", json!({"input_tokens": 700, "output_tokens": 70})),
        finished("turn_3"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut record = record;
        record["seq"] = json!(next + offset as u64);
        record["ts"] = json!("2026-12-20T10:00:00.000Z");
        text.push_str(&format!("{record}\n"));
    }
    fs::write(&log, text).unwrap();

    // The stale summary does not describe the log any more, so the report reads it.
    let from_stale = outputs(&store);
    remove_saved(&store);
    let from_log = outputs(&store);
    assert_eq!(from_stale, from_log);

    // Closing the session again saves the new log's usage, which agrees too.
    save_all(&store);
    assert_eq!(outputs(&store), from_log);
}

#[test]
fn a_break_in_saved_usage_falls_back_to_the_log() {
    let (_home, store) = store_with(&[]);
    fixtures(&store);
    save_all(&store);
    let expected = outputs(&store);

    let path = store
        .root()
        .join("01EVERY")
        .join(servo_agent_plugin_sdk::SESSION_USAGE_FILE);
    fs::write(&path, b"not json").unwrap();
    assert_eq!(outputs(&store), expected);
    let text = fs::read_to_string(&path);
    if text.is_ok() {
        fs::write(&path, br#"{"v":99}"#).unwrap();
        assert_eq!(outputs(&store), expected);
    }
}

#[test]
fn usage_stays_the_same_after_a_session_is_deleted() {
    let (_home, store) = store_with(&[]);
    fixtures(&store);
    let cases = || -> Vec<Value> {
        let cases = [
            (priced_with_cache_rates(), Access::Human, None),
            (priced_with_cache_rates(), Access::AgentBash, None),
            (priced_differently(), Access::Human, Some("2026-12-12")),
        ];
        cases
            .into_iter()
            .map(|(prices, access, since)| {
                serde_json::from_str(&said_to(access, &store, &prices, None, since, true).stdout)
                    .unwrap()
            })
            .collect()
    };

    save_all(&store);
    let before = cases();
    remove_saved(&store);
    assert_eq!(cases(), before, "saved usage agrees with the full logs");

    // Leave the saved usage in place for the deletion itself.
    save_all(&store);
    for id in ["01EVERY", "01FORK", "01RESUMED"] {
        let locked = store
            .lock_only(&servo_agent_plugin_sdk::SessionId::from(id))
            .unwrap();
        assert!(store.remove(locked).unwrap().is_none());
    }
    let after = cases();
    for (after, before) in after.iter().zip(&before) {
        let mut after = after.clone();
        after["scope"] = before["scope"].clone();
        assert_eq!(&after, before);
    }
}

#[test]
fn the_first_report_leaves_saved_usage_for_the_next() {
    let (_home, store) = store_with(&[]);
    fixtures(&store);
    assert_eq!(saved_count(&store), 0);

    let first = outputs(&store);
    assert_eq!(
        saved_count(&store),
        4,
        "the first report saved each session"
    );

    let second = outputs(&store);
    assert_eq!(second, first);
    assert_eq!(saved_count(&store), 4);
}

#[test]
fn a_report_leaves_no_summary_for_an_open_session_until_it_closes() {
    let (_home, store) = store_with(&[]);
    fixtures(&store);
    let id = servo_agent_plugin_sdk::SessionId::from("01EVERY");
    let held = store.lock_only(&id).unwrap();

    let first = said(&store, &priced(), None, None, true).stdout;
    let dir = store.root().join("01EVERY");
    assert!(
        !dir.join(servo_agent_plugin_sdk::SESSION_USAGE_FILE)
            .exists()
    );
    drop(held);

    let second = said(&store, &priced(), None, None, true).stdout;
    assert_eq!(second, first);
    assert!(servo_agent_plugin_sdk::usage_file::read_for(&dir, &dir.join(EVENTS_FILE)).is_some());
}

#[test]
fn a_report_still_prints_when_the_summary_cannot_be_written() {
    let (_home, store) = store_with(&[]);
    stored(&store, "01EVERY", "/work", None, &rich());
    // A directory in place of the lock makes taking it fail.
    fs::create_dir(
        store
            .root()
            .join("01EVERY")
            .join(servo_agent_plugin_sdk::LOCK_FILE),
    )
    .unwrap();

    let said = said(&store, &priced_with_cache_rates(), None, None, true);

    assert!(said.warnings.is_empty(), "{:?}", said.warnings);
    let report: Value = serde_json::from_str(&said.stdout).unwrap();
    assert!(report["total"]["requests"].as_u64().unwrap() > 0);
    assert!(
        !store
            .root()
            .join("01EVERY")
            .join(servo_agent_plugin_sdk::SESSION_USAGE_FILE)
            .exists()
    );
}

#[test]
fn two_reports_over_a_killed_session_agree() {
    let (_home, store) = store_with(&[]);
    stored(
        &store,
        "01KILL",
        "/work",
        None,
        &[turn("turn_1"), request("turn_1", "req_1", 1)],
    );

    let first = said(&store, &priced(), None, None, true).stdout;
    let dir = store.root().join("01KILL");
    let saved = servo_agent_plugin_sdk::usage_file::read_for(&dir, &dir.join(EVENTS_FILE))
        .expect("the report left a summary");
    assert_eq!(saved.requests.len(), 1);
    assert!(!saved.requests[0].estimated);

    let second = said(&store, &priced(), None, None, true).stdout;
    assert_eq!(second, first);
    let report: Value = serde_json::from_str(&second).unwrap();
    assert_eq!(report["estimated_requests"], 0);
}

#[test]
fn the_first_report_leaves_an_empty_summary_for_a_session_that_sent_nothing() {
    let (_home, store) = store_with(&[]);
    stored(&store, "01EMPTY", "/work", None, &[]);

    let first = said(&store, &priced(), None, None, true).stdout;
    let dir = store.root().join("01EMPTY");
    let saved = servo_agent_plugin_sdk::usage_file::read_for(&dir, &dir.join(EVENTS_FILE))
        .expect("the first report saved an empty summary");
    assert!(saved.requests.is_empty());
    assert_eq!(said(&store, &priced(), None, None, true).stdout, first);
}
