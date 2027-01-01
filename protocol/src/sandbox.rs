//! What the sandbox of a session guarantees.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::NetworkPolicy;

/// What one executor enforces, for status, the prompt, and diagnostics.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SandboxPosture {
    /// The selected executor id.
    pub executor: String,
    /// Whether the executor can start commands on this machine.
    pub available: bool,
    /// Whether commands are confined at all.
    pub sandboxed: bool,
    /// One line describing the confinement.
    pub summary: String,
    /// The workspace root, when a session context is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// Writable directories, as shown to a person.
    #[serde(default)]
    pub writable_paths: Vec<PathBuf>,
    /// Read-denied paths, as shown to a person.
    #[serde(default)]
    pub protected_paths: Vec<PathBuf>,
    /// The effective network policy.
    pub network: NetworkPolicy,
    /// The loopback egress broker's address, when allowlist mode is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_broker: Option<String>,
    /// Hosted plugin commands run outside this executor's containment.
    #[serde(default)]
    pub hosted_boundary_outside_containment: bool,
    /// Always zero.
    #[serde(default)]
    pub escalation_grants: u32,
    /// Whether it can keep a session, or an agent, from writing to the project.
    #[serde(default)]
    pub keeps_read_only: bool,
}

impl SandboxPosture {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        executor: String,
        available: bool,
        sandboxed: bool,
        summary: String,
        workspace: Option<PathBuf>,
        writable_paths: Vec<PathBuf>,
        protected_paths: Vec<PathBuf>,
        network: NetworkPolicy,
        egress_broker: Option<String>,
        hosted_boundary_outside_containment: bool,
        escalation_grants: u32,
    ) -> Self {
        Self {
            executor,
            available,
            sandboxed,
            summary,
            workspace,
            writable_paths,
            protected_paths,
            network,
            egress_broker,
            hosted_boundary_outside_containment,
            escalation_grants,
            keeps_read_only: false,
        }
    }

    #[must_use]
    pub fn with_keeps_read_only(mut self, keeps_read_only: bool) -> Self {
        self.keeps_read_only = keeps_read_only;
        self
    }
}
