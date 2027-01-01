use serde_json::json;
use servo_agent_plugin_sdk::protocol::MIN_EVENT_SCHEMA_VERSION;

use super::fixtures::{Log, created_record, fork_through, request_record};
use super::*;

fn usage(input_tokens: u64, output_tokens: u64) -> Option<Usage> {
    Some(Usage::new(input_tokens, output_tokens, None, None))
}

#[test]
fn a_request_and_its_reply_make_one_record_with_the_usage_the_reply_reported() {
    let ledger = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply("req_1", 120, 30)
        .finished("turn_1")
        .parsed()
        .unwrap();

    assert_eq!(
        ledger.requests,
        [RequestRecord {
            turn_id: Some(TurnId::from("turn_1")),
            req_id: ReqId::from("req_1"),
            purpose: None,
            at: Some("2026-12-18T10:00:00.000Z".to_owned()),
            provider: "openai".to_owned(),
            model: "gpt-5".to_owned(),
            day: "2026-12-18".to_owned(),
            usage: usage(120, 30),
            cache_ttl: None,
            estimated: false,
        }]
    );
}

#[test]
fn rounds_are_kept_in_the_order_they_were_sent_across_turns_and_days() {
    let ledger = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply("req_1", 10, 1)
        .push(request_record("turn_1", "req_2", 1, "openai", "gpt-5-mini"))
        .reply("req_2", 20, 2)
        .finished("turn_1")
        .turn("turn_2")
        .push({
            let mut record = request_record("turn_2", "req_3", 1, "local", "qwen");
            record["ts"] = json!("2026-12-19T00:00:01.250Z");
            record
        })
        .reply("req_3", 30, 3)
        .parsed()
        .unwrap();

    let seen: Vec<_> = ledger
        .requests
        .iter()
        .map(|r| {
            (
                r.turn_id.as_ref().map_or("", TurnId::as_str),
                r.req_id.as_str(),
                r.model.as_str(),
                r.day.as_str(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("turn_1", "req_1", "gpt-5", "2026-12-18"),
            ("turn_1", "req_2", "gpt-5-mini", "2026-12-18"),
            ("turn_2", "req_3", "qwen", "2026-12-19"),
        ]
    );
    assert_eq!(ledger.requests[2].provider, "local");
}

#[test]
fn a_request_that_never_got_a_reply_has_no_usage() {
    let ledger = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .push(
            json!({"type": "model.error", "req_id": "req_1", "error_kind": "timeout",
                "message": "slow"}),
        )
        .parsed()
        .unwrap();
    assert_eq!(ledger.requests.len(), 1);
    assert_eq!(ledger.requests[0].usage, None);
}

/// Core mints a new `req_id` for each attempt, so counting distinct ids would
/// count a retry as a second request, and the reply arrives under the id of the
/// attempt that worked.
#[test]
fn a_retried_round_is_one_request_and_its_reply_finds_it_under_the_last_attempt() {
    let ledger = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .push(
            json!({"type": "model.retry", "req_id": "req_1", "attempt": 1,
                "error_kind": "http_status", "status": 503, "retry_in_ms": 500}),
        )
        .request("turn_1", "req_2", 2)
        .reply("req_2", 70, 7)
        .parsed()
        .unwrap();

    assert_eq!(ledger.requests.len(), 1);
    assert_eq!(
        ledger.requests[0].req_id,
        ReqId::from("req_1"),
        "the round's first id"
    );
    assert_eq!(ledger.requests[0].usage, usage(70, 7));
}

#[test]
fn a_first_attempt_after_a_retried_round_is_a_new_request() {
    let ledger = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .request("turn_1", "req_2", 2)
        .reply("req_2", 1, 1)
        .request("turn_1", "req_3", 1)
        .reply("req_3", 2, 2)
        .parsed()
        .unwrap();
    assert_eq!(ledger.requests.len(), 2);
    assert_eq!(ledger.requests[1].usage, usage(2, 2));
}

#[test]
fn a_log_from_a_newer_schema_is_refused_as_newer() {
    let mut created = created_record(None);
    created["schema_version"] = json!(EVENT_SCHEMA_VERSION + 1);
    created["servo_version"] = json!("9.9.9");
    let error = Log::default().push(created).parsed().unwrap_err();
    assert!(matches!(
        error,
        LedgerError::NewerLog {
            schema_version,
            written_by: Some(ref by),
        } if schema_version == EVENT_SCHEMA_VERSION + 1 && by == "9.9.9"
    ));
    let text = error.to_string();
    assert!(text.contains("newer Servo"), "{text}");
    assert!(text.contains("9.9.9"), "{text}");
}

#[test]
fn a_log_from_an_unsupported_older_schema_is_a_line_error() {
    let mut created = created_record(None);
    created["schema_version"] = json!(MIN_EVENT_SCHEMA_VERSION - 1);
    let error = Log::default().push(created).parsed().unwrap_err();
    assert!(matches!(
        error,
        LedgerError::Line { line: 1, ref reason }
        if reason.contains("unsupported event schema version")
    ));
}

#[test]
fn a_log_with_no_requests_is_an_empty_ledger() {
    for log in [
        Log::default(),
        Log::default().created().turn("turn_1").finished("turn_1"),
    ] {
        assert_eq!(log.parsed().unwrap(), Ledger::default());
    }
}

#[test]
fn unknown_and_unused_event_types_are_ignored_so_an_additive_log_still_reads() {
    let ledger = Log::default()
        .created()
        .push(json!({"type": "something.newer", "weird": [1, {"x": null}]}))
        .push(json!({"type": "plugin.event", "plugin": "x", "kind": "k", "data": {}}))
        .push(json!({"no_type": true}))
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .push(json!({"type": "model.delta", "req_id": "req_1", "text": "hi"}))
        .reply("req_1", 5, 5)
        .parsed()
        .unwrap();
    assert_eq!(ledger.requests.len(), 1);
    assert_eq!(ledger.requests[0].usage, usage(5, 5));
}

#[test]
fn a_torn_last_line_is_ignored_and_what_precedes_it_counts() {
    let log = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply("req_1", 5, 5);
    let mut text = log.text();
    text.push_str("{\"type\":\"model.request\",\"turn_id\":\"turn_1\",\"req_id\":\"re");

    let ledger = parse(text.as_bytes()).unwrap();

    assert_eq!(ledger.requests.len(), 1);
    assert_eq!(ledger.requests[0].usage, usage(5, 5));
}

#[test]
fn a_tail_torn_inside_a_multibyte_character_is_still_only_a_torn_tail() {
    let log = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1);
    let mut bytes = log.text().into_bytes();
    // The first byte of a two-byte character: not valid UTF-8 on its own.
    bytes.extend_from_slice(b"{\"type\":\"user.message\",\"text\":\"caf\xC3");

    assert_eq!(parse(&bytes).unwrap().requests.len(), 1);
}

#[test]
fn an_unparsable_line_in_the_middle_is_an_error_naming_its_line() {
    let mut text = Log::default().created().turn("turn_1").text();
    text.push_str("{not json}\n");
    text.push_str(&Log::default().request("turn_1", "req_1", 1).text());

    let error = parse(text.as_bytes()).unwrap_err();

    assert!(
        matches!(error, LedgerError::Line { line: 3, .. }),
        "{error}"
    );
    assert!(error.to_string().starts_with("line 3: "), "{error}");
    assert!(!error.is_missing());
}

#[test]
fn a_complete_line_of_a_known_type_that_lacks_a_field_is_an_error() {
    let log = Log::default().created().turn("turn_1").push(json!({
        "type": "model.request", "turn_id": "turn_1", "req_id": "req_1", "attempt": 1
    }));
    let error = log.parsed().unwrap_err();
    assert!(
        matches!(error, LedgerError::Line { line: 3, .. }),
        "{error}"
    );
}

#[test]
fn an_explicit_timestamp_without_a_utc_day_is_an_error() {
    for ts in [json!("yesterday"), json!(""), json!("2026-12-1"), json!(5)] {
        let mut record = request_record("turn_1", "req_1", 1, "openai", "gpt-5");
        record["ts"] = ts.clone();
        let error = Log::default().created().push(record).parsed().unwrap_err();
        assert!(
            matches!(error, LedgerError::Line { line: 2, .. }),
            "{ts}: {error}"
        );
    }
}

#[test]
fn a_request_without_a_timestamp_uses_the_event_around_it_for_its_report_day() {
    let mut log = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply("req_1", 5, 5);
    log.0[1]["ts"] = json!("2026-12-17T23:59:59.000Z");
    log.0[2].as_object_mut().unwrap().remove("ts");
    log.0[3]["ts"] = json!("2026-12-18T00:00:01.000Z");
    assert_eq!(log.parsed().unwrap().requests[0].day, "2026-12-18");

    let mut log = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1);
    log.0[1]["ts"] = json!("2026-12-17T23:59:59.000Z");
    log.0[2].as_object_mut().unwrap().remove("ts");
    assert_eq!(log.parsed().unwrap().requests[0].day, "2026-12-17");
}

