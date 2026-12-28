//! What a session is offered when a person asks which model it could use.
//!
//! The lists that are kept answer at once. A provider is asked meanwhile, and only
//! waited for when it was never asked or runs on this machine, where an answer is
//! quick and says whether it is there at all.

use std::collections::BTreeSet;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, SystemTime};

use futures::future::join_all;
use servo_agent_sdk::{
    Error, ErrorKind, ListedModel, ModelOffers, OfferedModel, OfferedPrice, OffersState,
    PriceTable, ProviderOffers, Result, Unusable, Usage,
};

use super::ConfiguredProviders;
use crate::config::{
    Endpoint, KeySource, ModelFacts, ModelListing, Part, ResolvedModel, SYSTEMONE_API,
};
use crate::session::OffersAsked;

/// How many of a provider's models are shown before anything is searched for.
const FEATURED: usize = 4;

/// How long a provider that was never asked is waited for.
const FIRST_LIST: Duration = Duration::from_secs(3);

/// How long a server on this machine is.
const LOCAL: Duration = Duration::from_millis(300);

/// Trillionths of a dollar in a millionth, which is what a cost is counted in.
const PER_MICRO: u128 = 1_000_000;

impl ConfiguredProviders {
    /// The models of every configured provider, for a session that stands as `asked`
    /// says. A provider that fails says so in its own state.
    pub(super) async fn offer(&self, asked: OffersAsked) -> Result<ModelOffers> {
        let mut names: BTreeSet<&str> = self.config.providers.keys().map(String::as_str).collect();
        // One that only the environment sets up has no entry.
        names.insert(&self.config.model.provider);
        names.retain(|name| !self.only_decides(name));
        let listed = join_all(names.iter().map(|name| self.standing(name, asked.refresh))).await;
        let named: Vec<String> = names.into_iter().map(str::to_owned).collect();
        let this = self.clone();
        // A gateway lists hundreds of models, and each is looked up in several files.
        tokio::task::spawn_blocking(move || {
            let prices = this.config.price_table();
            let default = this
                .config
                .role_selector(servo_agent_sdk::ModelRole::Default);
            let providers = named
                .iter()
                .zip(listed)
                .map(|(name, (state, listing))| {
                    this.offers_of(name, (state, listing.as_deref()), &asked, &default, &prices)
                })
                .collect();
            ModelOffers::new(asked.current, providers)
                .with_default(Some(default))
                .with_conversation_tokens(asked.conversation_tokens)
        })
        .await
        .map_err(|error| Error::Other(format!("listing the models did not finish: {error}")))
    }

    /// The models of `provider` when it listed `listing`, for a session that has not begun.
    /// The list has to be the one that is kept.
    #[must_use]
    pub fn offered_by(&self, provider: &str, listing: &ModelListing) -> ProviderOffers {
        self.offers_of(
            provider,
            (state_of(Some(listing)), Some(listing)),
            &OffersAsked::default(),
            "",
            &self.config.price_table(),
        )
    }

    /// What `provider` lists, and whether it can be used now.
    async fn standing(
        &self,
        provider: &str,
        refresh: bool,
    ) -> (OffersState, Option<Arc<ModelListing>>) {
        let endpoint = match self.config.provider_endpoint(provider, &self.env) {
            Ok(endpoint) => endpoint,
            Err(error) => return (unreachable(error.to_string()), None),
        };
        let kept = self.config.listings.read(&endpoint);
        if let Some(key) = self.missing_key(&endpoint) {
            return (OffersState::KeyMissing { key }, kept);
        }
        let local = self.is_local(provider);
        let fresh = kept
            .as_ref()
            .is_some_and(|listing| !listing.is_stale(SystemTime::now()));
        // Reading a keychain can open a prompt, which nobody asked for here.
        let quiet = self.quiet(&endpoint.key);
        if !refresh && !local && (fresh || !quiet) {
            return (state_of(kept.as_deref()), kept);
        }
        let asking = {
            let (this, provider) = (self.clone(), provider.to_owned());
            tokio::spawn(async move { this.list_models(&provider).await })
        };
        if !refresh && !local && kept.is_some() {
            // It lands in the cache for the next time.
            return (state_of(kept.as_deref()), kept);
        }
        let limit = match (local, refresh) {
            (true, _) => LOCAL,
            (false, true) => super::list::TIMEOUT,
            (false, false) => FIRST_LIST,
        };
        let answered = match tokio::time::timeout(limit, asking).await {
            Ok(Ok(answered)) => answered,
            Ok(Err(error)) => Err(Error::Other(format!("asking it did not finish: {error}"))),
            Err(_) => Err(Error::Timeout("it did not answer in time".to_owned())),
        };
        match answered {
            Ok(listing) => (state_of(Some(&listing)), Some(Arc::new(listing))),
            Err(error) => (failed(&endpoint, &error), kept),
        }
    }

