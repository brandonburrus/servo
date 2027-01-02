//! The scripts that a project's own files name, and the ones it shares from an app.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// List the scripts of a project, such as those of a `package.json`. Nothing of it runs for that.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListScripts {
    /// A [`Workspace::root`](super::Workspace::root), one of its worktrees, or a
    /// [`FolderRoot::root`](super::FolderRoot::root).
    pub root: PathBuf,
}

impl ListScripts {
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

/// Those nearest to the top of the project first, and the ones of one file together.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Scripts {
    pub scripts: Vec<Script>,
}

impl Scripts {
    #[must_use]
    pub fn new(scripts: Vec<Script>) -> Self {
        Self { scripts }
    }
}

/// Something that a person runs in the project. Servo never does by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Script {
    /// No other script of its file has the same.
    pub name: String,
    /// What a person would type in `folder`. It can have several lines.
    pub command: String,
    /// One line on what it does, as its file says or else what it runs.
    pub does: String,
    /// The file that names it, from the root on and with `/` between its names.
    pub file: String,
    /// The folder that it runs in, in the same form. Empty for the root itself.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
}

impl Script {
    #[must_use]
    pub fn new(name: String, command: String, does: String, file: String) -> Self {
        Self {
            name,
            command,
            does,
            file,
            folder: String::new(),
        }
    }

    with_fields!(with_folder => folder: String);
}

/// Change the scripts that a project shares from an app, in its `.servo/scripts.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SetScript {
    /// As in [`ListScripts::root`].
    pub root: PathBuf,
    /// The name of the one that `script` takes the place of, or that is removed without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<NewScript>,
}

impl SetScript {
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            was: None,
            script: None,
        }
    }

    with_fields!(
        with_was => was: Option<String>,
        with_script => script: Option<NewScript>,
    );
}

/// A script as its owner writes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct NewScript {
    pub name: String,
    pub command: String,
}

impl NewScript {
    #[must_use]
    pub fn new(name: String, command: String) -> Self {
        Self { name, command }
    }
}

/// Ask whether a server on this computer answers with a web page, as one that a script started
/// does once it is ready. It can take a while, since some build the page first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TryAddress {
    /// Such as `http://localhost:5173/`.
    pub address: String,
}

impl TryAddress {
    #[must_use]
    pub fn new(address: String) -> Self {
        Self { address }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AddressTried {
    /// Whether anything answered.
    pub answers: bool,
    /// Whether the answer is a web page.
    pub page: bool,
}

impl AddressTried {
    #[must_use]
    pub fn new(answers: bool, page: bool) -> Self {
        Self { answers, page }
    }
}
