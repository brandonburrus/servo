//! What a session that wrote to another one is held to, which holds there too.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::protocol::{NetworkPolicy, PermissionEntry, PermissionMode};

/// The limits of a session, as another one is held to them until its owner writes there.
///
/// Nothing in them loosens anything: they have no `allow` entries, no answers, and nothing that
/// the owner said.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionLimits {
    pub mode: PermissionMode,
    /// The entries that ask, flag, or refuse.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<PermissionEntry>,
    /// The checkout that relative file entries are read against.
    pub checkout: PathBuf,
    /// Whether the commands that only read run without a question.
    #[serde(default)]
    pub read_only_commands: bool,
    /// Whether a sandbox confines its commands.
    #[serde(default)]
    pub sandboxed: bool,
    /// Paths that the sandbox closes with all that is below them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed: Vec<PathBuf>,
    /// What its commands reach of the network. Absent where nothing holds them to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkPolicy>,
    /// Whether its commands have no network at all for now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub offline: bool,
}

impl SessionLimits {
    #[must_use]
    pub fn new(mode: PermissionMode, checkout: impl Into<PathBuf>) -> Self {
        Self {
            mode,
            checkout: checkout.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_entries => entries: Vec<PermissionEntry>,
        with_read_only_commands => read_only_commands: bool,
        with_sandboxed => sandboxed: bool,
        with_closed => closed: Vec<PathBuf>,
        with_network => network: Option<NetworkPolicy>,
        with_offline => offline: bool,
    );
}
