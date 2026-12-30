//! What holds the browser of an app to the sites it may reach.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::protocol::SessionId;

/// Let a profile of the browser through the proxy, or change what it may reach.
///
/// Without a server it is the profile of a project, whose pages load what they like from the
/// internet. With one it is that of a server of `session`, whose pages reach only what is in
/// `allow`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AdmitBrowser {
    /// The root of the project.
    pub project: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// A server of the session, such as `localhost:5173`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// The sites that it may reach, such as `fonts.example.com`, `*.example.com`, or
    /// `localhost:3000`. For a project only those on this computer or in the local network count.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    /// The sites that it may not reach, whatever else says so.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<String>,
    /// The ports of the session's jobs, which it reaches while that job listens there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<JobPort>,
    /// Where an earlier `servo rpc` had the proxy. Chromium keeps the one that it was started
    /// with, so the proxy starts there again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

impl AdmitBrowser {
    /// The profile of the project at `root`.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            project: root.into(),
            ..Self::default()
        }
    }
}

/// A port of this computer that a job of the session was allowed to listen on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct JobPort {
    pub port: u16,
    /// The process of the job. What listens there has to belong to it.
    pub pid: u32,
}

impl JobPort {
    #[must_use]
    pub fn new(port: u16, pid: u32) -> Self {
        Self { port, pid }
    }
}

/// How Chromium gets through the proxy with a profile.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserAdmitted {
    /// The name of the profile, which stays the same.
    pub profile: String,
    /// Where the proxy is, which is the same for every profile.
    pub address: String,
    /// By which the proxy knows the profile.
    pub password: String,
}

impl BrowserAdmitted {
    #[must_use]
    pub fn new(
        profile: impl Into<String>,
        address: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self {
            profile: profile.into(),
            address: address.into(),
            password: password.into(),
        }
    }
}

/// The password is not for a log.
impl std::fmt::Debug for BrowserAdmitted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserAdmitted")
            .field("profile", &self.profile)
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

/// The proxy let a page of a profile not reach a site. It is said once for each site, until what
/// the profile may reach changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserRefused {
    pub profile: String,
    /// The host with its port.
    pub site: String,
    pub why: BrowserRefusal,
}

impl BrowserRefused {
    #[must_use]
    pub fn new(profile: impl Into<String>, site: impl Into<String>, why: BrowserRefusal) -> Self {
        Self {
            profile: profile.into(),
            site: site.into(),
            why,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BrowserRefusal {
    /// It is not on the list of the profile.
    NotAllowed,
    /// The owner's config denies it.
    Denied,
    /// It is on this computer or in the local network.
    Nearby,
    /// What listens there is not the job of the session.
    NotTheJob,
    /// It is a service that Chromium asks by itself.
    Chromium,
}
