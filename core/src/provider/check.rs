//! Asking a provider, for free, whether it takes a key, before anything names it.
//!
//! Most providers want the key for their model list, so the list is the check. A
//! gateway shows its list to anyone, so its own free question about the key is asked
//! instead, which also says whether the account has credit left.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures::future::join_all;
use reqwest::Url;
use serde_json::Value;
use servo_agent_plugin_sdk::{
    EndpointSecrets, Error, ListedModel, ProviderEndpoint, ProviderError, ProviderFactory, Result,
    SecretValue,
};

use super::{chat_completions, http, list, model_list_is_public, systemone, wire_endpoint};
use crate::config::{Endpoint, ModelListing, ModelListings, PRESETS, Preset, SYSTEMONE_API};

/// How long the question about a key may take.
const TIMEOUT: Duration = Duration::from_secs(15);

/// The most bytes read of the answer to it.
const MAX_BYTES: usize = 64 * 1024;

/// How long a server on this machine has to say that it is there.
const LOCAL_TIMEOUT: Duration = Duration::from_millis(300);

/// What a provider said about a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyVerdict {
    /// It took the key.
    Accepted,
    /// It took the key, and the account has no credit left.
    NoCredit,
    /// It has no free question that needs the key, so nothing was learned.
    NotChecked,
    /// It is a server on this machine, which needs none.
    Unneeded,
}

/// A provider that answered.
#[derive(Clone, Debug)]
pub struct ProviderCheck {
    /// The models it lists.
    pub listing: ModelListing,
    /// What it said about the key.
    pub key: KeyVerdict,
}

/// Ask the provider at `endpoint` for its models, and whether it takes `key`. Nothing is
/// written, and nothing here costs money.
///
/// # Errors
///
/// No factory of `factories` speaks its API, the key was refused, or it could not be
/// reached. No error repeats the key.
pub async fn check_provider(
    factories: &BTreeMap<String, Arc<dyn ProviderFactory>>,
    endpoint: &Endpoint,
    key: &SecretValue,
) -> Result<ProviderCheck> {
    let factory = lister(factories, &endpoint.api).ok_or_else(|| {
        let known: Vec<&str> = factories.keys().map(String::as_str).collect();
        Error::Invalid(format!(
            "no enabled plugin implements api {} (registered: {})",
            endpoint.api,
            known.join(", ")
        ))
    })?;
    let keyed = wire_endpoint(endpoint, key, "servo");
    // First, because a list that anyone may read says nothing of a wrong key.
    let public = model_list_is_public(&endpoint.base_url);
    let asked = match key_question(&endpoint.base_url) {
        Some(url) if public => Some(ask_about_key(&url, &keyed).await?),
        _ => None,
    };
    let listing = ask_for_models(factory.as_ref(), &keyed).await?;
    let key = match asked {
        Some(verdict) => verdict,
        None if endpoint.key == crate::config::KeySource::Unneeded => KeyVerdict::Unneeded,
        None if public || listing.models().is_none() => KeyVerdict::NotChecked,
        None => KeyVerdict::Accepted,
    };
    Ok(ProviderCheck { listing, key })
}

/// What asks an endpoint that speaks `api` for its models. A decision model's API has no
/// provider factory, because nothing converses over it.
pub(super) fn lister(
    factories: &BTreeMap<String, Arc<dyn ProviderFactory>>,
    api: &str,
) -> Option<Arc<dyn ProviderFactory>> {
    match factories.get(api) {
        Some(factory) => Some(Arc::clone(factory)),
        None if api == SYSTEMONE_API => Some(Arc::new(systemone::SystemOneModels)),
        None => None,
    }
}

/// The models `keyed` lists now, without anything that could carry its key.
pub(super) async fn ask_for_models(
    factory: &dyn ProviderFactory,
    keyed: &ProviderEndpoint,
) -> Result<ModelListing> {
    let secrets = EndpointSecrets::from_endpoint(keyed);
    let base_url = keyed.base_url.as_deref().unwrap_or_default();
    let models = factory
        .list_models(keyed, list::format_of(base_url))
        .await
        // The built-in APIs have named the address and cut the endpoint's own
        // links already, and doing that again would cut the address too.
        .map_err(|error| http::clean_error(error, |text| secrets.scrub(text)))?
        .map(|models| list::kept(models, &EndpointSecrets::of_sign_in(keyed)));
    Ok(ModelListing::new(models, SystemTime::now()))
}