#[test]
fn a_request_with_no_timestamp_anywhere_fails_closed() {
    let mut log = Log::default();
    log.0
        .push(request_record("turn_1", "req_1", 1, "openai", "gpt-5"));
    let error = log.parsed().unwrap_err();
    assert!(
        matches!(error, LedgerError::Line { line: 1, .. }),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .contains("the request has no UTC timestamp"),
        "{error}"
    );
}

#[test]
fn a_request_without_a_timestamp_does_not_borrow_one_from_a_later_resume() {
    let mut log = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .push(json!({"type": "session.resumed"}));
    for record in &mut log.0[..3] {
        record.as_object_mut().unwrap().remove("ts");
    }
    log.0[3]["ts"] = json!("2026-12-18T10:00:00.000Z");
    let error = log.parsed().unwrap_err();
    assert!(
        matches!(error, LedgerError::Line { line: 3, .. }),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .contains("the request has no UTC timestamp"),
        "{error}"
    );
}

/// The store's rule: a record is committed once its newline is written, and
/// nothing after the last newline is trustworthy, whether or not it parses.
#[test]
fn a_final_record_with_no_newline_is_not_committed_even_when_it_parses() {
    let mut text = Log::default().created().turn("turn_1").text();
    text.push_str(
        Log::default()
            .request("turn_1", "req_1", 1)
            .text()
            .trim_end_matches('\n'),
    );

    assert_eq!(parse(text.as_bytes()).unwrap().requests.len(), 0);

    // The same record, once its newline is written, is a request.
    text.push('\n');
    assert_eq!(parse(text.as_bytes()).unwrap().requests.len(), 1);
}

