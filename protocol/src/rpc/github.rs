//! Signing in to GitHub from an app.

use serde::{Deserialize, Serialize};

/// Ask whose login Servo reads GitHub with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadGitHub {}

/// Begin to sign in. [`GitHubSignedIn`] says how it went. One that is under way ends without it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SignInToGitHub {}

/// Wait for the code no longer, if one was given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CancelGitHubSignIn {}

/// Forget Servo's sign-in on this computer. The owner withdraws it on GitHub.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SignOutOfGitHub {}

/// Whose login is used for `github.com`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GitHubVia {
    /// The sign-in that Servo keeps.
    Servo,
    /// The one of the `gh` program.
    Gh,
    None,
}

/// How Servo stands with GitHub.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct GitHubStanding {
    pub via: GitHubVia,
    /// The name of the account, when it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    /// Where the owner picks the private repositories that Servo's sign-in may reach.
    pub choose_url: String,
}

impl GitHubStanding {
    #[must_use]
    pub fn new(via: GitHubVia, choose_url: impl Into<String>) -> Self {
        Self {
            via,
            login: None,
            choose_url: choose_url.into(),
        }
    }

    with_fields!(
        with_login => login: Option<String>,
    );
}

/// What the owner enters on GitHub, and where.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct GitHubCode {
    pub code: String,
    /// The page of GitHub that takes it, for the app to open.
    pub url: String,
    /// For how many seconds it is good.
    pub expires_in: u64,
}

impl GitHubCode {
    #[must_use]
    pub fn new(code: impl Into<String>, url: impl Into<String>, expires_in: u64) -> Self {
        Self {
            code: code.into(),
            url: url.into(),
            expires_in,
        }
    }
}

/// Why nobody is signed in after a [`SignInToGitHub`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GitHubSignInProblem {
    /// The code was not entered in time.
    Expired,
    /// The owner said no on GitHub.
    Denied,
    Unreachable,
    /// The sign-in could not be put in the keychain. The `reason` has more.
    NotKept,
}

/// A sign-in is over: `login` is signed in, or it `failed`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct GitHubSignedIn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<GitHubSignInProblem>,
    /// What went wrong, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl GitHubSignedIn {
    #[must_use]
    pub fn new(login: impl Into<String>) -> Self {
        Self {
            login: Some(login.into()),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn failed(problem: GitHubSignInProblem, reason: impl Into<String>) -> Self {
        Self {
            failed: Some(problem),
            reason: Some(reason.into()),
            ..Self::default()
        }
    }
}
