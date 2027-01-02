//! What the owner may grant a running session for something the sandbox keeps
//! out of reach, such as a job listening on a local port, or a site in an app's browser.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::id_type;

id_type! {
    /// Identifies one grant request, so an answer applies to that request and no
    /// other.
    GrantId
}

/// What the owner is asked to grant.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum GrantRequest {
    /// This job may listen on these ports of this computer.
    #[non_exhaustive]
    Listen {
        /// The ports the job named, in order.
        ports: Vec<u16>,
        /// The job's command, as it is shown to the owner, already redacted.
        command: String,
    },
    /// The model may read, click, and type on this site in the browser of an app.
    #[non_exhaustive]
    Site {
        /// The host, with its port when that is not the usual one.
        site: String,
        /// Where the model wants to go there.
        address: String,
    },
    /// The model may run this script in a page of this site.
    #[non_exhaustive]
    Script { site: String, script: String },
    /// The model may give these files to a page of this site.
    #[non_exhaustive]
    Upload { site: String, files: Vec<String> },
    /// A page that the model made may load from this site, and send there what it holds.
    #[non_exhaustive]
    PageSite {
        /// The title of the page.
        page: String,
        /// The host, which is reached with `https`.
        site: String,
    },
    /// A page of this site may put this file into the folder of the session.
    #[non_exhaustive]
    Download {
        site: String,
        /// Where the file comes from.
        address: String,
        name: String,
        /// How many bytes it has, when the site says so.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
    },
}

impl GrantRequest {
    /// A request for a job to listen on `ports`.
    #[must_use]
    pub fn listen(ports: Vec<u16>, command: impl Into<String>) -> Self {
        Self::Listen {
            ports,
            command: command.into(),
        }
    }

    /// A request to go to `address`, which is on `site`.
    #[must_use]
    pub fn site(site: impl Into<String>, address: impl Into<String>) -> Self {
        Self::Site {
            site: site.into(),
            address: address.into(),
        }
    }

    /// A request to run `script` in a page of `site`.
    #[must_use]
    pub fn script(site: impl Into<String>, script: impl Into<String>) -> Self {
        Self::Script {
            site: site.into(),
            script: script.into(),
        }
    }

    /// A request to give `files` to a page of `site`.
    #[must_use]
    pub fn upload(site: impl Into<String>, files: Vec<String>) -> Self {
        Self::Upload {
            site: site.into(),
            files,
        }
    }

    /// A request for the page `page` to load from `site`.
    #[must_use]
    pub fn page_site(page: impl Into<String>, site: impl Into<String>) -> Self {
        Self::PageSite {
            page: page.into(),
            site: site.into(),
        }
    }

    /// A request to download `name`, which `site` says has `size` bytes, from `address`.
    #[must_use]
    pub fn download(
        site: impl Into<String>,
        address: impl Into<String>,
        name: impl Into<String>,
        size: Option<u64>,
    ) -> Self {
        Self::Download {
            site: site.into(),
            address: address.into(),
            name: name.into(),
            size,
        }
    }

    /// The question a surface shows the owner.
    #[must_use]
    pub fn question(&self) -> String {
        match self {
            Self::Listen { ports, .. } => match ports.as_slice() {
                [one] => format!("Let this job listen on port {one}?"),
                many => format!(
                    "Let this job listen on ports {}?",
                    many.iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            },
            Self::Site { site, .. } => format!("Open {site} in the browser?"),
            Self::Script { site, .. } => format!("Run this script in the page of {site}?"),
            Self::Upload { site, files } if files.len() == 1 => {
                format!("Give this file to {site}?")
            }
            Self::Upload { site, .. } => format!("Give these files to {site}?"),
            Self::PageSite { page, site } => {
                format!("Let \u{201c}{page}\u{201d} load from {site}?")
            }
            Self::Download { site, name, .. } => format!("Download {name} from {site}?"),
        }
    }

    /// The detail line a surface shows below the question, when there is one.
    #[must_use]
    pub fn detail(&self) -> Option<Cow<'_, str>> {
        Some(match self {
            Self::Listen { command, .. } => Cow::Borrowed(command),
            Self::Site { address, .. } | Self::Download { address, .. } => Cow::Borrowed(address),
            Self::Script { script, .. } => Cow::Borrowed(script),
            Self::Upload { files, .. } => Cow::Owned(files.join(", ")),
            Self::PageSite { .. } => {
                Cow::Borrowed("The page can also send there whatever is on it.")
            }
        })
    }

    /// The same request with each text that came from the model or a page passed through `redact`.
    /// What the answer is kept by, a port or a site, stays as it is.
    #[must_use]
    pub fn redacted(self, redact: impl Fn(&str) -> String) -> Self {
        match self {
            Self::Listen { ports, command } => Self::listen(ports, redact(&command)),
            Self::Site { site, address } => Self::site(site, redact(&address)),
            Self::Script { site, script } => Self::script(site, redact(&script)),
            Self::Upload { site, files } => {
                Self::upload(site, files.iter().map(|file| redact(file)).collect())
            }
            Self::PageSite { page, site } => Self::page_site(redact(&page), site),
            Self::Download {
                site,
                address,
                name,
                size,
            } => Self::download(site, redact(&address), redact(&name), size),
        }
    }

    /// What a run without anybody to ask was refused, for a list of such things.
    #[must_use]
    pub fn wanted(&self) -> String {
        match self {
            Self::Listen { ports, .. } => {
                let noun = if ports.len() == 1 { "port" } else { "ports" };
                let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
                format!("listening on {noun} {}", ports.join(", "))
            }
            Self::Site { site, .. } => format!("opening {site}"),
            Self::Script { site, .. } => format!("running a script on {site}"),
            Self::Upload { site, .. } => format!("giving files to {site}"),
            Self::PageSite { page, site } => {
                format!("loading from {site} in \u{201c}{page}\u{201d}")
            }
            Self::Download { site, name, .. } => format!("downloading {name} from {site}"),
        }
    }

    /// The answers there are, from the narrowest to the widest. What is asked each time cannot be
    /// allowed for longer.
    #[must_use]
    pub fn choices(&self) -> &'static [GrantDecision] {
        const ALL: [GrantDecision; 4] = [
            GrantDecision::Deny,
            GrantDecision::Once,
            GrantDecision::Session,
            GrantDecision::Project,
        ];
        match self {
            Self::Listen { .. } | Self::Site { .. } => &ALL,
            Self::Script { .. }
            | Self::Upload { .. }
            | Self::PageSite { .. }
            | Self::Download { .. } => &ALL[..2],
        }
    }
}

/// What the owner answered about a grant request.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GrantDecision {
    /// No.
    Deny,
    /// Yes, for this one use.
    Once,
    /// Yes, for this session.
    Session,
    /// Yes, and kept for this project.
    Project,
}

impl GrantDecision {
    /// The spelling events and wire types use.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        crate::wire_name(&self)
    }
}
