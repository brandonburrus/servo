//! What holds the browser of an app to the sites it may reach.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::SessionId;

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

/// Read the tabs that a session had, for when the app was started again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadBrowserTabs {
    pub id: SessionId,
}

impl ReadBrowserTabs {
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self { id }
    }
}

/// Keep the tabs that a session has, in place of those before.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct KeepBrowserTabs {
    pub id: SessionId,
    pub kept: BrowserTabs,
}

impl KeepBrowserTabs {
    #[must_use]
    pub fn new(id: SessionId, kept: BrowserTabs) -> Self {
        Self { id, kept }
    }
}

/// The tabs of a session's browser.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserTabs {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<BrowserTab>,
    /// How many short names the things on its pages had. None of them is given again, so that one
    /// that the model remembers never means something else.
    #[serde(default)]
    pub names: u64,
    /// How many tabs it had.
    #[serde(default)]
    pub opened: u64,
}

/// One tab of a session's browser.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserTab {
    /// What the model calls it, such as `t1`.
    pub id: String,
    pub address: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Whether the model may see it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_shared: bool,
    /// Whether the steps of the model go to it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_driven: bool,
    /// Whether the owner looked at it last.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_shown: bool,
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

/// Move a file that the browser downloaded for a session to where its commands can read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TakeDownload {
    /// The session whose folder it goes to. Without one it is the owner's own, and goes to their
    /// downloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<SessionId>,
    /// Its name in the folder that the browser downloads into.
    pub file: String,
    /// What the site calls it.
    pub name: String,
}

impl TakeDownload {
    #[must_use]
    pub fn new(id: Option<SessionId>, file: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id,
            file: file.into(),
            name: name.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TakenDownload {
    /// Where it is now.
    pub path: String,
}

impl TakenDownload {
    #[must_use]
    pub fn new(path: impl Into<String>) -> Self {
        Self { path: path.into() }
    }
}

/// Say whether this app has a browser for the sessions that it does not have open. While any app
/// does, a session that had one before keeps its command, and
/// [`wants_browser`](super::Now::wants_browser) when it needs to be opened for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LendBrowser {
    pub on: bool,
}

impl LendBrowser {
    #[must_use]
    pub fn new(on: bool) -> Self {
        Self { on }
    }
}

/// Ask what the browser holds of some projects.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadBrowserProjects {
    pub projects: Vec<PathBuf>,
    /// Sessions that are about to be deleted, which count as gone in
    /// [`is_unused`](BrowserProject::is_unused).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub without: Vec<SessionId>,
}

impl ReadBrowserProjects {
    #[must_use]
    pub fn new(projects: Vec<PathBuf>) -> Self {
        Self {
            projects,
            without: Vec::new(),
        }
    }

    with_fields!(with_without => without: Vec<SessionId>);
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserProjects {
    /// One for each that was asked for and is there, in that order.
    pub projects: Vec<BrowserProject>,
}

impl BrowserProjects {
    #[must_use]
    pub fn new(projects: Vec<BrowserProject>) -> Self {
        Self { projects }
    }
}

/// What the browser holds of a project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserProject {
    /// As it was asked for.
    pub project: PathBuf,
    /// The profile of its pages, as `browser.proxy` names it.
    pub profile: String,
    /// What the profile takes on the disk.
    pub bytes: u64,
    /// How much of it is only what pages load again.
    pub cache_bytes: u64,
    /// The sites that the owner allowed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<BrowserSite>,
    /// What the config says of sites.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config: Vec<BrowserConfigSite>,
    /// The hosts that have cookies in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cookies: Vec<String>,
    /// Whether the project has no session, archived ones included, so that nobody needs it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_unused: bool,
}

impl BrowserProject {
    #[must_use]
    pub fn new(project: impl Into<PathBuf>, profile: impl Into<String>) -> Self {
        Self {
            project: project.into(),
            profile: profile.into(),
            ..Self::default()
        }
    }
}

/// A site that the owner allowed for a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserSite {
    pub site: String,
    /// When they did, as RFC 3339. None where Servo did not write it down yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
}

impl BrowserSite {
    #[must_use]
    pub fn new(site: impl Into<String>, since: Option<String>) -> Self {
        Self {
            site: site.into(),
            since,
        }
    }
}

/// What a config file says of a site.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BrowserConfigSite {
    pub site: String,
    pub is_allowed: bool,
    pub file: PathBuf,
}

impl BrowserConfigSite {
    #[must_use]
    pub fn new(site: impl Into<String>, is_allowed: bool, file: impl Into<PathBuf>) -> Self {
        Self {
            site: site.into(),
            is_allowed,
            file: file.into(),
        }
    }
}

/// Take back that the browser may open a site for a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ForgetBrowserSite {
    pub project: PathBuf,
    pub site: String,
}

impl ForgetBrowserSite {
    #[must_use]
    pub fn new(project: impl Into<PathBuf>, site: impl Into<String>) -> Self {
        Self {
            project: project.into(),
            site: site.into(),
        }
    }
}

/// Delete the profile of a project, with its cookies and its cache. Its next page begins a new one
/// with another name. No tab may be open in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ClearBrowser {
    pub project: PathBuf,
}

impl ClearBrowser {
    #[must_use]
    pub fn new(project: impl Into<PathBuf>) -> Self {
        Self {
            project: project.into(),
        }
    }
}
