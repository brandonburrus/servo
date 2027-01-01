//! The models that could review commands, and who is sent the commands with each.

use std::collections::{BTreeMap, BTreeSet};

use servo_agent_core::{
    CHOSEN_BY_SERVO, ConfigOverride, Cutoff, LoadedConfig, PRESETS, PluginSet, Preset, PromptSetup,
    ResolvedModel, RuntimeSelection, SYSTEMONE_API, Sources,
};
use servo_agent_plugin_sdk::{OfferedPrice, ProviderChoice, ReviewerChoice, ReviewerChoices};

use super::{Adding, key_state, stored_names, variables_set};
use crate::args::Fail;
use crate::verbs::Load;
use crate::{app, sandbox};

/// Who else is sent what goes through a gateway. Which one it is the gateway decides.
const SOMEONE: &str = "a company that runs the model";

/// Where `model` of the provider called `provider` is asked. The environment can put the
/// provider of the default model somewhere else.
fn url_of<'a>(
    runtime: &'a RuntimeSelection,
    env: &'a BTreeMap<String, String>,
    provider: &str,
    model: &str,
) -> Option<&'a str> {
    let starts_on = runtime.env_provider();
    let named = env
        .get("SERVO_BASE_URL")
        .filter(|url| !url.is_empty() && starts_on == Some(provider));
    let config = runtime.provider_config(provider);
    named
        .map(String::as_str)
        .or_else(|| config.and_then(|config| config.url_for(config.api_for(model))))
}

/// Who a request for `model` of the provider called `provider` goes to, in order. Nobody
/// when that is this machine.
fn receives(
    runtime: &RuntimeSelection,
    env: &BTreeMap<String, String>,
    provider: &str,
    model: &str,
) -> Vec<String> {
    let config = runtime.provider_config(provider);
    let Some(url) = url_of(runtime, env, provider, model) else {
        return vec![provider.to_owned()];
    };
    let decides = config.is_some_and(|config| config.api_for(model) == SYSTEMONE_API);
    receives_at(None, Some(url), model, decides)
}

/// The same for a provider that is `preset`, unless `url` puts it somewhere else.
pub(crate) fn receives_at(
    preset: Option<&Preset>,
    url: Option<&str>,
    model: &str,
    decides: bool,
) -> Vec<String> {
    let there = match url {
        Some(url) => Preset::at(url),
        None => preset,
    };
    if let Some(preset) = there {
        return received_by(preset, model, decides);
    }
    let host = url.map(host).unwrap_or_default();
    match is_here(host) {
        true => Vec::new(),
        false => vec![host.to_owned()],
    }
}

/// The same for a built-in provider at its own address.
fn received_by(preset: &Preset, model: &str, decides: bool) -> Vec<String> {
    if preset.is_local() {
        return Vec::new();
    }
    let mut receives = vec![preset.title.to_owned()];
    if preset.by_maker {
        // Only TypeSafe runs Jev.
        receives.push(match decides && preset.decides(model) {
            true => "TypeSafe".to_owned(),
            false => SOMEONE.to_owned(),
        });
    }
    receives
}

/// The host a URL names, without a login or a port.
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let rest = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let rest = rest.rsplit_once('@').map_or(rest, |(_, host)| host);
    match rest.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
        Some((address, _)) => address,
        None => rest.split_once(':').map_or(rest, |(host, _)| host),
    }
}

