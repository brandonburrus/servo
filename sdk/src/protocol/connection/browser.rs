//! What a session and the app that holds its browser say to each other.

use serde::{Deserialize, Serialize};

use crate::protocol::{GrantDecision, GrantRequest};

/// This client has a browser that the session's commands can use, for as long as it is
/// connected or until it takes it back.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OfferBrowser {
    /// The browser was turned off, so the commands lose it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_withdrawn: bool,
}

/// Run one `browser` command in the browser of this client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunBrowser {
    /// What the client names it by when it [asks](AskForBrowser) something for it.
    pub run: u64,
    /// The arguments after `browser`.
    pub args: Vec<String>,
    /// The folder the command was run in.
    pub cwd: String,
}

impl RunBrowser {
    #[must_use]
    pub fn new(run: u64, args: Vec<String>, cwd: impl Into<String>) -> Self {
        Self {
            run,
            args,
            cwd: cwd.into(),
        }
    }
}

/// What a `browser` command came to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserDone {
    /// 0 when it did what it was asked, 1 when it could not, and 2 for a usage error.
    pub exit: u8,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stdout: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stderr: String,
    /// The picture for the model that it took, as base64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

impl BrowserDone {
    #[must_use]
    pub fn new(exit: u8, stdout: impl Into<String>, stderr: impl Into<String>) -> Self {
        Self {
            exit,
            stdout: stdout.into(),
            stderr: stderr.into(),
            picture: None,
        }
    }

    /// The same, with a picture in base64.
    #[must_use]
    pub fn with_picture(mut self, picture: impl Into<String>) -> Self {
        self.picture = Some(picture.into());
        self
    }
}

/// Nobody waits for this run any more: stop it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CancelBrowser {
    pub run: u64,
}

impl CancelBrowser {
    #[must_use]
    pub fn new(run: u64) -> Self {
        Self { run }
    }
}

/// Whether a run may do what it wants. The person is asked when nothing settles it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AskForBrowser {
    pub run: u64,
    pub wants: GrantRequest,
}

impl AskForBrowser {
    #[must_use]
    pub fn new(run: u64, wants: GrantRequest) -> Self {
        Self { run, wants }
    }
}

/// The answer to an [`AskForBrowser`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserAllowed {
    /// `once` is for this run alone.
    pub decision: GrantDecision,
    /// Why not, for the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The files to give, each where it really is. They are the ones that were checked, so a
    /// page is given these and not the paths that were asked about.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

impl BrowserAllowed {
    /// It may, for as long as `decision` says.
    #[must_use]
    pub fn for_long(decision: GrantDecision) -> Self {
        Self {
            decision,
            reason: None,
            files: Vec::new(),
        }
    }

    #[must_use]
    pub fn refused(reason: impl Into<String>) -> Self {
        Self {
            reason: Some(reason.into()),
            ..Self::for_long(GrantDecision::Deny)
        }
    }

    with_fields!(
        with_files => files: Vec<String>,
    );
}