/// Where the gateway at `base_url` answers for free about the key it was asked with.
fn key_question(base_url: &str) -> Option<String> {
    let url = Url::parse(base_url).ok()?;
    let path = match url.host_str()? {
        "openrouter.ai" => "/key",
        "ai-gateway.vercel.sh" => "/credits",
        _ => return None,
    };
    Some(http::endpoint_url(base_url, path))
}

async fn ask_about_key(url: &str, keyed: &ProviderEndpoint) -> Result<KeyVerdict> {
    let secrets = EndpointSecrets::from_endpoint(keyed);
    let client = super::shared_http_client(url)
        .map_err(|error| Error::Other(format!("could not build the http client: {error}")))?;
    let request = client
        .get(url)
        .headers(http::build_headers(&keyed.headers)?)
        .headers(super::bearer(keyed.api_key.as_deref().unwrap_or_default())?)
        .header("accept", "application/json");
    let answer = async {
        let mut response = request
            .send()
            .await
            .map_err(|error| http::transport(error, url, &secrets))?;
        let status = response.status();
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| http::transport(error, url, &secrets))?
        {
            if body.len() + chunk.len() > MAX_BYTES {
                break;
            }
            body.extend_from_slice(&chunk);
        }
        if status.is_success() {
            return Ok(verdict(&serde_json::from_slice(&body).unwrap_or_default()));
        }
        let raw = String::from_utf8_lossy(&body);
        let status = status.as_u16();
        Err(http::status_error::<chat_completions::Reply>(
            status, None, &raw, url, &secrets,
        ))
    };
    tokio::time::timeout(TIMEOUT, answer)
        .await
        .unwrap_or_else(|_| {
            Err(ProviderError::Timeout(format!(
                "the provider did not answer within {}s",
                TIMEOUT.as_secs()
            ))
            .into())
        })
}

/// What the answer to [`key_question`] says. A key with no limit of its own states
/// `null`, which is not an empty one.
fn verdict(answer: &Value) -> KeyVerdict {
    let number = |value: &Value| {
        value
            .as_f64()
            .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
    };
    let left = answer
        .pointer("/data/limit_remaining")
        .or_else(|| answer.get("balance"))
        .and_then(number);
    match left {
        Some(left) if left <= 0.0 => KeyVerdict::NoCredit,
        _ => KeyVerdict::Accepted,
    }
}

/// The servers of the local presets that answer on this machine now, each with the
/// models it serves. None is asked anywhere else, and none is waited for long.
pub async fn running_locally() -> Vec<(&'static Preset, Vec<ListedModel>)> {
    let servers = PRESETS.iter().filter(|preset| preset.is_local());
    let asked = servers.map(|preset| async move {
        let models = local_models(preset.base_url).await?;
        Some((preset, models))
    });
    join_all(asked).await.into_iter().flatten().collect()
}

/// What the server at `base_url` serves, or `None` when nothing there answers with a
/// list of models.
async fn local_models(base_url: &str) -> Option<Vec<ListedModel>> {
    let endpoint =
        ProviderEndpoint::new(crate::config::DEFAULT_API).with_base_url(Some(base_url.to_owned()));
    let listing = ask_for_models(&super::ChatCompletionsFactory, &endpoint);
    let listing = tokio::time::timeout(LOCAL_TIMEOUT, listing).await.ok()?;
    listing.ok()?.models().map(<[ListedModel]>::to_vec)
}

/// Keep what a provider listed when it was checked, where a session looks for it.
///
/// # Errors
///
/// The I/O error that stopped it.
pub fn keep_listing(
    env: &BTreeMap<String, String>,
    endpoint: &Endpoint,
    listing: &ModelListing,
) -> std::io::Result<()> {
    ModelListings::under_home(env).save(endpoint, listing)
}

#[cfg(test)]
mod tests;