fn is_here(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// Whether `model` is a version of TypeSafe's Jev, by its name.
fn is_jev(model: &str) -> bool {
    let name = model.rsplit('/').next().unwrap_or(model);
    name.starts_with("jev-")
}

/// What to call a decision model: `Jev 1.16` for `typesafe/jev-1.16`.
fn title(model: &str) -> String {
    let name = model.rsplit('/').next().unwrap_or(model);
    let Some(version) = name.strip_prefix("jev-") else {
        return model.to_owned();
    };
    let short = match version.matches('.').count() {
        2 => version.strip_suffix(".0").unwrap_or(version),
        _ => version,
    };
    format!("Jev {}", short.replace('-', " "))
}

/// What to offer a person who is about to add their first provider, as `adding` says: the
/// model that reviews unless they choose, the one they start on, and Jev, with this key where
/// that will do. Nothing when there is nothing to choose.
pub(super) fn first(sources: &Sources, adding: &Adding) -> Result<ReviewerChoices, Fail> {
    let provider = &adding.provider;
    let Some(model) = &provider.model else {
        return Ok(ReviewerChoices::default());
    };
    let main = format!("{}/{model}", provider.name);
    let default = ConfigOverride {
        key: vec!["model".to_owned(), "default".to_owned()],
        value: main.clone().into(),
    };
    let sources = sources
        .clone()
        .with_overrides(&[provider.as_override(), default]);
    let (sources, setup, plugins) = app::load_from(&sources, Load::Listing)?;
    let loaded = LoadedConfig::read(&sources).map_err(app::fail_from)?;
    let named = loaded.reviewer(true).map_err(app::fail_from)?;
    let is_set = !loaded.permissions().mode_is_default()
        || named.is_none_or(|reviewer| reviewer.chosen_by == "model.permissions");
    if is_set || plugins.contributions().reviewers().is_empty() {
        return Ok(ReviewerChoices::default());
    }
    let used = [main.clone()];
    let mut choices = choices(
        &sources,
        &setup,
        &plugins,
        &used,
        None,
        Some(&provider.name),
    )?;
    let of_this = format!("{}/", provider.name);
    let same_key = choices
        .iter()
        .any(|choice| choice.decides && choice.model.starts_with(&of_this));
    choices.retain(|choice| {
        let this = choice.model.starts_with(&of_this);
        match choice.decides {
            // TypeSafe's own needs one more key.
            true => this || !same_key,
            false => choice.fallback || choice.model == main,
        }
    });
    choices.sort_by_key(|choice| (!choice.fallback, choice.decides));
    let (sandboxed, _) = sandbox::containment(&sources, &loaded.sandbox_setup(), &plugins)?;
    let adds = choices.iter().any(|choice| choice.setup.is_some());
    Ok(
        ReviewerChoices::new(choices, adds && super::admin::keeps_keys(&plugins))
            .with_sandboxed(sandboxed),
    )
}

/// Every model to offer, for a person whose commands `used` are sent today. The key of the
/// provider called `keyed` is there, whatever is stored.
pub(super) fn choices(
    sources: &Sources,
    setup: &PromptSetup,
    plugins: &PluginSet,
    used: &[String],
    also: Option<&str>,
    keyed: Option<&str>,
) -> Result<Vec<ReviewerChoice>, Fail> {
    let loaded = LoadedConfig::read(sources).map_err(crate::app::fail_from)?;
    let named = loaded.reviewer(true).map_err(crate::app::fail_from)?;
    let fallback = loaded.reviewer(false).map_err(crate::app::fail_from)?;
    let spec = |model: &ResolvedModel| format!("{}/{}", model.provider, model.id);
    let current = named.map(|reviewer| spec(&reviewer.model));
    let called = fallback
        .as_ref()
        .map(|reviewer| match reviewer.chosen_by.as_str() {
            "model.decision" => "Your decision model",
            CHOSEN_BY_SERVO => "The small model beside yours",
            _ => "The model you start with",
        });
    let fallback = fallback.map(|reviewer| spec(&reviewer.model));

    let runtime = &setup.runtime;
    let stored = stored_names(plugins);
    let has_key = |name: &str| {
        keyed == Some(name)
            || runtime.provider_config(name).is_some_and(|provider| {
                let key = key_state(&provider.key_source(name), &sources.env, stored.as_deref());
                !matches!(key.state, "not set" | "not stored")
            })
    };
    let today: BTreeSet<String> = used
        .iter()
        .filter_map(|model| model.split_once('/'))
        .flat_map(|(provider, model)| receives(runtime, &sources.env, provider, model))
        .collect();
    let new_to = |receives: &[String]| -> Vec<String> {
        let new = receives.iter().filter(|name| *name != SOMEONE);
        new.filter(|name| !today.contains(*name)).cloned().collect()
    };

    let offered = |model: &str| -> Option<ReviewerChoice> {
        let (name, id) = model.split_once('/')?;
        // The environment alone can define the one a session starts on.
        let provider = runtime.provider_config(name);
        let decides = provider.is_some_and(|provider| provider.api_for(id) == SYSTEMONE_API);
        let preset = url_of(runtime, &sources.env, name, id).and_then(Preset::at);
        let price = setup.pricing.get(name, id).map(|price| {
            let rates = price.rates();
            OfferedPrice::new(rates.input_micros_per_mtok, rates.output_micros_per_mtok, 0)
        });
        let cutoff = decides.then(|| {
            let model = provider.and_then(|provider| provider.models.get(id));
            let set = model.and_then(|model| model.flag_above);
            set.unwrap_or_else(|| Cutoff::estimate(id))
                .get()
                .to_string()
        });
        let receives = receives(runtime, &sources.env, name, id);
        let called = match decides {
            true => title(id),
            false => id.to_owned(),
        };
        Some(
            ReviewerChoice::new(model, called)
                .with_provider(preset.map_or(name, |preset| preset.title).to_owned())
                .with_decides(decides)
                .with_price(price)
                .with_flag_above(cutoff)
                .with_new_to(new_to(&receives))
                .with_receives(receives),
        )
    };

    // Jev wherever it can be asked, from TypeSafe itself first.
    let mut jev: Vec<(bool, String)> = runtime
        .named_providers()
        .filter(|name| has_key(name))
        .filter_map(|name| {
            let url = runtime.provider_config(name)?.url_for(SYSTEMONE_API)?;
            let preset = Preset::at(url)?;
            Some((
                !preset.only_decides(),
                format!("{name}/{}", preset.newest_jev()?),
            ))
        })
        .collect();
    jev.sort();
    // Beside it, what a provider itself lists as made for this. Jev is there once already.
    let others: Vec<String> = runtime
        .named_providers()
        .filter(|name| has_key(name))
        .filter_map(|name| Some((name, runtime.provider_config(name)?)))
        .flat_map(|(name, provider)| {
            let listed = provider.listed_decisions();
            listed
                .filter(|id| provider.api_for(id) == SYSTEMONE_API && !is_jev(id))
                .map(move |id| format!("{name}/{id}"))
        })
        .collect();
    let direct = runtime.named_providers().any(|name| {
        let url = runtime
            .provider_config(name)
            .and_then(|provider| provider.url_for(SYSTEMONE_API));
        url.and_then(Preset::at).is_some_and(Preset::only_decides)
    });
    let mut choices: Vec<ReviewerChoice> = Vec::new();
    if !direct {
        choices.extend(
            PRESETS
                .iter()
                .filter(|preset| preset.only_decides())
                .filter_map(|preset| {
                    let id = preset.newest_jev()?;
                    let taken = runtime.named_providers().map(str::to_owned).collect();
                    let name = super::admin::free_name(preset.name, &taken);
                    let (input, output) = Preset::jev_price();
                    let receives = received_by(preset, id, true);
                    let set = variables_set(Some(preset), &sources.env);
                    let owned =
                        |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect();
                    let setup = ProviderChoice::new(&name, preset.title)
                        .with_preset(Some(preset.name.to_owned()))
                        .with_base_url(preset.base_url.to_owned())
                        .with_key_env(owned(preset.key_env))
                        .with_key_env_set(owned(&set));
                    Some(
                        ReviewerChoice::new(format!("{name}/{id}"), title(id))
                            .with_provider(preset.title.to_owned())
                            .with_decides(true)
                            .with_price(Some(OfferedPrice::new(input, output, 0)))
                            .with_flag_above(Some(Cutoff::estimate(id).get().to_string()))
                            .with_new_to(new_to(&receives))
                            .with_receives(receives)
                            .with_setup(Some(setup)),
                    )
                }),
        );
    }
    let configured = runtime.named_models().into_iter().filter(|model| {
        let own = Some(model) == current.as_ref() || Some(model.as_str()) == also;
        own || model.split_once('/').is_some_and(|(name, _)| has_key(name))
    });
    let listed = jev
        .into_iter()
        .map(|(_, model)| model)
        .chain(others)
        .chain(current.clone())
        .chain(also.map(str::to_owned))
        .chain(configured);
    for model in listed {
        // The one that reviews anyway has a row that says so.
        let anyway = Some(&model) == fallback.as_ref();
        if !anyway && choices.iter().all(|choice| choice.model != model) {
            choices.extend(offered(&model));
        }
    }
    let fallback = fallback.and_then(|model| offered(&model));
    choices.extend(fallback.zip(called).map(|(mut choice, called)| {
        choice.title = called.to_owned();
        choice.with_fallback(true)
    }));
    choices.sort_by_key(|choice| (choice.fallback, !choice.decides));
    Ok(choices)
}

#[cfg(test)]
mod tests;
