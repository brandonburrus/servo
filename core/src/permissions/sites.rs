//! Asking the owner what the model may do in the browser of an app.
//!
//! The contract is `spec/tech/browser.md#which-sites`.

use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{
    AskingAgent, BrowserAllowed, CallId, Error, GrantDecision, GrantRequest, HostPort, Result,
};
use tokio_util::sync::CancellationToken;

use super::Permissions;
use super::asking::Answered;
use crate::session::Nobody;

impl Permissions {
    /// Whether the model may do what `wants` says, or a page load from a site, asking the owner when no configuration or
    /// earlier answer settles it.
    pub(crate) async fn ask_browser(
        &self,
        wants: GrantRequest,
        call_id: Option<&CallId>,
        agent: Option<&AskingAgent>,
        cancel: &CancellationToken,
    ) -> Result<BrowserAllowed> {
        // The canvas plugin has its own settings for these, and keeps the answer.
        if let GrantRequest::PageSite { site, .. } = &wants {
            let refused = format!("the user did not allow {site}");
            return Ok(match self.ask_owner(wants, call_id, agent, cancel).await? {
                Answered::Allowed(decision) => BrowserAllowed::for_long(decision),
                Answered::Refused => BrowserAllowed::refused(refused),
                Answered::Nobody => BrowserAllowed::refused(Nobody::WHY),
            });
        }
        let name = match &wants {
            GrantRequest::Site { site, .. }
            | GrantRequest::Script { site, .. }
            | GrantRequest::Upload { site, .. }
            | GrantRequest::Download { site, .. } => site,
            _ => return Err(Error::Invalid("a browser does not need this".to_owned())),
        };
        let site = HostPort::parse(name)
            .filter(|site| !site.host.starts_with("*."))
            .ok_or_else(|| Error::Invalid(format!("{name} does not name one site")))?;
        match self.settled(&site) {
            Some(false) => {
                let refused = format!("the user's settings do not allow {name}");
                return Ok(BrowserAllowed::refused(refused));
            }
            Some(true) if matches!(wants, GrantRequest::Site { .. }) => {
                return Ok(BrowserAllowed::for_long(GrantDecision::Session));
            }
            _ => {}
        }
        let refused = match &wants {
            GrantRequest::Site { .. } => format!("the user did not allow {name}"),
            GrantRequest::Script { .. } => "the user did not allow this script".to_owned(),
            GrantRequest::Download { .. } => "the user did not allow this download".to_owned(),
            _ => "the user did not allow giving files to this page".to_owned(),
        };
        let answered = self.ask_owner(wants, call_id, agent, cancel).await?;
        Ok(match answered {
            Answered::Allowed(decision) => BrowserAllowed::for_long(decision),
            Answered::Refused => BrowserAllowed::refused(refused),
            Answered::Nobody => BrowserAllowed::refused(Nobody::WHY),
        })
    }

    /// What the configuration and the owner's earlier answers say of `site`. A denial wins, and
    /// holds for each port.
    fn settled(&self, site: &HostPort) -> Option<bool> {
        let port = site.port.unwrap_or(443);
        let project = self.project_sites();
        let state = self.look();
        let mut is_allowed = false;
        for rule in &state.sites {
            let Some(names) = HostPort::parse(&rule.site) else {
                continue;
            };
            if !rule.is_allowed && names.matches(&site.host, port) {
                return Some(false);
            }
            is_allowed |= rule.is_allowed && names.is_site(&site.host, port);
        }
        let mut given = state.chose.granted.sites.iter().chain(&project);
        is_allowed |= given.any(|given| {
            HostPort::parse(given).is_some_and(|given| given.is_site(&site.host, port))
        });
        is_allowed.then_some(true)
    }
}

/// Where `files` really are, which a page is given. One that commands may not read is refused, and
/// without a list of those only what is inside `cwd` may go.
pub(crate) fn files_to_give(
    files: &[String],
    cwd: Option<&Path>,
    denied: Option<&[PathBuf]>,
) -> Result<Vec<String>> {
    let refuse = |file: &str, why: &str| Err(Error::Invalid(format!("{file} {why}")));
    if files.is_empty() {
        return Err(Error::Invalid("no file was named".to_owned()));
    }
    let cwd = cwd.and_then(|cwd| cwd.canonicalize().ok());
    let mut found = Vec::new();
    for file in files {
        if !Path::new(file).is_absolute() {
            return refuse(file, "is not a whole path");
        }
        let real = match Path::new(file).canonicalize() {
            Ok(real) => real,
            Err(error) => return refuse(file, &format!("could not be read: {error}")),
        };
        let is_denied = match denied {
            Some(denied) => denied.iter().any(|denied| {
                let resolved = denied.canonicalize();
                real.starts_with(denied) || resolved.is_ok_and(|denied| real.starts_with(denied))
            }),
            None => cwd.as_ref().is_none_or(|cwd| !real.starts_with(cwd)),
        };
        if is_denied {
            return refuse(file, "is one that commands may not read");
        }
        if !real.is_file() {
            return refuse(file, "is not a file");
        }
        match real.to_str() {
            Some(real) => found.push(real.to_owned()),
            None => return refuse(file, "has a name that cannot be passed on"),
        }
    }
    Ok(found)
}
