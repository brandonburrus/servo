//! `search` in the config.

use reqwest::Url;
use serde::Deserialize;
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{Error, PluginConfig, Result};

use crate::services::Service;

/// The settings as written.
#[derive(Clone, Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    /// The service that `search` uses: `exa`, `firecrawl`, `tavily`, `searxng`, or `exa-free`
    /// for Exa's free trial, which takes no key and allows a few searches. Without it, Servo asks
    /// at the first search. Only your own config can set it.
    pub(crate) strategy: Option<Service>,
    /// The key for Exa.
    pub(crate) exa: KeySource,
    /// The key for Firecrawl.
    pub(crate) firecrawl: KeySource,
    /// The key for Tavily.
    pub(crate) tavily: KeySource,
    /// Your own SearXNG server.
    pub(crate) searxng: Server,
    /// Whether `fetch` may read a page through your search service when the page needs a
    /// browser. The service then gets the page's address. SearXNG cannot do it.
    pub(crate) page_service: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            strategy: None,
            exa: KeySource::default(),
            firecrawl: KeySource::default(),
            tavily: KeySource::default(),
            searxng: Server::default(),
            page_service: true,
        }
    }
}

/// Where a key comes from.
#[derive(Clone, Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct KeySource {
    /// The environment variable that holds the key. Commands that the model runs do not see it.
    pub(crate) api_key_env: Option<String>,
    /// The name of the stored secret that holds the key. It is `search/` and the name of the
    /// service when neither this nor `api_key_env` is set.
    pub(crate) api_key_secret: Option<String>,
}

/// A server of the owner's.
#[derive(Clone, Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Server {
    /// The address of the server, such as `https://search.example.com`.
    pub(crate) url: Option<String>,
}

/// Where the key of a service is looked up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyPlace<'a> {
    Variable(&'a str),
    /// A stored secret of this name.
    Secret(&'a str),
}

impl Settings {
    pub(crate) fn read(config: &PluginConfig) -> Result<Self> {
        config.parse::<Self>()?.checked()
    }

    /// The settings as the config file has them now.
    pub(crate) fn of(settings: Map<String, Value>) -> Option<Self> {
        let settings: Self = serde_json::from_value(settings.into()).ok()?;
        settings.checked().ok()
    }

    fn checked(self) -> Result<Self> {
        let settings = self;
        for service in Service::ALL {
            let Some(source) = settings.source(service) else {
                continue;
            };
            let id = service.id();
            if source.api_key_env.is_some() && source.api_key_secret.is_some() {
                return Err(Error::Invalid(format!(
                    "search.{id} sets both api_key_env and api_key_secret, which is ambiguous"
                )));
            }
            let names = [&source.api_key_env, &source.api_key_secret];
            if names
                .into_iter()
                .flatten()
                .any(|name| name.trim().is_empty())
            {
                return Err(Error::Invalid(format!("search.{id} names no key")));
            }
        }
        if let Some(url) = &settings.searxng.url {
            server(url).map_err(|why| Error::Invalid(format!("search.searxng.url {why}")))?;
        }
        Ok(settings)
    }

    fn source(&self, service: Service) -> Option<&KeySource> {
        match service {
            Service::Exa => Some(&self.exa),
            Service::Firecrawl => Some(&self.firecrawl),
            Service::Tavily => Some(&self.tavily),
            Service::Searxng | Service::Trial => None,
        }
    }

    /// Where the key of `service` is, for one that takes a key.
    pub(crate) fn key(&self, service: Service) -> Option<KeyPlace<'_>> {
        let source = self.source(service)?;
        Some(match (&source.api_key_env, &source.api_key_secret) {
            (Some(name), _) => KeyPlace::Variable(name),
            (None, Some(name)) => KeyPlace::Secret(name),
            (None, None) => KeyPlace::Secret(service.secret()),
        })
    }

    /// The variables that hold a key.
    pub(crate) fn variables(&self) -> impl Iterator<Item = &str> {
        let sources = [&self.exa, &self.firecrawl, &self.tavily];
        sources
            .into_iter()
            .filter_map(|source| source.api_key_env.as_deref())
    }
}

/// The address of a server as it is used, without a slash at its end, or what is wrong with it.
pub(crate) fn server(typed: &str) -> std::result::Result<String, &'static str> {
    let url = Url::parse(typed.trim()).map_err(|_| "is not a web address")?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("must start with https:// or http://");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not hold a user name or a password");
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("must not hold a ? or a #");
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

#[cfg(test)]
mod tests;
