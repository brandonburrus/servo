//! A row of a picker, as a command hands it to whichever surface draws it.

use serde::{Deserialize, Serialize};

/// One row of a picker a slash command asks the frontend to show.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PickItem {
    /// What the row says: one line, already formatted by the command.
    pub label: String,
    /// The second line, when there is something more to say than the label.
    pub detail: Option<String>,
    /// A column the row is known by, drawn at the right edge and dimmed: the id
    /// of what the label names. It gives up width before the label does.
    pub trailing: Option<String>,
}

impl PickItem {
    /// A row with nothing on its second line.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            detail: None,
            trailing: None,
        }
    }

    /// The same row with a second line.
    #[must_use]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// The same row with a dimmed column at its right edge.
    #[must_use]
    pub fn with_trailing(mut self, trailing: impl Into<String>) -> Self {
        self.trailing = Some(trailing.into());
        self
    }
}

#[cfg(test)]
mod tests;
