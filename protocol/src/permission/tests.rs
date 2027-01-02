use super::*;
use crate::{ApprovalBy, CallId, EventPayload};

fn round_trip(payload: &EventPayload, expected: serde_json::Value) {
    let json = serde_json::to_value(payload).unwrap();
    assert_eq!(json, expected);
    assert_eq!(
        &serde_json::from_value::<EventPayload>(json).unwrap(),
        payload
    );
}

#[test]
fn a_question_records_the_line_and_what_raised_it() {
    let push = PermissionItem::command(
        vec![Some("git".to_owned()), Some("push".to_owned()), None],
        PermissionVerdict::Ask,
        PermissionCause::entry("git push", Some("/home/me/.servo/config.json".to_owned())),
    )
    .at(8, 19)
    .suggesting("git push");
    let file = PermissionItem::file(
        "/work/migrations/1.sql",
        PermissionAccess::Write,
        PermissionVerdict::Ask,
        PermissionCause::entry("migrations/**", None),
    );
    round_trip(
        &EventPayload::PermissionRequested {
            permission_id: PermissionId::from("perm_1"),
            call_id: Some(CallId::from("call_1")),
            line: "cd x && git push $X".to_owned(),
            items: vec![push, file],
            unreadable: None,
            rerun: false,
            agent: None,
            shell: None,
            view: None,
        },
        serde_json::json!({
            "type": "permission.requested",
            "permission_id": "perm_1",
            "call_id": "call_1",
            "line": "cd x && git push $X",
            "items": [
                {
                    "kind": "command",
                    "words": ["git", "push", null],
                    "start": 8,
                    "end": 19,
                    "verdict": "ask",
                    "cause": {
                        "type": "entry",
                        "entry": "git push",
                        "source": "/home/me/.servo/config.json"
                    },
                    "suggested": "git push"
                },
                {
                    "kind": "file",
                    "path": "/work/migrations/1.sql",
                    "access": "write",
                    "verdict": "ask",
                    "cause": {"type": "entry", "entry": "migrations/**"}
                }
            ]
        }),
    );
}

#[test]
fn an_unreadable_line_and_a_second_run_say_so() {
    round_trip(
        &EventPayload::PermissionRequested {
            permission_id: PermissionId::from("perm_2"),
            call_id: None,
            line: "$X".to_owned(),
            items: Vec::new(),
            unreadable: Some("the command's name is not known".to_owned()),
            rerun: true,
            agent: None,
            shell: None,
            view: None,
        },
        serde_json::json!({
            "type": "permission.requested",
            "permission_id": "perm_2",
            "line": "$X",
            "unreadable": "the command's name is not known",
            "rerun": true
        }),
    );
}

#[test]
fn an_answer_and_what_is_remembered_are_records_of_their_own() {
    round_trip(
        &EventPayload::PermissionResolved {
            keyed: Vec::new(),
            permission_id: PermissionId::from("perm_1"),
            answer: PermissionDecision::Deny,
            by: ApprovalBy::User,
            reason: Some("push from CI".to_owned()),
        },
        serde_json::json!({
            "type": "permission.resolved",
            "permission_id": "perm_1",
            "answer": "deny",
            "by": "user",
            "reason": "push from CI"
        }),
    );
    round_trip(
        &EventPayload::PermissionRemembered {
            kind: PermissionKind::File,
            pattern: "/work/a".to_owned(),
            access: Some(PermissionAccess::Write),
        },
        serde_json::json!({
            "type": "permission.remembered",
            "kind": "file",
            "pattern": "/work/a",
            "access": "write"
        }),
    );
    round_trip(
        &EventPayload::PermissionForgotten {
            kind: None,
            pattern: None,
            access: None,
        },
        serde_json::json!({"type": "permission.forgotten"}),
    );
    round_trip(
        &EventPayload::PermissionModeChanged {
            mode: PermissionMode::Manual,
        },
        serde_json::json!({"type": "permission.mode_changed", "mode": "manual"}),
    );
}

#[test]
fn spellings_parse_back_and_the_stricter_one_is_greater() {
    for mode in PermissionMode::MODES {
        assert_eq!(PermissionMode::parse(mode.as_str()), Some(mode));
    }
    assert_eq!(PermissionMode::parse("sometimes"), None);
    assert_eq!(PermissionMode::All.next(), PermissionMode::Auto);
    assert_eq!(PermissionMode::Auto.next(), PermissionMode::Manual);
    assert_eq!(PermissionMode::Manual.next(), PermissionMode::All);
    assert!(PermissionMode::Manual > PermissionMode::Auto);
    assert!(PermissionMode::Auto > PermissionMode::All);

    for verdict in [
        PermissionVerdict::Allow,
        PermissionVerdict::Ask,
        PermissionVerdict::Deny,
    ] {
        assert_eq!(PermissionVerdict::parse(verdict.as_str()), Some(verdict));
    }
    assert_eq!(PermissionVerdict::parse("maybe"), None);
    assert!(PermissionVerdict::Deny > PermissionVerdict::Ask);
    assert!(PermissionVerdict::Ask > PermissionVerdict::Allow);

    assert_eq!(PermissionAccess::Read.as_str(), "read");
    assert_eq!(PermissionAccess::Write.as_str(), "write");
    assert_eq!(PermissionDecision::Session.as_str(), "session");
    assert_eq!(PermissionDecision::Always.as_str(), "always");
    assert_eq!(PermissionDecision::Once.as_str(), "once");
}

#[test]
fn always_is_offered_only_where_an_allow_entry_would_settle_it() {
    let words = vec![Some("npm".to_owned())];
    let by_mode = PermissionItem::command(
        words.clone(),
        PermissionVerdict::Ask,
        PermissionCause::mode(PermissionMode::Manual, None),
    );
    assert!(!by_mode.can_be_always(), "there is no glob to write");
    assert!(by_mode.suggesting("npm").can_be_always());

    let by_entry = PermissionItem::command(
        words,
        PermissionVerdict::Ask,
        PermissionCause::entry("npm", None),
    )
    .suggesting("npm");
    assert!(!by_entry.can_be_always(), "the ask entry would still win");

    let file = PermissionItem::file(
        "/a",
        PermissionAccess::Read,
        PermissionVerdict::Ask,
        PermissionCause::mode(PermissionMode::Manual, None),
    )
    .suggesting("/a");
    assert!(!file.can_be_always());
    assert_eq!(
        PermissionCause::guard("no"),
        PermissionCause::Guard {
            reason: "no".to_owned()
        }
    );
}
