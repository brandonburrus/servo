//! The services. Each builds one request and reads one reply, and nothing outside this file
//! knows how any of them does it.

use jiff::{SignedDuration, Timestamp};
use reqwest::header::{HeaderName, HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::SecretValue;

use crate::arguments::{Query, Since};
use crate::text::Found;
use crate::trial;

/// The most characters of one excerpt, for a service that can be told.
pub(crate) const EXCERPT: usize = 1_500;

/// Who answers a search.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub(crate) enum Service {
    Tavily,
    Firecrawl,
    Exa,
    Searxng,
    /// Exa without a key, which allows a few searches.
    #[serde(rename = "exa-free")]
    Trial,
}

/// A service with what it takes to use it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    /// One that takes a key.
    Key(Service, SecretValue),
    /// The SearXNG server at this address.
    Server(String),
    /// Exa's free trial takes nothing.
    Trial,
}

impl Access {
    pub(crate) fn service(&self) -> Service {
        match self {
            Self::Key(service, _) => *service,
            Self::Server(_) => Service::Searxng,
            Self::Trial => Service::Trial,
        }
    }
}

/// A request to a service.
#[derive(Debug)]
pub(crate) struct Request {
    pub(crate) path: &'static str,
    /// The header with the key.
    pub(crate) key: Option<(HeaderName, HeaderValue)>,
    pub(crate) sends: Sends,
    /// Whether it is for a whole page, which takes longer and is longer.
    pub(crate) is_page: bool,
}

#[derive(Debug)]
pub(crate) enum Sends {
    Json(Value),
    Parameters(Vec<(&'static str, String)>),
}

impl Service {
    /// Those that the owner can set up, in the order that they see them.
    pub(crate) const ALL: [Self; 4] = [Self::Tavily, Self::Firecrawl, Self::Exa, Self::Searxng];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Tavily => "tavily",
            Self::Firecrawl => "firecrawl",
            Self::Exa => "exa",
            Self::Searxng => "searxng",
            Self::Trial => "exa-free",
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Tavily => "Tavily",
            Self::Firecrawl => "Firecrawl",
            Self::Exa | Self::Trial => "Exa",
            Self::Searxng => "SearXNG",
        }
    }

    /// The name that its key is stored under.
    pub(crate) fn secret(self) -> &'static str {
        match self {
            Self::Tavily => "search/tavily",
            Self::Firecrawl => "search/firecrawl",
            Self::Exa => "search/exa",
            Self::Searxng => "search/searxng",
            Self::Trial => "search/exa-free",
        }
    }

    /// Where it is, for one that is at the same address for everybody.
    pub(crate) fn address(self) -> &'static str {
        match self {
            Self::Tavily => "https://api.tavily.com",
            Self::Firecrawl => "https://api.firecrawl.dev",
            Self::Exa => "https://api.exa.ai",
            Self::Searxng => "",
            Self::Trial => "https://mcp.exa.ai",
        }
    }

    /// The option of `query` that it has no way to follow.
    pub(crate) fn lacks(self, query: &Query) -> Option<&'static str> {
        if self != Self::Searxng {
            return None;
        }
        if !query.sites.is_empty() {
            return Some("--site");
        }
        if !query.excluded.is_empty() {
            return Some("--exclude");
        }
        (query.since == Some(Since::Week)).then_some("--since week")
    }

    /// Whether `status` says that no more searches are allowed.
    pub(crate) fn is_limit(self, status: u16) -> bool {
        status == 429
            || match self {
                Self::Tavily => matches!(status, 432 | 433),
                Self::Firecrawl | Self::Exa => status == 402,
                Self::Searxng | Self::Trial => false,
            }
    }
}

fn bearer(key: &SecretValue) -> Option<(HeaderName, HeaderValue)> {
    let value = secret_header(&format!("Bearer {}", key.expose_secret()))?;
    Some((reqwest::header::AUTHORIZATION, value))
}

/// The request for the text of the page at `address`. `None` for a server and the free trial,
/// which read none, and for a key that no header takes.
pub(crate) fn page_request(access: &Access, address: &str) -> Option<Request> {
    let Access::Key(service, key) = access else {
        return None;
    };
    let (path, key, body) = match service {
        Service::Tavily => (
            "/extract",
            bearer(key)?,
            // The basic depth does not run the scripts of a page.
            json!({ "urls": [address], "extract_depth": "advanced", "format": "markdown" }),
        ),
        Service::Firecrawl => (
            "/v2/scrape",
            bearer(key)?,
            json!({
                "url": address,
                "formats": ["markdown"],
                "onlyMainContent": true,
                "storeInCache": false,
            }),
        ),
        Service::Exa => (
            "/contents",
            (
                HeaderName::from_static("x-api-key"),
                secret_header(key.expose_secret())?,
            ),
            json!({ "urls": [address], "text": true }),
        ),
        Service::Searxng | Service::Trial => return None,
    };
    Some(Request {
        path,
        key: Some(key),
        sends: Sends::Json(body),
        is_page: true,
    })
}

