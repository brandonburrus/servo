//! What the terminal surface sets providers up through.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use async_trait::async_trait;
use servo_agent_core::{
    Config, ConfiguredProviders, KeySource, KeyVerdict, LoadedConfig, ModelCatalog, NewProvider,
    OffersAsked, PRESETS, PluginSet, Preset, ProjectConfigPolicy, PromptSetup, ProviderCheck,
    Providers as _, ResolvedModel, Sources, parse_config_key, running_locally, user_file_setting,
};
use servo_agent_plugin_sdk::{
    ConfiguredProvider, ModelOffers, ProviderAdded, ProviderAdmin, ProviderChecked, ProviderChoice,
    ProviderChoices, ProviderRemoved, ProviderSetup, Result, ReviewerChoices, SetupKey,
    redacted_url,
};

use super::{Adding, api_text, key_state, stored_names, unanswered, variables_set};
use crate::app::Given;
use crate::args::Fail;
use crate::assemble::due;
use crate::manager::{Manager, facts, failed, finished};
use crate::projects::Projects;
use crate::verbs::Load;
use crate::{app, config, provider_cmd};

/// Sets providers up in the user config.
#[derive(Clone)]
pub(crate) struct Admin {
    /// Where the config is read from now.
    sources: Arc<dyn Fn() -> std::result::Result<Sources, Fail> + Send + Sync>,
    /// What the command line says of every config read.
    given: Given,
    /// Whether startup read a config with a model to start with, and nothing changed it since.
    has_model: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Told of a provider that was added.
    added: Arc<dyn Fn() + Send + Sync>,
}

impl Admin {
    pub(crate) fn of(manager: &Arc<Manager>) -> Self {
        let [reads, holds, opens] = std::array::from_fn(|_| Arc::clone(manager));
        Self {
            sources: Arc::new(move || {
                let dir = reads.surface_dir();
                app::sources_at(dir.as_deref(), reads.policy(), reads.given())
                    .map(|sources| sources.with_walk(reads.seen()))
            }),
            given: manager.given().clone(),
            has_model: Arc::new(move || holds.started_with_model()),
            // What was read of the config before the first session does not have it.
            added: Arc::new(move || {
                opens.take_startup();
            }),
        }
    }

    /// One that reads the config as a session in `dir` does, and has no session to tell.
    pub(crate) fn in_folder(dir: Option<PathBuf>, projects: &Projects) -> Self {
        let read = projects.clone();
        Self {
            sources: Arc::new(move || {
                let policy = match &dir {
                    Some(dir) => read.policy_in(dir),
                    None => read.policy(),
                };
                app::sources_at(dir.as_deref(), policy, read.given())
            }),
            given: projects.given().clone(),
            has_model: Arc::new(|| false),
            added: Arc::new(|| ()),
        }
    }

    /// One that reads only what the owner configured, whatever folder this process is in.
    pub(crate) fn of_the_owner(projects: &Projects) -> Self {
        let given = projects.given().clone();
        Self {
            sources: Arc::new({
                let given = given.clone();
                move || app::sources_at(None, ProjectConfigPolicy::UserOnly, &given)
            }),
            given,
            has_model: Arc::new(|| false),
            added: Arc::new(|| ()),
        }
    }

    /// One that reads `sources` and tells nobody.
    #[cfg(test)]
    pub(super) fn reading(sources: Sources) -> Self {
        Self {
            sources: Arc::new(move || Ok(sources.clone())),
            given: Given::default(),
            has_model: Arc::new(|| false),
            added: Arc::new(|| ()),
        }
    }