#[test]
fn an_uncommitted_reply_leaves_its_request_with_no_usage() {
    let log = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply("req_1", 8, 2);
    let text = log.text();

    let ledger = parse(text.trim_end_matches('\n').as_bytes()).unwrap();

    assert_eq!(ledger.requests.len(), 1);
    assert_eq!(ledger.requests[0].usage, None);
}

/// No crash writes a newline after half a record, so a complete line that does
/// not parse is corruption wherever it sits, the last line included: dropping
/// it would be dropping what the store itself refuses to open.
#[test]
fn a_complete_last_line_that_does_not_parse_is_an_error_like_any_other() {
    let mut text = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .text();
    text.push_str("{not json}\n");

    let error = parse(text.as_bytes()).unwrap_err();

    assert!(
        matches!(error, LedgerError::Line { line: 4, .. }),
        "{error}"
    );
}

#[test]
fn a_blank_complete_line_is_not_a_record_so_it_is_an_error_too() {
    let mut text = Log::default().created().turn("turn_1").text();
    text.push('\n');
    text.push_str(&Log::default().request("turn_1", "req_1", 1).text());

    let error = parse(text.as_bytes()).unwrap_err();

    assert!(
        matches!(error, LedgerError::Line { line: 3, .. }),
        "{error}"
    );
}

#[test]
fn a_crlf_line_ending_is_still_a_committed_record() {
    let log = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1);
    let text = log.text().replace('\n', "\r\n");

    assert_eq!(parse(text.as_bytes()).unwrap().requests.len(), 1);
}

/// The source's requests were not sent by the session that copied them, so they
/// are not its spend; what it sends after the cut is.
#[test]
fn a_forks_copied_prefix_is_not_its_own_spend() {
    let source = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply("req_1", 900, 100)
        .finished("turn_1")
        .turn("turn_2")
        .request("turn_2", "req_2", 1)
        .reply("req_2", 5_000, 500)
        .finished("turn_2");
    // Cut at the end of turn 1: the first five records, the last of them seq 5.
    let fork = fork_through(&source, 5)
        .turn("turn_3")
        .request("turn_3", "req_3", 1)
        .reply("req_3", 40, 4)
        .finished("turn_3");
    assert_eq!(
        fork.0[5]["seq"],
        json!(6),
        "the fork's own records continue the seq"
    );

    let ledger = fork.parsed().unwrap();

    let ids: Vec<&str> = ledger.requests.iter().map(|r| r.req_id.as_str()).collect();
    assert_eq!(ids, ["req_3"], "only what the fork sent after the cut");
    assert_eq!(ledger.requests[0].usage, usage(40, 4));
    // The source itself, read whole, counts both of its own requests.
    assert_eq!(source.parsed().unwrap().requests.len(), 2);
}