    /// Whether `provider` is a server on this machine.
    fn is_local(&self, provider: &str) -> bool {
        self.config
            .provider(provider)
            .preset
            .is_some_and(crate::config::Preset::is_local)
    }

    /// Whether reading `key` can open no prompt that was not answered already.
    fn quiet(&self, key: &KeySource) -> bool {
        match key {
            KeySource::Unneeded | KeySource::Env(_) => true,
            KeySource::Secret(name) => self
                .read
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(name),
        }
    }

    /// Where the key of `endpoint` should be, when it is not there. The keychain's index
    /// is looked at and its values are not.
    fn missing_key(&self, endpoint: &Endpoint) -> Option<String> {
        let there = match &endpoint.key {
            KeySource::Unneeded => true,
            KeySource::Env(name) => self.env.get(name).is_some_and(|value| !value.is_empty()),
            KeySource::Secret(name) => match &self.store {
                Some(store) => store.list().map_or(true, |stored| {
                    stored.iter().any(|entry| entry.name == *name)
                }),
                None => false,
            },
        };
        (!there).then(|| key_text(&endpoint.key))
    }

    fn offers_of(
        &self,
        provider: &str,
        (state, listing): (OffersState, Option<&ModelListing>),
        asked: &OffersAsked,
        default: &str,
        prices: &PriceTable,
    ) -> ProviderOffers {
        let entry = self.config.provider(provider).into_owned();
        let entry = entry.with_listed_decisions(listing);
        let catalog_name = entry.catalog_name(provider);
        let catalog = &self.config.catalog;
        let mut ids: Vec<String> = match listing.and_then(ModelListing::models) {
            Some(models) => models.iter().map(|model| model.id.clone()).collect(),
            None => catalog
                .models(catalog_name)
                .map(|(id, _)| id.to_owned())
                .collect(),
        };
        let state = match state {
            OffersState::FromConfig if !ids.is_empty() => OffersState::FromCatalog,
            state => state,
        };
        let mut known: BTreeSet<String> = ids.iter().cloned().collect();
        // What the person named is offered even when the provider does not list it.
        let own = |spec: &str| {
            let (at, id) = spec.split_once('/')?;
            (at == provider).then(|| id.to_owned())
        };
        let named: BTreeSet<String> = entry
            .models
            .keys()
            .cloned()
            .chain(own(&asked.current))
            .chain(own(default))
            .collect();
        for id in &named {
            if known.insert(id.clone()) {
                ids.push(id.clone());
            }
        }
        let unlisted = ListedModel::default();
        let mut models: Vec<(ModelFacts, OfferedModel)> = ids
            .into_iter()
            .filter_map(|id| {
                let model = ResolvedModel {
                    provider: provider.to_owned(),
                    id,
                };
                let api = entry.api_for(&model.id);
                if api == SYSTEMONE_API || self.decision_factories.contains_key(api) {
                    return None;
                }
                let facts = catalog.facts(catalog_name, &model.id);
                let listed = listing
                    .and_then(|listing| listing.model(&model.id))
                    .unwrap_or(&unlisted);
                let offered = self.offered(model, (&facts, listed), asked, prices);
                Some((facts, offered))
            })
            .collect();
        // A stable sort, so models with no date keep the order the provider lists them in.
        models.sort_by(|(one, _), (other, _)| other.released.cmp(&one.released));
        let mut left = FEATURED;
        for (_, model) in &mut models {
            let new = left > 0
                && model.unusable != Some(Unusable::NoTools)
                && !is_dated_copy(&model.id, &known);
            left -= usize::from(new);
            model.featured = new || named.contains(&model.id);
        }
        let models = models.into_iter().map(|(_, model)| model).collect();
        ProviderOffers::new(provider, state, models)
            .with_display_name(self.config.provider_title(provider, &entry))
            .with_listed_at(listing.map(ModelListing::listed_at))
    }

