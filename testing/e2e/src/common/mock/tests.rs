use std::time::Duration;

use axum::http::HeaderMap;

use super::Assert;

use super::{Reply, Script, Value, answer, expand_dates, http_date, json, respond, was_told};

fn body_of(response: axum::response::Response) -> String {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    let bytes = runtime
        .block_on(axum::body::to_bytes(response.into_body(), usize::MAX))
        .expect("the body");
    String::from_utf8(bytes.to_vec()).expect("utf-8")
}

fn chunks(body: &str) -> Vec<serde_json::Value> {
    body.lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter_map(|data| serde_json::from_str(data).ok())
        .collect()
}

fn served() -> super::super::scenario::Served {
    super::super::scenario::Served {
        model: Some("other-model".to_owned()),
        system_fingerprint: Some("fp_1".to_owned()),
        service_tier: Some("default".to_owned()),
    }
}

#[test]
fn a_failure_with_no_body_of_its_own_says_scenario_failure() {
    let reply = Reply {
        status: Some(500),
        ..Reply::default()
    };
    let body = body_of(respond(&reply, false, answer));
    assert_eq!(body, r#"{"error":{"message":"scenario failure"}}"#);
}

#[test]
fn a_failure_carries_the_error_body_and_headers_the_scenario_names() {
    let reply = Reply {
        status: Some(429),
        error_body: Some(serde_json::json!({"error": {"code": "insufficient_quota"}})),
        headers: [("retry-after-ms".to_owned(), "1500".to_owned())].into(),
        ..Reply::default()
    };
    let response = respond(&reply, false, answer);
    assert_eq!(response.status(), 429);
    assert_eq!(response.headers()["retry-after-ms"], "1500");
    assert_eq!(
        body_of(response),
        r#"{"error":{"code":"insufficient_quota"}}"#
    );
}

#[test]
fn a_whole_reply_carries_a_refusal_the_ending_and_the_served_fields() {
    let reply = Reply {
        refusal: Some("I cannot help".to_owned()),
        finish_reason: Some("content_filter".to_owned()),
        served: Some(served()),
        headers: [("x-extra".to_owned(), "yes".to_owned())].into(),
        ..Reply::default()
    };
    let response = respond(&reply, false, answer);
    assert_eq!(response.headers()["x-extra"], "yes");
    let body: serde_json::Value = serde_json::from_str(&body_of(response)).expect("json");
    assert_eq!(body["choices"][0]["message"]["refusal"], "I cannot help");
    assert!(body["choices"][0]["message"]["content"].is_null(), "{body}");
    assert_eq!(body["choices"][0]["finish_reason"], "content_filter");
    assert_eq!(body["model"], "other-model");
    assert_eq!(body["system_fingerprint"], "fp_1");
    assert_eq!(body["service_tier"], "default");
}

#[test]
fn a_streamed_reply_carries_the_refusal_in_pieces_and_the_served_fields_in_each_chunk() {
    let reply = Reply {
        refusal: Some("I cannot help with that".to_owned()),
        finish_reason: Some("weird_reason".to_owned()),
        served: Some(served()),
        ..Reply::default()
    };
    let body = body_of(respond(&reply, true, answer));
    let chunks = chunks(&body);
    let refusal: String = chunks
        .iter()
        .filter_map(|chunk| chunk["choices"][0]["delta"]["refusal"].as_str())
        .collect();
    assert_eq!(refusal, "I cannot help with that");
    assert!(
        chunks
            .iter()
            .all(|chunk| chunk["choices"][0]["delta"].get("content").is_none())
    );
    assert!(
        chunks
            .iter()
            .any(|chunk| chunk["choices"][0]["finish_reason"] == "weird_reason")
    );
    assert!(
        chunks
            .iter()
            .filter(|chunk| !chunk["choices"].as_array().is_some_and(Vec::is_empty))
            .all(|chunk| chunk["model"] == "other-model"
                && chunk["system_fingerprint"] == "fp_1"
                && chunk["service_tier"] == "default"),
        "{body}"
    );
}

#[test]
fn an_http_date_is_written_the_way_the_header_is_defined() {
    assert_eq!(http_date(784_111_777), "Sun, 06 Nov 1994 08:49:37 GMT");
    assert_eq!(http_date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
    assert_eq!(http_date(951_782_400), "Tue, 29 Feb 2000 00:00:00 GMT");
}

#[test]
fn a_now_placeholder_becomes_a_date_that_far_from_the_clock() {
    let now = 1_000_000;
    assert_eq!(expand_dates("{now+2s}", now), http_date(1_000_002));
    assert_eq!(expand_dates("{now-60s}", now), http_date(999_940));
    assert_eq!(expand_dates("5", now), "5");
    assert_eq!(expand_dates("{now+x}", now), "{now+x}");
}

#[test]
fn a_minimum_gap_is_met_missed_or_asked_of_the_first_reply() {
    let asks = Assert {
        min_gap_ms: Some(100),
        ..Assert::default()
    };
    assert!(asks.check_gap(Some(Duration::from_millis(100))).is_empty());
    let missed = asks.check_gap(Some(Duration::from_millis(40)));
    assert_eq!(missed.len(), 1, "{missed:?}");
    assert!(missed[0].contains("40ms"), "{missed:?}");
    let first = asks.check_gap(None);
    assert!(first[0].contains("needs an earlier reply"), "{first:?}");
    assert!(Assert::default().check_gap(Some(Duration::ZERO)).is_empty());
}

#[test]
fn a_pattern_that_does_not_compile_is_reported_whichever_way_it_asserts() {
    // `body_not` is satisfied by "no match", so a pattern that cannot compile
    // would verify nothing at all: it has to be reported like any other
    // assertion the request breaks.
    let headers = HeaderMap::new();
    let absent = Assert {
        body_not: Some("[".to_owned()),
        ..Assert::default()
    };
    let problems = absent.check(&serde_json::json!({"messages": []}), &headers);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("not a valid regex"), "{problems:?}");

    let present = Assert {
        body: Some("[".to_owned()),
        ..Assert::default()
    };
    let problems = present.check(&serde_json::json!({"messages": []}), &headers);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("not a valid regex"), "{problems:?}");
}

