//! Setting a provider up, checking its key, and taking one out.
//!
//! `servo provider` and the terminal surface's `/provider` share these, so both refuse
//! the same things, ask a provider the same free question, and write the same entry.

use std::collections::BTreeMap;
use std::sync::Arc;

use servo_agent_core::{
    Endpoint, KeySource, ModelListing, NewProvider, PluginSet, Preset, ProviderCheck,
    ProviderConfig, RuntimeSelection, SYSTEMONE_API, Sources, user_file_setting,
};
use servo_agent_plugin_sdk::{Error, ErrorKind, ProviderFactory, SecretStore, SecretValue};

use crate::args::Fail;

pub(crate) mod admin;
pub(crate) mod reviewers;

use crate::{config, secrets};

/// A provider about to be added, with a key to keep when one was handed over.
#[derive(Debug)]
pub(crate) struct Adding {
    pub(crate) provider: NewProvider,
    /// Stored as `provider/<name>` once the provider has taken it.
    pub(crate) key: Option<SecretValue>,
}

/// A provider that was added.
#[derive(Debug)]
pub(crate) struct Added {
    pub(crate) endpoint: Endpoint,
    /// The config file that now names it.
    pub(crate) path: String,
}

/// The factories of the enabled plugins, by the API each speaks.
fn factories(plugins: &PluginSet) -> BTreeMap<String, Arc<dyn ProviderFactory>> {
    plugins
        .contributions()
        .providers()
        .iter()
        .map(|registered| registered.item_arc())
        .map(|factory| (factory.api().to_owned(), factory))
        .collect()
}

/// The preset or address `named` is, as an entry that is not whole yet.
pub(crate) fn identify(named: &str) -> Result<NewProvider, Fail> {
    if let Some(preset) = Preset::named(named).or_else(|| Preset::at(named)) {
        return Ok(NewProvider::of(preset));
    }
    if !named.contains("://") {
        let known: Vec<&str> = servo_agent_core::PRESETS
            .iter()
            .map(|preset| preset.name)
            .collect();
        return Err(Fail::new(
            format!("{named} is not a provider Servo has a preset for"),
            format!(
                "use one of {}, or give the provider's URL",
                known.join(", ")
            ),
        ));
    }
    Ok(NewProvider {
        name: String::new(),
        preset: None,
        api: None,
        base_url: Some(named.to_owned()),
        api_key_env: None,
        model: None,
        default: false,
        effort: None,
        reviewer: None,
        permissions: None,
    })
}

/// The variables of `preset` that are set in `env`.
pub(crate) fn variables_set<'p>(
    preset: Option<&'p Preset>,
    env: &BTreeMap<String, String>,
) -> Vec<&'p str> {
    let names = preset.map_or(&[][..], |preset| preset.key_env);
    names
        .iter()
        .copied()
        .filter(|name| env.get(*name).is_some_and(|value| !value.is_empty()))
        .collect()
}

/// Whether `model` is a decision model of this provider, which only answers questions.
pub(crate) fn decides(provider: &NewProvider, model: &str) -> bool {
    let by_default = || provider.preset.is_some_and(|preset| preset.decides(model));
    provider
        .api
        .as_deref()
        .map_or_else(by_default, |api| api == SYSTEMONE_API)
}

fn no_conversation(model: &str) -> Fail {
    Fail::new(
        format!("{model} is a decision model, which cannot hold a conversation"),
        "leave out --default, and set model.permissions to have it review commands",
    )
}

/// Refuse what could not be added, before anyone is asked for a key or a provider for
/// its models. The answer is where the provider will be asked.
pub(crate) fn refuse(
    sources: &Sources,
    plugins: &PluginSet,
    provider: &NewProvider,
) -> Result<Endpoint, Fail> {
    servo_agent_core::check_provider_name(&provider.name)?;
    let key = ["providers".to_owned(), provider.name.clone()];
    if let Some(file) = user_file_setting(sources, &key)? {
        let name = &provider.name;
        // Servo does not write the file that tools share, so it cannot take one out there.
        return Err(match Some(&file) == sources.user_config.as_ref() {
            true => Fail::new(
                format!("there is already a provider called {name}"),
                "choose another name with --name, or remove that one with servo provider rm",
            ),
            false => Fail::new(
                format!("{} already has a provider called {name}", file.display()),
                "choose another name with --name",
            ),
        });
    }
    let default = provider.model.as_deref().filter(|_| provider.default);
    if let Some(model) = default.filter(|model| decides(provider, model)) {
        return Err(no_conversation(model));
    }
    let endpoint = provider.endpoint()?;
    let factories = factories(plugins);
    // Nothing converses over the API of decision models, and core asks it itself.
    if !factories.contains_key(&endpoint.api) && endpoint.api != SYSTEMONE_API {
        let known: Vec<&str> = factories.keys().map(String::as_str).collect();
        return Err(Fail::new(
            format!("no enabled plugin implements the api {}", endpoint.api),
            format!("the ones there are: {}", known.join(", ")),
        ));
    }
    Ok(endpoint)
}

