//! What waits for the owner outside of a conversation.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Ask what waits for the owner that no session has to be open for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadAttention {
    /// A folder in the project that they work in. Without one it is only what is for every
    /// project. Nothing waits in one that is not trusted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl ReadAttention {
    #[must_use]
    pub fn new(cwd: Option<PathBuf>) -> Self {
        Self { cwd }
    }
}

/// How much waits. What is turned off has nothing that does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Attention {
    /// Changes to memories that the owner has to approve.
    pub memories: u64,
    /// What reflection suggests for the project and the owner has not decided.
    pub suggestions: u64,
}

impl Attention {
    #[must_use]
    pub const fn new(memories: u64, suggestions: u64) -> Self {
        Self {
            memories,
            suggestions,
        }
    }
}
