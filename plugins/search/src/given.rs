//! The web as a program opened it to its own agent: hosts and a service of the program's, and
//! none of the owner's.

use std::sync::Arc;

use servo_agent_sdk::protocol::rpc::{DescribedAgent, DescribedSearch, DescribedWeb};
use servo_agent_sdk::{
    HostPort, NetworkMode, NetworkPolicy, PluginConfig, Registry, Result, SecretValue,
};

use crate::command::SearchCommand;
use crate::fetch::{Fetch, Known, Place, Typed};
use crate::http::Web;
use crate::services::{Access, Service};
use crate::settings::{Settings, server};

/// Whether `search` can be used, asked before a session is opened.
///
/// # Errors
///
/// A key that is empty, and an address that is not one of a server.
pub fn check(search: &DescribedSearch) -> std::result::Result<(), String> {
    access(search).map(drop)
}

fn access(search: &DescribedSearch) -> std::result::Result<Access, String> {
    let (service, key) = match search {
        DescribedSearch::Exa { key } => (Service::Exa, key),
        DescribedSearch::Firecrawl { key } => (Service::Firecrawl, key),
        DescribedSearch::Tavily { key } => (Service::Tavily, key),
        DescribedSearch::Searxng { url } => {
            let address = server(url).map_err(|why| format!("the address of SearXNG {why}"))?;
            return Ok(Access::Server(address));
        }
        _ => return Err("this version of Servo does not know the search service".to_owned()),
    };
    if key.reveal().trim().is_empty() {
        return Err(format!("the key for {} is empty", service.name()));
    }
    Ok(Access::Key(
        service,
        SecretValue::new(key.reveal().to_owned()),
    ))
}

/// Add the commands for `web` of `agent`.
pub(crate) fn add(
    registry: &mut Registry,
    config: &PluginConfig,
    agent: &DescribedAgent,
    web: &DescribedWeb,
) -> Result<()> {
    let known = Arc::new(Known::default());
    if let Some(search) = &web.search {
        let given = access(search).map_err(servo_agent_sdk::Error::Invalid)?;
        registry.command(Arc::new(SearchCommand {
            settings: Settings::read(config)?,
            known: Arc::clone(&known),
            secrets: config.host().secrets(),
            web: Web::default(),
            variable: |_| None,
            given: Some(given),
        }));
        registry.hook_session_end(Arc::new(crate::Forgets));
    }
    let place = Place::OfAgent {
        network: web.allow_hosts.as_deref().map(only),
        has_shell: agent.shell.is_some(),
    };
    registry.command(Arc::new(Fetch::new(Arc::clone(&known), None).at(place)));
    registry.hook_user_message(Arc::new(Typed(known)));
    Ok(())
}

/// The rules that let nothing but `hosts` be reached.
fn only(hosts: &[String]) -> NetworkPolicy {
    let hosts = hosts.iter().filter_map(|host| HostPort::parse(host));
    let mut rules = NetworkPolicy::default();
    rules.mode = NetworkMode::Allowlist;
    rules.allow = hosts.collect();
    rules
}

#[cfg(test)]
mod tests;
