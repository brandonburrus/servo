//! The vocabulary of an approval: what was denied, what could be granted, and
//! what was decided.

use serde::{Deserialize, Serialize};

use crate::protocol::{CallId, id_type};

id_type! {
    /// Identifies one approval request, so an answer applies to that request
    /// and no other.
    ApprovalId
}

/// The `approval.requested` kind for a rerun of a command the sandbox denied.
pub const ESCALATION_KIND: &str = "sandbox.escalation";

/// One thing the sandbox refused a command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Denial {
    /// The executor's name for the refused operation, e.g. `file-write-create`.
    pub operation: String,
    /// The path or address it was refused on.
    pub target: String,
}

impl Denial {
    pub fn new(operation: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            operation: operation.into(),
            target: target.into(),
        }
    }
}

/// Network access added to one run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkGrant {
    /// Every destination.
    Open,
    /// These `host:port` destinations, through the egress broker.
    Hosts(Vec<String>),
}

/// What one run may do on top of the executor's policy.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    /// Paths that become writable, with everything under them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub write: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkGrant>,
}

impl Capabilities {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.write.is_empty() && self.network.is_none()
    }
}

/// What an executor is told to allow one spawn.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Grant {
    /// The named capabilities, with every protection still in force.
    Capabilities(Capabilities),
    /// No confinement at all.
    Unsandboxed,
}

/// Why a rerun is being asked about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Escalation {
    /// How the denied run ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub denials: Vec<Denial>,
    /// The narrow grant on offer. Absent when only an unsandboxed run would
    /// get past the denials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<Capabilities>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    /// Rerun once with the offered capabilities.
    AllowOnce,
    /// Rerun once with no sandbox.
    AllowUnsandboxed,
    /// Do not rerun.
    Deny,
}

impl ApprovalDecision {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AllowOnce => "allow_once",
            Self::AllowUnsandboxed => "allow_unsandboxed",
            Self::Deny => "deny",
        }
    }
}

/// Who decided: the person asked, or the standing headless policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalBy {
    User,
    Policy,
    Hook,
}

impl ApprovalBy {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Policy => "policy",
            Self::Hook => "hook",
        }
    }
}

/// How a session with nobody to ask answers a request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalPolicy {
    /// Refuse every request.
    #[default]
    Never,
    /// Grant the narrow capabilities when they are on offer. Never unsandboxed.
    Always,
}

impl ApprovalPolicy {
    /// The policy spelled by a flag or a config value.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "never" => Some(Self::Never),
            "always" => Some(Self::Always),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::Always => "always",
        }
    }
}

/// One approval as the log tells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalRecord {
    pub approval_id: ApprovalId,
    pub call_id: CallId,
    pub detail: Escalation,
    /// Absent while the request is pending.
    pub resolution: Option<(ApprovalDecision, ApprovalBy)>,
}

#[cfg(test)]
mod tests {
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
            kind: ESCALATION_KIND.to_owned(),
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
                "kind": "sandbox.escalation",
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
}
