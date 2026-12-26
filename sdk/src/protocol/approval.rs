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
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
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
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NetworkGrant {
    /// Every destination.
    Open,
    /// These `host:port` destinations, through the egress broker.
    Hosts(Vec<String>),
}

/// What one run may do on top of the executor's policy.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Capabilities {
    /// Paths that become writable, with everything under them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub write: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkGrant>,
}

impl Capabilities {
    #[must_use]
    pub fn new(write: Vec<String>, network: Option<NetworkGrant>) -> Self {
        Self { write, network }
    }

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
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Escalation {
    /// How the denied run ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub denials: Vec<Denial>,
    /// The narrow grant on offer. Absent when only an unsandboxed run would
    /// get past the denials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<Capabilities>,
    /// One of the denials is a file the owner's entries refuse. A run without the
    /// sandbox would touch it, so that choice is not on offer either.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guarded: bool,
}

impl Escalation {
    #[must_use]
    pub fn new(exit_code: Option<i32>, denials: Vec<Denial>, grant: Option<Capabilities>) -> Self {
        Self {
            exit_code,
            denials,
            grant,
            guarded: false,
        }
    }

    /// The same request, with a refused file among its denials.
    #[must_use]
    pub fn with_guarded(mut self, guarded: bool) -> Self {
        self.guarded = guarded;
        self
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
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
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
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
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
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
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct ApprovalRecord {
    pub approval_id: ApprovalId,
    pub call_id: CallId,
    pub detail: Escalation,
    /// Absent while the request is pending.
    pub resolution: Option<(ApprovalDecision, ApprovalBy)>,
    /// When it was asked for, in milliseconds since 1970. Absent when that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_unix_ms: Option<u64>,
}

impl ApprovalRecord {
    #[must_use]
    pub fn new(
        approval_id: ApprovalId,
        call_id: CallId,
        detail: Escalation,
        resolution: Option<(ApprovalDecision, ApprovalBy)>,
    ) -> Self {
        Self {
            approval_id,
            call_id,
            detail,
            resolution,
            at_unix_ms: None,
        }
    }
}

#[cfg(test)]
mod tests;