    /// Do `what`, which reads files and may wait for the keychain.
    async fn beside<T: Send + 'static>(
        &self,
        what: &str,
        work: impl FnOnce(&Self) -> std::result::Result<T, Fail> + Send + 'static,
    ) -> Result<T> {
        let admin = self.clone();
        let work = tokio::task::spawn_blocking(move || work(&admin).map_err(failed));
        finished(what, work).await
    }

    fn load(&self) -> std::result::Result<(Sources, PromptSetup, PluginSet), Fail> {
        app::load_from(&(self.sources)()?, Load::Listing)
    }

    /// The models that a new session could ask. With `refresh` every provider is asked again.
    pub(crate) async fn models(&self, refresh: bool) -> Result<ModelOffers> {
        let prepared = self.beside("the look at the config", |admin| {
            let loaded = LoadedConfig::read(&(admin.sources)()?).map_err(app::fail_from)?;
            let runtime = loaded.prompt_setup().runtime;
            // Any provider will do to ask them all.
            let Some(name) = runtime
                .default_model()
                .map(|model| model.provider.as_str())
                .or_else(|| runtime.named_providers().next())
            else {
                return Ok(None);
            };
            provider_cmd::prepared_for(&loaded, &admin.given, name).map(Some)
        });
        let Some(prepared) = prepared.await? else {
            return Ok(ModelOffers::default());
        };
        let asked = OffersAsked {
            refresh,
            ..OffersAsked::default()
        };
        let mut offers = prepared.providers().offers(asked).await?;
        let stands_in = |model: &str| model.ends_with(&format!("/{}", provider_cmd::NO_MODEL));
        offers.default = offers.default.filter(|model| !stands_in(model));
        for provider in &mut offers.providers {
            let real =
                |model: &servo_agent_plugin_sdk::OfferedModel| model.id != provider_cmd::NO_MODEL;
            provider.models.retain(real);
        }
        offers.current = offers.default.clone().unwrap_or_default();
        Ok(offers)
    }

    /// Have new sessions start on `model`, and give back the file that says so now.
    pub(crate) async fn set_default(
        &self,
        model: String,
        effort: Option<String>,
    ) -> Result<String> {
        self.loaded("saving the default model", move |sources, setup, _| {
            let runtime = &setup.runtime;
            let provider = model.split_once('/').map_or("", |(provider, _)| provider);
            let known = runtime.provider_config(provider).is_some()
                || runtime.env_provider() == Some(provider);
            if !provider.is_empty() && !known {
                return Err(provider_cmd::unknown(provider, runtime.named_providers()));
            }
            let edit = servo_agent_core::set_default_model(
                sources,
                &model,
                effort.as_deref(),
                |candidate| config::validate(sources, &config::user_path(sources)?, candidate),
            )?;
            Ok(edit.path.display().to_string())
        })
        .await
    }

    /// The models that could review commands, where new sessions send them to the default model.
    pub(crate) async fn reviewers_beside_default(&self) -> Result<ReviewerChoices> {
        let default = self.loaded("the look at the config", |_, setup, _| {
            let model = setup.runtime.default_model();
            Ok(model.map(|model| format!("{}/{}", model.provider, model.id)))
        });
        let used = Vec::from_iter(default.await?);
        self.reviewers(&used, None).await
    }

    /// Give the configured provider called `name` another key, once it has taken that one.
    pub(crate) async fn set_key(&self, name: String, key: SetupKey) -> Result<ProviderChecked> {
        let wanted = name.clone();
        let (sources, plugins, endpoint, source, given) = self
            .beside("the look at the config", move |admin| {
                let (sources, _, plugins) = admin.load()?;
                let loaded = LoadedConfig::read(&sources).map_err(app::fail_from)?;
                let config = provider_cmd::prepared_for(&loaded, &admin.given, &wanted)?.config;
                let mut endpoint = config
                    .provider_endpoint(&wanted, &sources.env)
                    .map_err(app::fail_from)?;
                let own = config
                    .providers
                    .get(&wanted)
                    .map(|provider| provider.key_source(&wanted));
                let (source, given) = match key {
                    SetupKey::Env(variable) => (KeySource::Env(variable), None),
                    SetupKey::Given(key) => {
                        let secret = match own {
                            Some(KeySource::Secret(secret)) => secret,
                            _ => format!("provider/{wanted}"),
                        };
                        (KeySource::Secret(secret), Some(key))
                    }
                    _ => {
                        return Err(Fail::new(
                            "no key was given",
                            "give a key, or the name of a variable that holds one",
                        ));
                    }
                };
                endpoint.key = source.clone();
                Ok((sources, plugins, endpoint, source, given))
            })
            .await?;
        let checked = super::check_at(&sources, &plugins, &endpoint, given.as_ref()).await;
        let check = checked.map_err(|error| {
            let fail = unanswered(&name, &endpoint.key, true, &error);
            failed(fail.unwrap_or_else(|fail| fail))
        })?;
        let said = note(&check);
        self.beside("keeping the key", move |_| {
            super::set_key(&sources, &plugins, &name, &source, given.as_ref())
        })
        .await?;
        (self.added)();
        Ok(ProviderChecked::new(Vec::new(), said))
    }

    /// Run `work` on what the config and the plugins say now.
    async fn loaded<T: Send + 'static>(
        &self,
        what: &str,
        work: impl FnOnce(&Sources, &PromptSetup, &PluginSet) -> std::result::Result<T, Fail>
        + Send
        + 'static,
    ) -> Result<T> {
        self.beside(what, move |admin| {
            let (sources, setup, plugins) = admin.load()?;
            work(&sources, &setup, &plugins)
        })
        .await
    }
}

