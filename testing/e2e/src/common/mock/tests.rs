use axum::http::HeaderMap;

use super::Assert;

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