/// A fork of a fork copies the first fork's own requests too, and none of them
/// are the second fork's.
#[test]
fn a_fork_of_a_fork_skips_everything_it_copied_including_the_first_forks_own_requests() {
    let source = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply("req_1", 1, 1)
        .finished("turn_1");
    let first = fork_through(&source, 5)
        .turn("turn_2")
        .request("turn_2", "req_2", 1)
        .reply("req_2", 2, 2)
        .finished("turn_2");
    let second = fork_through(&first, 9)
        .turn("turn_3")
        .request("turn_3", "req_3", 1);

    let ids: Vec<String> = second
        .parsed()
        .unwrap()
        .requests
        .iter()
        .map(|r| r.req_id.to_string())
        .collect();

    assert_eq!(ids, ["req_3"]);
}

#[test]
fn a_fork_cut_right_after_its_session_created_skips_only_that_record() {
    let from = json!({"session_id": "sess_src", "turn": 1, "seq": 1});
    let ledger = Log::default()
        .push(created_record(Some(from)))
        .turn("turn_9")
        .request("turn_9", "req_9", 1)
        .parsed()
        .unwrap();
    assert_eq!(ledger.requests.len(), 1);
}

#[test]
fn a_log_that_is_not_a_fork_skips_nothing() {
    let ledger = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .parsed()
        .unwrap();
    assert_eq!(ledger.requests.len(), 1);
}

#[test]
fn a_sessions_log_is_events_jsonl_in_its_directory_under_the_servo_homes_sessions() {
    assert_eq!(
        log_path(Path::new("/home/u/.servo"), "01JABC"),
        Path::new("/home/u/.servo/sessions/01JABC/events.jsonl")
    );
}

#[test]
fn reading_a_file_that_is_not_there_reports_it_as_missing() {
    let dir = tempfile::tempdir().unwrap();
    let error = read(&dir.path().join("events.jsonl")).unwrap_err();
    assert!(error.is_missing(), "{error}");
}

#[test]
fn reading_a_path_that_cannot_be_read_is_an_error_that_is_not_missing() {
    let dir = tempfile::tempdir().unwrap();
    let error = read(dir.path()).unwrap_err();
    assert!(matches!(error, LedgerError::Io(_)), "{error}");
    assert!(!error.is_missing(), "{error}");
}

#[test]
fn a_file_on_disk_is_read_like_the_bytes_it_holds() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    let log = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .reply("req_1", 8, 2);
    std::fs::write(&path, log.text()).unwrap();

    let ledger = read(&path).unwrap();

    assert_eq!(ledger, log.parsed().unwrap());
    assert_eq!(ledger.requests.len(), 1);
}

/// The store opens a log without following a link, so a link in its place is not
/// a log to read: a link to another session's log would otherwise count that
/// session twice.
#[cfg(unix)]
#[test]
fn a_log_that_is_a_symbolic_link_is_refused_and_is_not_missing() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("other-session.jsonl");
    std::fs::write(&real, Log::default().created().text()).unwrap();
    let link = dir.path().join("events.jsonl");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    let error = read(&link).unwrap_err();

    assert!(error.to_string().contains("symbolic link"), "{error}");
    assert!(!error.is_missing(), "{error}");
}

/// A link whose target is gone is still a link, not a session with no log yet.
#[cfg(unix)]
#[test]
fn a_dangling_symbolic_link_is_refused_too_and_not_taken_for_a_missing_log() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("events.jsonl");
    std::os::unix::fs::symlink(dir.path().join("nowhere"), &link).unwrap();

    let error = read(&link).unwrap_err();

    assert!(error.to_string().contains("symbolic link"), "{error}");
    assert!(!error.is_missing(), "{error}");
}

/// Only the log itself is held to this: the directories above it may be links, as
/// a servo home reached through one is.
#[cfg(unix)]
#[test]
fn a_log_reached_through_a_linked_directory_still_reads() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::write(
        real.join("events.jsonl"),
        Log::default().created().turn("turn_1").text(),
    )
    .unwrap();
    let linked = dir.path().join("linked");
    std::os::unix::fs::symlink(&real, &linked).unwrap();

    assert!(read(&linked.join("events.jsonl")).is_ok());
}

/// A compaction summary spends tokens and is no turn, and it does not hide a retry
/// of the round it landed beside.
#[test]
fn a_side_request_is_counted_with_its_usage_and_no_turn() {
    let ledger = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .side("side_1", 900, 40)
        .request("turn_1", "req_2", 2)
        .reply("req_2", 100, 10)
        .parsed()
        .expect("a readable log");

    let [round, side] = &ledger.requests[..] else {
        panic!("one round and one side request: {:?}", ledger.requests);
    };
    assert_eq!(round.usage.unwrap().input_tokens, 100);
    assert_eq!(side.turn_id, None);
    assert_eq!(side.model, "gpt-5-mini");
    assert_eq!(side.day, "2026-12-18");
    assert_eq!(side.usage.unwrap().input_tokens, 900);

    let tally =
        crate::usage::Tally::from_ledger(&ledger, &servo_agent_plugin_sdk::PriceTable::default());
    assert_eq!((tally.turns(), tally.requests()), (1, 2));
    assert_eq!((tally.input_tokens(), tally.output_tokens()), (1000, 50));
}