    fn offered(
        &self,
        model: ResolvedModel,
        (facts, listed): (&ModelFacts, &ListedModel),
        asked: &OffersAsked,
        prices: &PriceTable,
    ) -> OfferedModel {
        let profile = self.config.reasoning_profile(&model);
        let local = self.is_local(&model.provider);
        let price = prices.get(&model.provider, &model.id).map(|price| {
            // Nothing of the conversation is in this model's cache yet, and what caches
            // by itself or by a mark is charged for writing it there.
            let tokens = asked.conversation_tokens;
            let read = Usage::new(tokens, 0, None, Some(tokens));
            let conversation = price.cost_of(read, None) / PER_MICRO;
            let rates = price.rates();
            OfferedPrice::new(
                rates.input_micros_per_mtok,
                rates.output_micros_per_mtok,
                u64::try_from(conversation).unwrap_or(u64::MAX),
            )
        });
        let too_small = profile
            .context_window
            .is_some_and(|window| window < asked.conversation_tokens);
        let unusable = if facts.tool_call == Some(false) {
            Some(Unusable::NoTools)
        } else {
            too_small.then_some(Unusable::WindowTooSmall)
        };
        let effort = asked
            .efforts
            .get(&format!("{}/{}", model.provider, model.id))
            .filter(|effort| profile.supports(effort))
            .or(profile.default.as_ref())
            .map(ToString::to_string);
        let declared = profile
            .declares_parts()
            .then_some(profile.parts.as_ref())
            .flatten();
        let inputs = match declared {
            Some(parts) => Some(
                parts
                    .iter()
                    .filter(|part| **part != Part::Text)
                    .map(|part| part.as_str().to_owned())
                    .collect(),
            ),
            None => {
                let said = [
                    (Part::Image, listed.image_input.or(facts.image_input)),
                    (Part::Pdf, listed.pdf_input.or(facts.pdf_input)),
                    (Part::Audio, listed.audio_input.or(facts.audio_input)),
                ];
                said.iter().any(|(_, takes)| takes.is_some()).then(|| {
                    said.into_iter()
                        .filter(|(_, takes)| *takes == Some(true))
                        .map(|(part, _)| part.as_str().to_owned())
                        .collect()
                })
            }
        };
        let entry = self.config.provider(&model.provider);
        let title = self
            .config
            .model_title(&model.provider, &entry, &model.id, Some(listed));
        OfferedModel::new(model.id)
            .with_display_name(title)
            .with_context_window(profile.context_window)
            .with_price(price.or_else(|| local.then(OfferedPrice::default)))
            .with_efforts(
                profile
                    .efforts_source
                    .map(|_| profile.supported.iter().map(ToString::to_string).collect()),
            )
            .with_effort(effort)
            .with_inputs(inputs)
            .with_unusable(unusable)
    }
}

fn key_text(key: &KeySource) -> String {
    match key {
        KeySource::Unneeded => String::new(),
        KeySource::Env(name) => format!("${name}"),
        KeySource::Secret(name) => name.clone(),
    }
}

fn unreachable(why: String) -> OffersState {
    OffersState::Unreachable { why }
}

/// Where the models come from when nothing went wrong. A provider without a list falls
/// back to the catalog, which [`ConfiguredProviders::offers_of`] looks in.
fn state_of(listing: Option<&ModelListing>) -> OffersState {
    match listing.and_then(ModelListing::models) {
        Some(_) => OffersState::Listed,
        None => OffersState::FromConfig,
    }
}

fn failed(endpoint: &Endpoint, error: &Error) -> OffersState {
    let refused = error
        .error_kind()
        .is_some_and(|kind| kind.as_str() == ErrorKind::INVALID_KEY);
    match error {
        _ if refused && endpoint.key != KeySource::Unneeded => OffersState::KeyRefused {
            key: key_text(&endpoint.key),
        },
        Error::Secret { problem, .. } => unreachable(problem.clone()),
        Error::Connect(_) | Error::Timeout(_) if endpoint.key == KeySource::Unneeded => {
            OffersState::NotRunning {
                address: address(&endpoint.base_url),
            }
        }
        Error::Connect(_) => unreachable("It could not be reached".to_owned()),
        Error::Timeout(_) => unreachable("It did not answer in time".to_owned()),
        Error::Status { status, .. } => unreachable(format!("It answered HTTP {status}")),
        error => unreachable(error.to_string()),
    }
}

/// The host and port of `base_url`, without a login.
fn address(base_url: &str) -> String {
    let url = reqwest::Url::parse(base_url).ok();
    let host = url.as_ref().and_then(|url| {
        let host = url.host_str()?;
        Some(match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        })
    });
    host.unwrap_or_else(|| "its address".to_owned())
}

/// Whether `id` is another listed model's name with a date behind it, such as
/// `gpt-5-2025-08-07`: the same model twice.
fn is_dated_copy(id: &str, known: &BTreeSet<String>) -> bool {
    let digits = |text: &str| text.chars().all(|character| character.is_ascii_digit());
    let base = match id
        .len()
        .checked_sub(11)
        .and_then(|at| id.split_at_checked(at))
    {
        Some((base, date))
            if date.starts_with('-') && date.split('-').skip(1).map(str::len).eq([4, 2, 2]) =>
        {
            date.split('-').skip(1).all(digits).then_some(base)
        }
        _ => id
            .rsplit_once('-')
            .filter(|(_, date)| date.len() == 8 && digits(date))
            .map(|(base, _)| base),
    };
    base.is_some_and(|base| known.contains(base))
}

#[cfg(test)]
mod tests;