#[test]
fn a_body_not_pattern_that_compiles_still_asserts_absence() {
    let headers = HeaderMap::new();
    let absent = Assert {
        body_not: Some("delegate".to_owned()),
        ..Assert::default()
    };
    assert!(
        absent
            .check(&serde_json::json!({"messages": []}), &headers)
            .is_empty()
    );
    assert_eq!(
        absent
            .check(
                &serde_json::json!({"messages": [{"content": "delegate"}]}),
                &headers
            )
            .len(),
        1
    );
}

fn extends() -> Assert {
    Assert {
        extends_previous: true,
        ..Assert::default()
    }
}

fn request(tools: &str, messages: &[&str]) -> serde_json::Value {
    let messages: Vec<_> = messages
        .iter()
        .map(|content| serde_json::json!({"role": "user", "content": content}))
        .collect();
    serde_json::json!({"tools": [tools], "messages": messages})
}

#[test]
fn a_request_that_only_adds_messages_extends_the_previous_one() {
    let previous = request("bash", &["system", "one"]);
    let next = request("bash", &["system", "one", "two"]);
    assert!(extends().check_extension(Some(&previous), &next).is_empty());
}

#[test]
fn an_assertion_nobody_asked_for_checks_nothing() {
    let previous = request("bash", &["system", "one"]);
    let unrelated = request("other", &["different"]);
    let unasked = Assert::default();
    assert!(
        unasked
            .check_extension(Some(&previous), &unrelated)
            .is_empty()
    );
    assert!(unasked.check_extension(None, &unrelated).is_empty());
}

