use super::*;
use crate::protocol::{CallId, EventPayload};

fn denial() -> Denial {
    Denial::new("file-write-create", "/opt/out/a.txt")
}

#[test]
fn a_request_is_recorded_with_its_denials_and_the_offered_grant() {
    let payload = EventPayload::ApprovalRequested {
        approval_id: ApprovalId::from("apr_1"),
        call_id: CallId::from("call_1"),
        detail: Escalation {
            exit_code: Some(1),
            denials: vec![denial()],
            grant: Some(Capabilities {
                write: vec!["/opt/out".to_owned()],
                network: None,
            }),
        },
    };

    let json = serde_json::to_value(&payload).unwrap();

    assert_eq!(
        json,
        serde_json::json!({
            "type": "approval.requested",
            "approval_id": "apr_1",
            "call_id": "call_1",
            "detail": {
                "exit_code": 1,
                "denials": [{"operation": "file-write-create", "target": "/opt/out/a.txt"}],
                "grant": {"write": ["/opt/out"]}
            }
        })
    );
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        payload
    );
}

#[test]
fn a_resolution_names_the_decision_and_who_made_it() {
    let payload = EventPayload::ApprovalResolved {
        approval_id: ApprovalId::from("apr_1"),
        decision: ApprovalDecision::AllowUnsandboxed,
        by: ApprovalBy::User,
    };

    let json = serde_json::to_value(&payload).unwrap();

    assert_eq!(
        json,
        serde_json::json!({
            "type": "approval.resolved",
            "approval_id": "apr_1",
            "decision": "allow_unsandboxed",
            "by": "user"
        })
    );
    assert_eq!(
        serde_json::from_value::<EventPayload>(json).unwrap(),
        payload
    );
}

#[test]
fn network_grants_say_whether_they_open_everything_or_name_hosts() {
    let open = Capabilities {
        write: Vec::new(),
        network: Some(NetworkGrant::Open),
    };
    let hosts = Capabilities {
        write: Vec::new(),
        network: Some(NetworkGrant::Hosts(vec!["crates.io:443".to_owned()])),
    };

    assert_eq!(
        serde_json::to_value(&open).unwrap(),
        serde_json::json!({"network": "open"})
    );
    assert_eq!(
        serde_json::to_value(&hosts).unwrap(),
        serde_json::json!({"network": {"hosts": ["crates.io:443"]}})
    );
}

#[test]
fn capabilities_with_nothing_in_them_grant_nothing() {
    assert!(Capabilities::default().is_empty());
    assert!(
        !Capabilities {
            write: Vec::new(),
            network: Some(NetworkGrant::Open),
        }
        .is_empty()
    );
}

#[test]
fn an_unknown_decision_is_refused_rather_than_read_as_an_allow() {
    assert!(serde_json::from_str::<ApprovalDecision>("\"allow_always\"").is_err());
}

#[test]
fn hook_approvals_elicitation_and_hook_completions_are_pinned_on_the_wire() {
    let events = vec![
        EventPayload::ApprovalResolved {
            approval_id: ApprovalId::from("apr_1"),
            decision: ApprovalDecision::AllowOnce,
            by: ApprovalBy::Hook,
        },
        EventPayload::McpElicitationRequested {
            server: "asks".to_owned(),
            request_id: "elicit_1".to_owned(),
            mode: "form".to_owned(),
            message: "Need your name".to_owned(),
        },
        EventPayload::McpElicitationResolved {
            server: "asks".to_owned(),
            request_id: "elicit_1".to_owned(),
            mode: "form".to_owned(),
            action: "accept".to_owned(),
            source: "hook".to_owned(),
            reason: None,
        },
        EventPayload::HookCompleted {
            event: crate::protocol::HookPoint::ToolBefore,
            handler: "command#0".to_owned(),
            outcome: "denied".to_owned(),
            duration_ms: 12,
            reason: Some("not this command".to_owned()),
        },
    ];

    insta::assert_snapshot!(serde_json::to_string_pretty(&events).unwrap());
}

#[test]
fn a_headless_policy_defaults_to_never() {
    assert_eq!(ApprovalPolicy::default(), ApprovalPolicy::Never);
    assert_eq!(
        ApprovalPolicy::parse("always"),
        Some(ApprovalPolicy::Always)
    );
    assert_eq!(ApprovalPolicy::parse("never"), Some(ApprovalPolicy::Never));
    assert_eq!(ApprovalPolicy::parse("Always"), None);
    assert_eq!(ApprovalPolicy::Always.as_str(), "always");
}