/// `setup` as it is written to the config, with the key to store.
fn adding(setup: &ProviderSetup) -> std::result::Result<Adding, Fail> {
    let preset = setup
        .preset
        .as_deref()
        .map(|name| {
            Preset::named(name).ok_or_else(|| {
                Fail::new(
                    format!("there is no built-in provider called {name}"),
                    "choose one that is listed",
                )
            })
        })
        .transpose()?;
    let (api_key_env, key) = match &setup.key {
        SetupKey::Env(variable) => (Some(variable.clone()), None),
        SetupKey::Given(key) => (None, Some(key.clone())),
        _ => (None, None),
    };
    Ok(Adding {
        provider: NewProvider {
            name: setup.name.clone(),
            preset,
            api: setup.api.clone(),
            base_url: setup.base_url.clone(),
            api_key_env,
            model: setup.default_model.clone(),
            default: setup.default_model.is_some(),
            effort: setup.default_effort.clone(),
            reviewer: setup.reviewer.clone(),
            permissions: setup.permissions,
        },
        key,
    })
}

/// A name for a provider that would be called `name`, which nothing in `taken` is.
pub(crate) fn free_name(name: &str, taken: &BTreeSet<String>) -> String {
    std::iter::once(name.to_owned())
        .chain((2..).map(|count| format!("{name}-{count}")))
        .find(|name| !taken.contains(name))
        .unwrap_or_default()
}

/// Whether a key can be stored. The keychain is asked for one that is not there, because a
/// machine without a desktop often has none, and that is better known before a key is typed
/// than after.
pub(super) fn keeps_keys(plugins: &PluginSet) -> bool {
    answers(crate::secrets::store_of(plugins).ok())
}

/// Whether there is a store, and it can be read.
pub(crate) fn answers(store: Option<Arc<dyn servo_agent_plugin_sdk::SecretStore>>) -> bool {
    store.is_some_and(|store| store.get("setup/none").is_ok())
}

/// Whether nobody on the way to `url`, which is from the catalog, can read a key that is
/// sent there.
fn is_private(url: &str) -> bool {
    url.starts_with("https://")
        || url.starts_with("${")
        || (url.starts_with("http://") && servo_agent_core::is_loopback_url(url))
}

/// Fetch the public catalog when this machine has none.
async fn first_catalog(sources: &Sources) {
    let kept = ModelCatalog::kept(&sources.env);
    let home = sources.servo_home();
    if kept.is_empty()
        && let Some((url, path)) = due(&sources.env, home.as_deref(), &kept, SystemTime::now())
    {
        let _ = facts::fetched(url, path, facts::FIRST_CATALOG).await;
    }
}

/// What to tell the person of a provider that answered.
fn note(check: &ProviderCheck) -> Option<String> {
    let said = match check.key {
        KeyVerdict::Accepted | KeyVerdict::Unneeded => return None,
        KeyVerdict::NoCredit => "The key works, but the account has no credit left.",
        _ => "This provider has no free way to check a key, so it was not checked.",
    };
    Some(said.to_owned())
}

/// What is known of the models a provider listed, before the config names it.
fn offered(
    sources: &Sources,
    adding: &Adding,
    check: &ProviderCheck,
) -> std::result::Result<Vec<servo_agent_plugin_sdk::OfferedModel>, Fail> {
    let provider = &adding.provider;
    if provider.preset.is_some_and(Preset::only_decides) {
        // Nobody holds a conversation with these, so there is none to offer.
        return Ok(Vec::new());
    }
    let endpoint = provider.endpoint()?;
    // A cache. Without it only less is known of each model.
    let _ = servo_agent_core::keep_listing(&sources.env, &endpoint, &check.listing);
    let any = ResolvedModel {
        provider: provider.name.clone(),
        id: "any".to_owned(),
    };
    let sources = sources.clone().with_overrides(&[provider.as_override()]);
    let config: Config =
        servo_agent_core::load(&sources, Some(&format!("{}/{}", any.provider, any.id)))?;
    let offers = ConfiguredProviders::new(config, sources.env.clone(), None)
        .offered_by(&provider.name, &check.listing);
    // The model that stands in for one that has not been chosen.
    Ok(offers
        .models
        .into_iter()
        .filter(|model| model.id != any.id)
        .collect())
}