/// Ask the provider for its models, and whether it takes the key.
pub(crate) async fn check(
    sources: &Sources,
    plugins: &PluginSet,
    adding: &Adding,
) -> Result<ProviderCheck, Error> {
    let endpoint = adding
        .provider
        .endpoint()
        .map_err(|error| Error::Invalid(error.to_string()))?;
    check_at(sources, plugins, &endpoint, adding.key.as_ref()).await
}

/// The same for a provider at `endpoint`, with `key` or the one that its config names.
async fn check_at(
    sources: &Sources,
    plugins: &PluginSet,
    endpoint: &Endpoint,
    key: Option<&SecretValue>,
) -> Result<ProviderCheck, Error> {
    let key = match key {
        Some(key) => key.clone(),
        None => servo_agent_core::resolve_key(
            endpoint,
            &sources.env,
            plugins.secret_store().as_deref(),
        )?,
    };
    servo_agent_core::check_provider(&factories(plugins), endpoint, &key).await
}

/// Store the key, then write the entry. A write that fails takes the key back out.
pub(crate) fn add(
    sources: &Sources,
    plugins: &PluginSet,
    adding: &Adding,
    listing: Option<&ModelListing>,
) -> Result<Added, Fail> {
    let Adding { provider, key } = adding;
    let endpoint = refuse(sources, plugins, provider)?;
    if let Some(model) = provider.model.as_deref().filter(|_| provider.default)
        && listing
            .and_then(|listing| listing.model(model))
            .is_some_and(|listed| listed.decides)
    {
        return Err(no_conversation(model));
    }
    let mut undo = None;
    if let (Some(key), KeySource::Secret(name)) = (key, &endpoint.key) {
        let store = secrets::store_of(plugins)?;
        let before = store.get(name).map_err(secrets::store_error)?;
        store.set(name, key).map_err(secrets::store_error)?;
        undo = Some((store, name.clone(), before));
    }
    let written = servo_agent_core::add_provider(sources, provider, |candidate| {
        config::validate(sources, &config::user_path(sources)?, candidate)
    });
    let edit = match written {
        Ok(edit) => edit,
        Err(fail) => {
            if let Some((store, name, before)) = undo {
                put_back(store.as_ref(), &name, before);
            }
            return Err(fail);
        }
    };
    if let Some(listing) = listing {
        // A cache: a list that cannot be kept is asked for again.
        let _ = servo_agent_core::keep_listing(&sources.env, &endpoint, listing);
    }
    Ok(Added {
        endpoint,
        path: edit.path.display().to_string(),
    })
}

/// Leave `name` in the store as it was. The failure that led here is the one to report,
/// and a store that refuses now holds a key nothing names.
fn put_back(store: &dyn SecretStore, name: &str, before: Option<SecretValue>) {
    let _ = match before {
        Some(value) => store.set(name, &value),
        None => store.remove(name).map(|_| ()),
    };
}

/// Keep `key` for the configured provider called `name`, and have the config say where it is.
/// A write that fails takes the key back out.
pub(crate) fn set_key(
    sources: &Sources,
    plugins: &PluginSet,
    name: &str,
    source: &KeySource,
    key: Option<&SecretValue>,
) -> Result<(), Fail> {
    let mut undo = None;
    if let (Some(key), KeySource::Secret(secret)) = (key, source) {
        let store = secrets::store_of(plugins)?;
        let before = store.get(secret).map_err(secrets::store_error)?;
        store.set(secret, key).map_err(secrets::store_error)?;
        undo = Some((store, secret, before));
    }
    let written = servo_agent_core::set_provider_key(sources, name, source, |candidate| {
        config::validate(sources, &config::user_path(sources)?, candidate)
    });
    if written.is_err()
        && let Some((store, secret, before)) = undo
    {
        put_back(store.as_ref(), secret, before);
    }
    written.map(|_| ())
}

/// What removing a provider did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Removed {
    pub(crate) path: String,
    /// The secret that went with it.
    pub(crate) secret: Option<String>,
}

