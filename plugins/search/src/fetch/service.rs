//! A page through the owner's search service, for a site that wants to see a browser.
//!
//! The service gets the address and nothing else, and it is asked only where the session could
//! reach any site by itself.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use servo_agent_plugin_sdk::{NetworkMode, SessionOps, Warning};

use super::address::Address;
use super::command::{Served, Service as Reads};
use super::markdown::{count_letters, tidy};
use super::page::{LONGEST, Page};
use crate::ID;
use crate::command::SearchCommand;
use crate::http::Failure;
use crate::services::{Access, Service, page_request};
use crate::state;

/// Reads pages with what `search` is set up with.
pub(crate) struct Pages(pub(crate) Arc<SearchCommand>);

#[async_trait]
impl Reads for Pages {
    async fn page(&self, address: &Address, session: &Arc<dyn SessionOps>) -> Option<Served> {
        if !self.0.settings.page_service || is_limited(session.as_ref()) {
            return None;
        }
        let held = state::of(session.as_ref());
        let access = self.0.access(session.as_ref(), &held).await?.ok()?;
        let service = access.service();
        let request = page_request(&access, address.as_str());
        if matches!(access, Access::Server(_) | Access::Trial) {
            return None;
        }
        let name = service.name();
        let answer = match request {
            Some(request) => self.0.web.ask(&access, request).await,
            None => Err(Failure::Key),
        };
        let reply = match answer {
            Ok(reply) => reply,
            Err(failure) => {
                let why = match failure {
                    Failure::Limit => "its limit is reached".to_owned(),
                    Failure::Key => "it did not accept the key".to_owned(),
                    Failure::NoJson | Failure::Network => "its reply could not be read".to_owned(),
                    Failure::NoAnswer(why) => {
                        return Some(Err(format!("{name} was asked too, but {why}.")));
                    }
                };
                // The owner can do something about these.
                let message = format!("{name} did not read a web page: {why}");
                if held.tells(&message) {
                    let hint = "Check your account there, or set search.page_service to false";
                    let warning = Warning::new(&message, hint);
                    let _ = session.warn_owner(ID, &warning).await;
                }
                return Some(Err(format!(
                    "{name} was asked too, but {why}. The user was told."
                )));
            }
        };
        let read = read(service, &reply).filter(|(_, text)| count_letters(text) > 0);
        Some(match read {
            Some((_, text)) if text.len() > LONGEST => {
                Err(format!("{name} was asked too, but the page is too large."))
            }
            Some((title, text)) => Ok((
                name.to_owned(),
                Page {
                    from: address.clone(),
                    title,
                    text,
                    through: Some(name.to_owned()),
                },
            )),
            None => Err(format!("{name} was asked too, and got no text either.")),
        })
    }
}

/// Whether there is a site that the session may not reach. The service would.
fn is_limited(session: &dyn SessionOps) -> bool {
    session.sandbox().is_some_and(|posture| {
        posture.network.mode != NetworkMode::Open || !posture.network.deny.is_empty()
    })
}

/// The title and the text in the reply of `service`.
fn read(service: Service, reply: &Value) -> Option<(Option<String>, String)> {
    let first = || reply.get("results")?.as_array()?.first();
    let (page, text, title) = match service {
        Service::Tavily => (first()?, "raw_content", None),
        Service::Firecrawl => {
            let page = reply.get("data")?;
            (page, "markdown", page.pointer("/metadata/title"))
        }
        Service::Exa => {
            let page = first()?;
            (page, "text", page.get("title"))
        }
        Service::Searxng | Service::Trial => return None,
    };
    // Firecrawl reads the page of an error too, and says so beside it.
    let status = page.pointer("/metadata/statusCode").and_then(Value::as_u64);
    if status.is_some_and(|status| status >= 400) {
        return None;
    }
    let title = title.and_then(Value::as_str).map(str::trim);
    let title = title.filter(|title| !title.is_empty());
    let text = tidy(page.get(text)?.as_str()?);
    Some((title.map(str::to_owned), text))
}

#[cfg(test)]
mod tests;