#[async_trait]
impl ProviderAdmin for Admin {
    async fn providers(&self) -> Result<Vec<ConfiguredProvider>> {
        self.loaded("the provider listing", |sources, setup, plugins| {
            let runtime = &setup.runtime;
            let stored = stored_names(plugins);
            let default = runtime.default_model();
            Ok(runtime
                .named_providers()
                .filter_map(|name| Some((name, runtime.provider_config(name)?)))
                .map(|(name, provider)| {
                    let key =
                        key_state(&provider.key_source(name), &sources.env, stored.as_deref());
                    let said = match key.state {
                        "" => key.source,
                        state => format!("{} ({state})", key.source),
                    };
                    let default = default.filter(|model| model.provider == name);
                    let preset = provider.preset;
                    let url = provider.base_url.as_deref().map(redacted_url);
                    ConfiguredProvider::new(name, api_text(provider), said)
                        .with_key_missing(matches!(key.state, "not set" | "not stored"))
                        .with_preset(preset.map(|preset| preset.name.to_owned()))
                        .with_title(preset.map(|preset| preset.title.to_owned()))
                        .with_base_url(url.unwrap_or_default())
                        .with_default_model(default.map(|model| model.id.clone()))
                })
                .collect())
        })
        .await
    }

    async fn needs_setup(&self) -> Result<bool> {
        if (self.has_model)() {
            return Ok(false);
        }
        self.loaded("the look at the config", |sources, setup, _| {
            if setup.runtime.default_model().is_some() {
                return Ok(false);
            }
            // One that the person named and that does not resolve is theirs to put right. One
            // that a project names counts for nothing until its provider is set up.
            let key = parse_config_key("model.default")?;
            let named = sources
                .env
                .get("SERVO_MODEL")
                .is_some_and(|model| !model.is_empty())
                || sources.overrides.iter().any(|set| set.key == key)
                || user_file_setting(sources, &key)?.is_some();
            Ok(!named)
        })
        .await
    }

    async fn choices(&self) -> Result<ProviderChoices> {
        let listed = self.loaded("the provider choices", |sources, setup, plugins| {
            let runtime = &setup.runtime;
            let mut taken: BTreeSet<String> =
                runtime.named_providers().map(str::to_owned).collect();
            let mut choices: Vec<ProviderChoice> = PRESETS
                .iter()
                // It could not answer the conversation this sets a model up for.
                .filter(|preset| !preset.only_decides())
                .map(|preset| {
                    let set = variables_set(Some(preset), &sources.env);
                    ProviderChoice::new(free_name(preset.name, &taken), preset.title)
                        .with_preset(Some(preset.name.to_owned()))
                        .with_base_url(preset.base_url.to_owned())
                        .with_key_env(preset.key_env.iter().map(|&name| name.to_owned()).collect())
                        .with_key_env_set(set.into_iter().map(str::to_owned).collect())
                        .with_local(preset.is_local())
                        .with_signs_in(preset.signs_in)
                })
                .collect();
            taken.extend(PRESETS.iter().map(|preset| preset.name.to_owned()));
            let catalog = ModelCatalog::kept(&sources.env);
            let built_in: BTreeSet<&str> = PRESETS
                .iter()
                .flat_map(|preset| [Some(preset.name), preset.catalog])
                .flatten()
                .collect();
            let others = catalog.providers().filter(|(id, provider)| {
                let usable = |url: &String| Preset::at(url).is_none() && is_private(url);
                !built_in.contains(id) && provider.base_url.as_ref().is_none_or(usable)
            });
            choices.extend(others.map(|(id, provider)| {
                let set = |name: &&String| {
                    sources
                        .env
                        .get(*name)
                        .is_some_and(|value| !value.is_empty())
                };
                ProviderChoice::new(free_name(id, &taken), &provider.title)
                    .with_base_url(provider.base_url.clone().unwrap_or_default())
                    .with_api(Some(provider.api.clone()))
                    .with_key_env(provider.env.clone())
                    .with_key_env_set(provider.env.iter().filter(set).cloned().collect())
                    .with_untested(true)
            }));
            Ok((choices, keeps_keys(plugins)))
        });
        let (choices, running) = tokio::join!(listed, running_locally());
        let (mut choices, keeps_keys) = choices?;
        for choice in &mut choices {
            choice.running = running
                .iter()
                .any(|(preset, _)| choice.preset.as_deref() == Some(preset.name));
        }
        Ok(ProviderChoices::new(choices, keeps_keys))
    }

