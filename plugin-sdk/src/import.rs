//! Copying a person's own setup from other coding tools, for a surface that lets them
//! choose what.

use std::sync::Arc;

use async_trait::async_trait;

use crate::{Error, Result};

/// The tools a setup can come from: the word a command line takes, and the tool's name.
pub const IMPORT_TOOLS: [(&str, &str); 6] = [
    ("claude", "Claude Code"),
    ("codex", "Codex"),
    ("cursor", "Cursor"),
    ("copilot", "GitHub Copilot"),
    ("opencode", "OpenCode"),
    ("pi", "Pi"),
];

/// What finds the setups of other tools.
#[async_trait]
pub trait ImportAdmin: Send + Sync + 'static {
    /// The names of the tools whose setup the first setup of Servo offers to bring. None are
    /// given to a person who has used Servo already.
    ///
    /// It looks only at which folders there are, and reads nothing in them.
    async fn first_offer(&self) -> Result<Vec<String>>;

    /// Read what there is to bring, from every tool or from the one that `only` names by its
    /// word in [`IMPORT_TOOLS`]. Nothing is written.
    async fn look(&self, only: Option<&str>) -> Result<Arc<dyn ImportOffer>>;
}

/// What was found, and what brings it.
///
/// It holds what was read when it was made, keys among it, and shows none of them.
#[async_trait]
pub trait ImportOffer: Send + Sync + 'static {
    /// Everything there is to say, each tool's together.
    fn rows(&self) -> &[ImportRow];

    /// What stands above the list, such as how much is new since the last time.
    fn said(&self) -> Option<String> {
        None
    }

    /// What the person should know before they bring the rows at `chosen`.
    fn warning(&self, chosen: &[usize]) -> Option<String> {
        let _ = chosen;
        None
    }

    /// Write the rows at `chosen`. When one of the files cannot be written, the error says
    /// what was written before it.
    async fn bring(&self, chosen: &[usize]) -> Result<ImportReport>;
}

/// Whether a row can be brought.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImportState {
    /// It can, and is ticked unless the person changes that.
    Ticked,
    /// It can, and the person has to tick it.
    Unticked,
    /// There is no need to, because Servo has it or reads it where it is.
    Works,
    /// It cannot, and [`ImportRow::note`] says why.
    NotCopied,
}

/// What can be read of a row beside its details.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImportWhole {
    Text(String),
    /// What bringing it changes: each line after a `+`, a `-`, or a space.
    Changes(String),
}

/// One line of what was found.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ImportRow {
    /// The heading it is under: a tool, or what is not copied.
    pub under: String,
    pub name: String,
    pub note: String,
    pub state: ImportState,
    /// What is said of it while the cursor is on it, a paragraph each.
    pub details: Vec<String>,
    /// What bringing it would undo, such as the person's own changes.
    pub warning: Option<String>,
    /// Only one of the rows with the same word here can be brought.
    pub one_of: Option<String>,
    /// All of what it brings, for a person who wants to read that first.
    pub whole: Option<ImportWhole>,
}

impl ImportRow {
    #[must_use]
    pub fn new(under: impl Into<String>, name: impl Into<String>, state: ImportState) -> Self {
        Self {
            under: under.into(),
            name: name.into(),
            note: String::new(),
            state,
            details: Vec::new(),
            warning: None,
            one_of: None,
            whole: None,
        }
    }

    with_fields!(
        with_note => note: String,
        with_details => details: Vec<String>,
        with_warning => warning: Option<String>,
        with_one_of => one_of: Option<String>,
        with_whole => whole: Option<ImportWhole>,
    );

    /// Whether the person can choose it.
    #[must_use]
    pub fn can_be_chosen(&self) -> bool {
        matches!(self.state, ImportState::Ticked | ImportState::Unticked)
    }
}

/// What was written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ImportReport {
    /// How many rows were brought.
    pub brought: usize,
    /// Each place that was written, and what went into it.
    pub places: Vec<(String, String)>,
}

impl ImportReport {
    #[must_use]
    pub fn new(brought: usize, places: Vec<(String, String)>) -> Self {
        Self { brought, places }
    }

    /// It in lines, for the end of a command.
    #[must_use]
    pub fn text(&self) -> String {
        if self.brought == 0 {
            return "Nothing was ticked, so nothing was written.".to_owned();
        }
        let things = match self.brought {
            1 => "thing",
            _ => "things",
        };
        let width = self.places.iter().map(|(place, _)| place.chars().count());
        let width = width.max().unwrap_or(0);
        let mut text = format!("Brought {} {things}", self.brought);
        for (place, what) in &self.places {
            text.push_str(&format!("\n{place:width$}  {what}"));
        }
        text.push_str("\nNew sessions have it. To undo it, take the lines out of these files.");
        text
    }
}

/// What a surface or a host that cannot do this says.
pub(crate) fn no_import() -> Error {
    Error::Invalid("this surface cannot bring a setup from other tools".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_lists_each_place_or_says_that_there_is_none() {
        let none = ImportReport::default().text();
        assert_eq!(none, "Nothing was ticked, so nothing was written.");
        let places = vec![
            ("~/a".to_owned(), "1 line added".to_owned()),
            ("Keychain".to_owned(), "1 key".to_owned()),
        ];
        let text = ImportReport::new(1, places).text();
        assert!(
            text.starts_with("Brought 1 thing\n~/a       1 line added\nKeychain  1 key\n"),
            "{text}"
        );
    }
}
