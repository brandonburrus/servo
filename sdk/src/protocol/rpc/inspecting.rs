//! The records of a session, as `/inspect` shows them.

use serde::{Deserialize, Serialize};

use crate::{Browser, SessionId, Sheet};

/// Open the records of a session, whether it runs or not, as they are now. It starts nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OpenRecords {
    pub id: SessionId,
}

impl OpenRecords {
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self { id }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RecordsOpened {
    /// The handle that the other calls name it by.
    pub inspect: String,
    /// A row for each step of the session and of its agents.
    pub browser: Browser,
}

impl RecordsOpened {
    #[must_use]
    pub fn new(inspect: impl Into<String>, browser: Browser) -> Self {
        Self {
            inspect: inspect.into(),
            browser,
        }
    }
}

/// Read what is behind a row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadRecords {
    pub inspect: String,
    /// Counted from zero.
    pub row: usize,
    pub sheet: Sheet,
}

impl ReadRecords {
    #[must_use]
    pub fn new(inspect: impl Into<String>, row: usize, sheet: Sheet) -> Self {
        Self {
            inspect: inspect.into(),
            row,
            sheet,
        }
    }
}

/// Look for text in everything behind the rows, whatever its case.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FindRecords {
    pub inspect: String,
    pub text: String,
}

impl FindRecords {
    #[must_use]
    pub fn new(inspect: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            inspect: inspect.into(),
            text: text.into(),
        }
    }
}

/// Let go of the records.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CloseRecords {
    pub inspect: String,
}

impl CloseRecords {
    #[must_use]
    pub fn new(inspect: impl Into<String>) -> Self {
        Self {
            inspect: inspect.into(),
        }
    }
}