    async fn check(&self, setup: &ProviderSetup) -> Result<ProviderChecked> {
        let setup = setup.clone();
        let (sources, plugins, adding, endpoint) = self
            .beside("the look at the config", move |admin| {
                let (sources, _, plugins) = admin.load()?;
                let adding = adding(&setup)?;
                let endpoint = super::refuse(&sources, &plugins, &adding.provider)?;
                Ok((sources, plugins, adding, endpoint))
            })
            .await?;
        // Prices, windows, and effort levels are not on a provider's own list, and a first
        // setup is where they are first shown.
        let (checked, ()) = tokio::join!(
            super::check(&sources, &plugins, &adding),
            first_catalog(&sources)
        );
        let check = match checked {
            Ok(check) => check,
            Err(error) => {
                let name = &adding.provider.name;
                let fail = unanswered(name, &endpoint.key, false, &error);
                return Err(failed(fail.unwrap_or_else(|fail| fail)));
            }
        };
        self.beside("the look at its models", move |_| {
            let models = offered(&sources, &adding, &check)?;
            Ok(ProviderChecked::new(models, note(&check)))
        })
        .await
    }

    async fn add(&self, setup: &ProviderSetup) -> Result<ProviderAdded> {
        let setup = setup.clone();
        let added = self
            .loaded("adding the provider", move |sources, _, plugins| {
                let adding = adding(&setup)?;
                let added = super::add(sources, plugins, &adding, None)?;
                Ok(ProviderAdded::new(adding.provider.name, added.path))
            })
            .await?;
        (self.added)();
        Ok(added)
    }

    async fn remove(&self, name: &str) -> Result<ProviderRemoved> {
        let name = name.to_owned();
        self.loaded("removing the provider", move |sources, setup, plugins| {
            let removed = super::remove(sources, &setup.runtime, plugins, &name)?;
            Ok(ProviderRemoved::new(removed.path, removed.secret))
        })
        .await
    }

    async fn reviewers(&self, used: &[String], also: Option<&str>) -> Result<ReviewerChoices> {
        let (used, also) = (used.to_vec(), also.map(str::to_owned));
        self.loaded("the look for reviewers", move |sources, setup, plugins| {
            let choices =
                super::reviewers::choices(sources, setup, plugins, &used, also.as_deref(), None)?;
            let adds = choices.iter().any(|choice| choice.setup.is_some());
            Ok(ReviewerChoices::new(choices, adds && keeps_keys(plugins)))
        })
        .await
    }

    async fn first_reviewers(&self, setup: &ProviderSetup) -> Result<ReviewerChoices> {
        let setup = setup.clone();
        self.beside("the look for reviewers", move |admin| {
            super::reviewers::first(&(admin.sources)()?, &adding(&setup)?)
        })
        .await
    }

    async fn test(&self, name: &str) -> Result<String> {
        let wanted = name.to_owned();
        let prepared = self
            .beside("the look at the config", move |admin| {
                let loaded = LoadedConfig::read(&(admin.sources)()?).map_err(app::fail_from)?;
                provider_cmd::prepared_for(&loaded, &admin.given, &wanted)
            })
            .await?;
        let config = &prepared.config;
        let endpoint = config
            .provider_endpoint(name, &prepared.env)
            .map_err(|error| failed(app::fail_from(error)))?;
        let listing = match prepared.providers().list_models(name).await {
            Ok(listing) => listing,
            Err(error) => {
                let fail = unanswered(name, &endpoint.key, true, &error);
                return Err(failed(fail.unwrap_or_else(|fail| fail)));
            }
        };
        let mut said = provider_cmd::said_of_list(name, &endpoint.base_url, &listing);
        let facts: Vec<String> = provider_cmd::named_models(config, name)
            .iter()
            .map(|model| provider_cmd::facts(config, model, &listing))
            .collect();
        if !facts.is_empty() {
            said.push_str(&format!("\n\n```\n{}```\n", facts.join("\n")));
        }
        Ok(said)
    }
}

#[cfg(test)]
pub(crate) mod tests;