/// Take the provider called `name` out of the user config, and its stored key with it
/// when nothing else uses that key.
pub(crate) fn remove(
    sources: &Sources,
    runtime: &RuntimeSelection,
    plugins: &PluginSet,
    name: &str,
) -> Result<Removed, Fail> {
    let key = runtime
        .provider_config(name)
        .map(|provider| provider.key_source(name));
    let edit = servo_agent_core::remove_provider(sources, name, |candidate| {
        config::validate(sources, &config::user_path(sources)?, candidate)
    })?;
    let path = edit.path.display().to_string();
    let own = |secret: &str| {
        !runtime.named_providers().any(|other| {
            other != name
                && runtime.provider_config(other).is_some_and(|other_config| {
                    other_config.key_source(other) == KeySource::Secret(secret.to_owned())
                })
        })
    };
    let secret = match key {
        Some(KeySource::Secret(secret)) if own(&secret) => secret,
        _ => return Ok(Removed { path, secret: None }),
    };
    let kept = |why: String| {
        Fail::new(
            format!("{name} was removed, but its key {secret} was not: {why}"),
            format!("remove it with servo secret rm {secret}"),
        )
    };
    let removed = match plugins.secret_store() {
        Some(store) => store
            .remove(&secret)
            .map_err(|error| kept(secrets::store_error(error).message()))?,
        None => false,
    };
    Ok(Removed {
        path,
        secret: removed.then_some(secret),
    })
}

/// Where a provider's key comes from, and whether it is there now.
pub(crate) struct KeyState {
    pub(crate) source: String,
    pub(crate) state: &'static str,
}

/// What is known of the key of `provider`, which the keychain is not asked for: `stored`
/// holds the names in its index.
pub(crate) fn key_state(
    source: &KeySource,
    env: &BTreeMap<String, String>,
    stored: Option<&[String]>,
) -> KeyState {
    let (text, state) = match source {
        KeySource::Unneeded => ("none needed".to_owned(), ""),
        KeySource::Env(name) => {
            let set = env.get(name).is_some_and(|value| !value.is_empty());
            (format!("${name}"), if set { "set" } else { "not set" })
        }
        KeySource::Secret(name) => {
            let state = match stored {
                Some(stored) if stored.contains(name) => "stored",
                Some(_) => "not stored",
                None => "not known",
            };
            (format!("keychain, {name}"), state)
        }
    };
    KeyState {
        source: text,
        state,
    }
}

/// The names in the secret store's index, which holds no value.
pub(crate) fn stored_names(plugins: &PluginSet) -> Option<Vec<String>> {
    let entries = plugins.secret_store()?.list().ok()?;
    Some(entries.into_iter().map(|entry| entry.name).collect())
}

/// The API `provider` is asked over, for a column of a table.
pub(crate) fn api_text(provider: &ProviderConfig) -> String {
    if provider.possible_apis().len() > 1 {
        "by model".to_owned()
    } else {
        provider.api.clone()
    }
}

/// Why a provider that was asked did not answer, with what to do about it.
///
/// # Errors
///
/// What is wrong is in the config or the store and not at the provider, so nothing was
/// asked.
pub(crate) fn unanswered(
    name: &str,
    key: &KeySource,
    configured: bool,
    error: &Error,
) -> Result<Fail, Fail> {
    let where_url = match configured {
        true => format!("providers.{name}.base_url in the config"),
        false => "the URL".to_owned(),
    };
    let hint = match error {
        Error::Secret { problem, hint } => return Err(Fail::new(problem, hint)),
        Error::Invalid(problem) => {
            let hint = match configured {
                true => format!("check providers.{name} in the config"),
                false => "check the URL and the api".to_owned(),
            };
            return Err(Fail::new(problem, hint));
        }
        _ if error
            .error_kind()
            .is_some_and(|kind| kind.as_str() == ErrorKind::INVALID_KEY) =>
        {
            match key {
                KeySource::Unneeded if !configured => {
                    "the server wants a key: paste one, or name the variable that holds it"
                        .to_owned()
                }
                KeySource::Unneeded => format!(
                    "the server wants a key: name the variable that holds it in \
                     providers.{name}.api_key_env"
                ),
                KeySource::Env(variable) => format!("check the key in ${variable}"),
                KeySource::Secret(_) if !configured => "check the key and give it again".to_owned(),
                KeySource::Secret(secret) => {
                    format!("store a new key with servo secret set {secret}")
                }
            }
        }
        Error::Connect(_) | Error::Timeout(_) => format!("check the network, and {where_url}"),
        Error::Status {
            status: 429 | 500..,
            ..
        } => "try again later".to_owned(),
        Error::Status { .. } if configured => {
            format!("check the base_url, api, and headers of providers.{name} in the config")
        }
        Error::Status { .. } => "check the URL, the api, and the key".to_owned(),
        _ => format!("check {where_url}"),
    };
    Ok(Fail::new(
        format!("{name} could not be asked: {error}"),
        hint,
    ))
}