/// What a review of a command used counts, and the review is no request of the
/// session's own work.
#[test]
fn a_review_is_counted_with_its_usage_and_not_as_a_request() {
    let mut review = Log::default().side("side_1", 900, 40).0.remove(0);
    review["purpose"] = serde_json::json!(servo_agent_plugin_sdk::REVIEW_PURPOSE);
    let ledger = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .push(review)
        .reply("req_1", 100, 10)
        .parsed()
        .expect("a readable log");

    let tally =
        crate::usage::Tally::from_ledger(&ledger, &servo_agent_plugin_sdk::PriceTable::default());
    assert_eq!((tally.turns(), tally.requests()), (1, 1));
    assert_eq!((tally.input_tokens(), tally.output_tokens()), (1000, 50));
}

#[test]
fn a_side_request_with_an_unreadable_time_is_refused_like_any_other() {
    let mut record = Log::default().created().side("side_1", 1, 1).0.remove(1);
    record["ts"] = serde_json::json!("yesterday");

    let error = Log::default().created().push(record).parsed().unwrap_err();

    assert!(error.to_string().contains("no UTC timestamp"), "{error}");
}

fn cut_off(req_id: &str, purpose: Option<&str>, input: u64, output: u64) -> serde_json::Value {
    let mut record = json!({"type": "model.unfinished", "req_id": req_id, "provider": "openai",
        "model": "gpt-5", "usage": {"input_tokens": input, "output_tokens": output}});
    if let Some(purpose) = purpose {
        record["purpose"] = json!(purpose);
    }
    record
}

/// Whether a record has a turn, whether it counts as a request, and its tokens in and out.
type Told = (bool, bool, Option<(u64, u64)>);

fn told(ledger: &Ledger) -> Vec<Told> {
    let told = ledger.requests.iter().map(|record| {
        let used = record.usage.map(|it| (it.input_tokens, it.output_tokens));
        (record.turn_id.is_some(), record.counted(), used)
    });
    told.collect()
}

#[test]
fn a_try_that_was_cut_off_is_beside_its_round_and_no_request() {
    let ledger = Log::default()
        .created()
        .turn("turn_1")
        .request("turn_1", "req_1", 1)
        .push(cut_off("req_1", None, 50, 3))
        .request("turn_1", "req_2", 2)
        .push(cut_off("req_2", None, 60, 0))
        .request("turn_1", "req_3", 3)
        .reply("req_3", 70, 7)
        .parsed()
        .unwrap();
    assert_eq!(
        told(&ledger),
        [
            (true, true, Some((70, 7))),
            (true, false, Some((50, 3))),
            (true, false, Some((60, 0))),
        ]
    );
}

/// The record of the reply and the one of the estimate can come in either order.
#[test]
fn an_interrupted_reply_with_an_estimate_is_not_one_that_reported_nothing() {
    let begun = || Log::default().created().request("turn_1", "req_1", 1);
    let logs = [
        begun()
            .push(cut_off("req_1", None, 50, 3))
            .reply("req_1", 0, 0),
        begun()
            .reply("req_1", 0, 0)
            .push(cut_off("req_1", None, 50, 3)),
    ];
    for log in logs {
        let expected = [(true, true, None), (true, false, Some((50, 3)))];
        assert_eq!(told(&log.parsed().unwrap()), expected);
    }
}

#[test]
fn titles_side_questions_and_what_was_cut_off_of_them_are_no_requests() {
    let side = |purpose: &str| {
        json!({"type": "model.side_request", "req_id": "side_1", "purpose": purpose,
            "provider": "openai", "model": "gpt-5", "finish_reason": "stop",
            "usage": {"input_tokens": 5, "output_tokens": 1}, "latency_ms": 1})
    };
    let ledger = Log::default()
        .created()
        .push(side("title"))
        .push(side("btw"))
        .push(cut_off("side_2", Some("btw"), 9, 0))
        .parsed()
        .unwrap();
    let used = [Some((5, 1)), Some((5, 1)), Some((9, 0))];
    assert_eq!(told(&ledger), used.map(|used| (false, false, used)));
}
