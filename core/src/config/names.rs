//! What a person reads instead of the ID of a model or a provider.

use std::collections::{BTreeMap, BTreeSet};

use servo_agent_plugin_sdk::{ListedModel, ModelNames, SecretStore};

use super::{Config, KeySource, ProviderConfig};

impl Config {
    /// The names of every provider and model that this config, the lists its endpoints
    /// published, and the public catalog know. A `display_name` in the config wins.
    ///
    /// A provider without its key takes no part in telling two models apart, since nobody
    /// can mean its model.
    #[must_use]
    pub fn display_names(
        &self,
        env: &BTreeMap<String, String>,
        store: Option<&dyn SecretStore>,
    ) -> ModelNames {
        let stored = store.and_then(|store| store.list().ok());
        let mut names = ModelNames::default();
        for (name, entry) in &self.providers {
            if let Some(title) = self.provider_title(name, entry) {
                names = names.with_provider(name, title);
            }
            let endpoint = self.provider_endpoint(name, env).ok();
            let usable = endpoint
                .as_ref()
                .is_some_and(|endpoint| match &endpoint.key {
                    KeySource::Unneeded => true,
                    KeySource::Env(key) => env.get(key).is_some_and(|value| !value.is_empty()),
                    // One that cannot be looked up may be there.
                    KeySource::Secret(key) => stored
                        .as_ref()
                        .is_none_or(|stored| stored.iter().any(|entry| entry.name == *key)),
                });
            let catalog = entry.catalog_name(name);
            let listing =
                endpoint.and_then(|endpoint| self.listings.read(&entry.list_endpoint(&endpoint)));
            let mut ids: BTreeSet<&str> = entry.models.keys().map(String::as_str).collect();
            if *name == self.model.provider {
                ids.insert(&self.model.id);
            }
            match listing.as_ref().and_then(|listing| listing.models()) {
                Some(listed) => ids.extend(listed.iter().map(|model| model.id.as_str())),
                None => ids.extend(self.catalog.models(catalog).map(|(id, _)| id)),
            }
            for id in ids {
                let listed = listing.as_ref().and_then(|listing| listing.model(id));
                if let Some(title) = self.model_title(name, entry, id, listed) {
                    names = names.with_model(format!("{name}/{id}"), title, usable);
                }
            }
        }
        names
    }

    /// What a person calls the model `id` of the provider `name`, whose endpoint lists it
    /// as `listed`.
    pub(crate) fn model_title(
        &self,
        name: &str,
        entry: &ProviderConfig,
        id: &str,
        listed: Option<&ListedModel>,
    ) -> Option<String> {
        let ours = || {
            let titles = entry.preset?.model_titles;
            titles.iter().find(|(model, _)| *model == id)
        };
        let given = entry.models.get(id);
        let known = || self.catalog.facts(entry.catalog_name(name), id).name;
        given
            .and_then(|profile| profile.display_name.clone())
            .or_else(|| ours().map(|(_, title)| (*title).to_owned()))
            .or_else(|| known().map(|name| short(&name)))
            .or_else(|| listed?.name.as_deref().map(short))
            .or_else(|| read_out(id))
    }

    pub(crate) fn provider_title(&self, name: &str, entry: &ProviderConfig) -> Option<String> {
        let cataloged = || self.catalog.provider(entry.catalog_name(name));
        entry
            .display_name
            .clone()
            .or_else(|| entry.preset.map(|preset| preset.title.to_owned()))
            .or_else(|| cataloged().map(|provider| provider.title.clone()))
    }
}

/// The catalog's name for a model without what a person leaves out when they say it.
fn short(name: &str) -> String {
    let name = name.strip_suffix(" (latest)").unwrap_or(name);
    name.strip_prefix("Claude ").unwrap_or(name).to_owned()
}

/// The name in the ID of a Claude or GPT model, for before the first catalog is there.
fn read_out(id: &str) -> Option<String> {
    let id = id.rsplit('/').next()?;
    if let Some(rest) = id.strip_prefix("claude-") {
        let mut parts = rest.split('-');
        let family = parts.next()?;
        let mut letters = family.chars();
        let first = letters.next().filter(char::is_ascii_lowercase)?;
        // A long number is the date of a snapshot.
        let version: Vec<&str> = parts
            .take_while(|part| part.len() < 3 && part.bytes().all(|byte| byte.is_ascii_digit()))
            .collect();
        if version.is_empty() {
            return None;
        }
        let family = format!("{}{}", first.to_ascii_uppercase(), letters.as_str());
        return Some(format!("{family} {}", version.join(".")));
    }
    let version = id.strip_prefix("gpt-")?;
    version
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
        .then(|| format!("GPT-{version}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_called_what_a_person_calls_it() {
        for (id, name) in [
            ("claude-opus-5-6", Some("Opus 5.6")),
            ("anthropic/claude-sonnet-4-5-20250929", Some("Sonnet 4.5")),
            ("gpt-5.2", Some("GPT-5.2")),
            ("gpt-oss-120b", None),
            ("claude-instant", None),
            ("claude-3-5-haiku", None),
            ("my-model", None),
        ] {
            assert_eq!(read_out(id).as_deref(), name, "{id}");
        }
        assert_eq!(short("Claude Haiku 4.5 (latest)"), "Haiku 4.5");
        assert_eq!(short("DeepSeek V4"), "DeepSeek V4");
    }
}
