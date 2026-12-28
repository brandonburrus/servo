//! What the owner may grant a running session for something the sandbox keeps
//! out of reach: today, a job listening on a local port.

use serde::{Deserialize, Serialize};

use crate::protocol::id_type;

id_type! {
    /// Identifies one grant request, so an answer applies to that request and no
    /// other.
    GrantId
}

/// What the owner is asked to grant.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum GrantRequest {
    /// This job may listen on these ports of this computer.
    #[non_exhaustive]
    Listen {
        /// The ports the job named, in order.
        ports: Vec<u16>,
        /// The job's command, as it is shown to the owner, already redacted.
        command: String,
    },
}

impl GrantRequest {
    /// A request for a job to listen on `ports`.
    #[must_use]
    pub fn listen(ports: Vec<u16>, command: impl Into<String>) -> Self {
        Self::Listen {
            ports,
            command: command.into(),
        }
    }

    /// The ports this request asks for.
    #[must_use]
    pub fn ports(&self) -> &[u16] {
        let Self::Listen { ports, .. } = self;
        ports
    }

    /// The question a surface shows the owner.
    #[must_use]
    pub fn question(&self) -> String {
        let Self::Listen { ports, .. } = self;
        match ports.as_slice() {
            [one] => format!("Let this job listen on port {one}?"),
            many => format!(
                "Let this job listen on ports {}?",
                many.iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// The detail line a surface shows below the question, when there is one.
    #[must_use]
    pub fn detail(&self) -> Option<&str> {
        match self {
            Self::Listen { command, .. } => Some(command),
        }
    }
}

/// What the owner answered about a grant request.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GrantDecision {
    /// No.
    Deny,
    /// Yes, for this one use.
    Once,
    /// Yes, for this session.
    Session,
    /// Yes, and kept for this project.
    Project,
}

impl GrantDecision {
    /// The spelling events and wire types use.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Deny => "deny",
            Self::Once => "once",
            Self::Session => "session",
            Self::Project => "project",
        }
    }
}