/// The day before which nothing is wanted.
pub(crate) fn start(since: Since) -> String {
    let start = Timestamp::now() - SignedDuration::from_hours(24 * since.days());
    start.to_string()
}

/// The request for `query`. `None` when the key cannot be one, since no header takes it.
pub(crate) fn request(access: &Access, query: &Query) -> Option<Request> {
    let words = &query.words;
    Some(match access {
        Access::Key(Service::Tavily, key) => {
            let mut body = json!({
                "query": words,
                "max_results": query.limit,
                "search_depth": "basic",
            });
            put_hosts(&mut body, query, "include_domains", "exclude_domains");
            if let Some(since) = query.since {
                body["time_range"] = since.as_str().into();
            }
            Request {
                path: "/search",
                key: Some(bearer(key)?),
                sends: Sends::Json(body),
                is_page: false,
            }
        }
        Access::Key(Service::Firecrawl, key) => {
            let mut body = json!({ "query": words, "limit": query.limit });
            put_hosts(&mut body, query, "includeDomains", "excludeDomains");
            if let Some(since) = query.since {
                body["tbs"] = format!("qdr:{}", &since.as_str()[..1]).into();
            }
            Request {
                path: "/v2/search",
                key: Some(bearer(key)?),
                sends: Sends::Json(body),
                is_page: false,
            }
        }
        Access::Key(_, key) => {
            let mut body = json!({
                "query": words,
                "numResults": query.limit,
                "contents": { "highlights": { "maxCharacters": EXCERPT } },
            });
            put_hosts(&mut body, query, "includeDomains", "excludeDomains");
            if let Some(since) = query.since {
                body["startPublishedDate"] = start(since).into();
            }
            let name = HeaderName::from_static("x-api-key");
            Request {
                path: "/search",
                key: Some((name, secret_header(key.expose_secret())?)),
                sends: Sends::Json(body),
                is_page: false,
            }
        }
        Access::Trial => trial::request(query),
        Access::Server(_) => {
            let mut parameters = vec![("format", "json".to_owned()), ("q", words.clone())];
            if let Some(since) = query.since {
                parameters.push(("time_range", since.as_str().to_owned()));
            }
            Request {
                path: "/search",
                key: None,
                sends: Sends::Parameters(parameters),
                is_page: false,
            }
        }
    })
}

fn secret_header(value: &str) -> Option<HeaderValue> {
    let mut value = HeaderValue::from_str(value).ok()?;
    value.set_sensitive(true);
    Some(value)
}

pub(crate) fn put_hosts(body: &mut Value, query: &Query, only: &str, never: &str) {
    for (name, hosts) in [(only, &query.sites), (never, &query.excluded)] {
        if !hosts.is_empty() {
            body[name] = hosts.clone().into();
        }
    }
}

/// The results in a reply, at most `limit`. `None` when it is not the reply of `service`.
pub(crate) fn results(service: Service, reply: &Value, limit: usize) -> Option<Vec<Found>> {
    let list = match service {
        // It leaves the list out when nothing matches.
        Service::Firecrawl => match reply.get("data")?.as_object()?.get("web") {
            Some(web) => web.as_array()?,
            None => return Some(Vec::new()),
        },
        _ => reply.get("results")?.as_array()?,
    };
    let text = |result: &Value, name: &str| {
        let text = result.get(name).and_then(Value::as_str);
        text.unwrap_or_default().to_owned()
    };
    let read = |result: &Value| {
        let excerpt = match service {
            Service::Tavily | Service::Searxng => text(result, "content"),
            Service::Firecrawl => text(result, "description"),
            Service::Exa | Service::Trial => {
                let parts = result.get("highlights").and_then(Value::as_array);
                let parts = parts.into_iter().flatten().filter_map(Value::as_str);
                parts.collect::<Vec<_>>().join(" … ")
            }
        };
        let date = match service {
            Service::Tavily => "published_date",
            _ => "publishedDate",
        };
        let date = result.get(date).and_then(Value::as_str);
        Found::new(&text(result, "title"), &text(result, "url"), date, &excerpt)
    };
    Some(list.iter().filter_map(read).take(limit).collect())
}

#[cfg(test)]
mod tests;