#[test]
fn a_changed_earlier_message_names_the_first_one_that_differs() {
    let previous = request("bash", &["system", "one", "two"]);
    let next = request("bash", &["system", "ONE", "TWO", "three"]);
    let problems = extends().check_extension(Some(&previous), &next);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].starts_with("message 1 changed"), "{problems:?}");
}

#[test]
fn a_changed_tool_schema_and_a_request_that_adds_nothing_are_both_reported() {
    let previous = request("bash", &["system", "one"]);
    let next = request("other", &["system", "one"]);
    let problems = extends().check_extension(Some(&previous), &next);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems[0].contains("tool schema"), "{problems:?}");
    assert!(
        problems[1].contains("more than the previous"),
        "{problems:?}"
    );
}

#[test]
fn extends_previous_on_the_first_request_is_reported_not_passed() {
    let first = request("bash", &["system"]);
    let problems = extends().check_extension(None, &first);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].contains("needs an earlier request"),
        "{problems:?}"
    );
}

#[test]
fn authorization_must_match_exactly_and_report_when_absent_or_wrong() {
    let expected = Assert {
        authorization: Some("Bearer expected".to_owned()),
        ..Assert::default()
    };
    let empty = HeaderMap::new();
    assert_eq!(
        expected
            .check(&serde_json::json!({"messages": []}), &empty)
            .len(),
        1
    );

    let mut wrong = HeaderMap::new();
    wrong.insert("authorization", "Bearer other".parse().expect("header"));
    let problems = expected.check(&serde_json::json!({"messages": []}), &wrong);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Bearer other"), "{problems:?}");

    let mut right = HeaderMap::new();
    right.insert("authorization", "Bearer expected".parse().expect("header"));
    assert!(
        expected
            .check(&serde_json::json!({"messages": []}), &right)
            .is_empty()
    );
}

fn told(texts: &[&str]) -> Value {
    json!({
        "messages": texts
            .iter()
            .map(|text| json!({"role": "user", "content": text}))
            .collect::<Vec<_>>()
    })
}

fn saying(to: Option<&str>, text: &str) -> Reply {
    Reply {
        to: to.map(str::to_owned),
        text: Some(text.to_owned()),
        ..Reply::default()
    }
}

/// Two agents ask in whatever order they are scheduled, and each still gets the
/// replies that were written for it.
#[test]
fn a_reply_that_names_a_session_waits_for_it() {
    let mut script = Script {
        replies: vec![
            saying(Some("task b"), "b1"),
            saying(None, "parent"),
            saying(Some("task a"), "a1"),
            saying(Some("task b"), "b2"),
        ]
        .into(),
        ..Script::default()
    };
    let mut next = |texts: &[&str]| script.next_reply(&told(texts)).and_then(|reply| reply.text);

    assert_eq!(next(&["task a"]).as_deref(), Some("a1"));
    assert_eq!(next(&["the owner's words"]).as_deref(), Some("parent"));
    assert_eq!(next(&["task b"]).as_deref(), Some("b1"));
    assert_eq!(next(&["task b", "and more"]).as_deref(), Some("b2"));
    assert_eq!(next(&["the owner's words"]), None);
}

#[test]
fn only_what_a_session_was_told_names_it() {
    let quoted = json!({"messages": [
        {"role": "system", "content": "task a"},
        {"role": "assistant", "content": "task a"},
        {"role": "user", "content": [{"type": "text", "text": "hello"}]},
    ]});
    assert!(!was_told(&quoted, "task a"));
    assert!(was_told(&quoted, "hello"));
}

#[test]
fn a_message_in_parts_is_matched_by_its_words() {
    let parts = json!({"messages": [{"role": "user", "content": [
        {"type": "text", "text": "say \"hi\"\nand then stop"},
        {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
    ]}]});
    assert!(was_told(&parts, "say \"hi\"\nand then"));
    for not_said in ["text", "image_url", "base64"] {
        assert!(!was_told(&parts, not_said), "{not_said}");
    }
}
