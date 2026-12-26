//! What a person reads instead of the ID of a model or a provider.

use std::collections::{BTreeMap, BTreeSet};

use crate::protocol::display_safe;

/// The display names of the providers and models that config and the public catalog know.
///
/// An ID stays what config, flags, and logs use. One that has no name here is shown as it
/// is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModelNames {
    providers: BTreeMap<String, String>,
    /// By `provider/model`.
    models: BTreeMap<String, String>,
    /// The names of the models a person can use, and those that two of them share.
    usable: BTreeSet<String>,
    shared: BTreeSet<String>,
}

impl ModelNames {
    /// Call the provider `id` by `name`.
    #[must_use]
    pub fn with_provider(mut self, id: impl Into<String>, name: impl AsRef<str>) -> Self {
        self.providers
            .insert(id.into(), display_safe(name.as_ref()).into_owned());
        self
    }

    /// Call the model `id`, written `provider/model`, by `name`. Add each once: two
    /// `usable` models of one name are told apart by their providers.
    #[must_use]
    pub fn with_model(
        mut self,
        id: impl Into<String>,
        name: impl AsRef<str>,
        usable: bool,
    ) -> Self {
        let name = display_safe(name.as_ref()).into_owned();
        if usable && !self.usable.insert(name.clone()) {
            self.shared.insert(name.clone());
        }
        self.models.insert(id.into(), name);
        self
    }

    /// The name of the provider `id`.
    #[must_use]
    pub fn provider<'a>(&'a self, id: &'a str) -> &'a str {
        self.providers.get(id).map_or(id, String::as_str)
    }

    /// The name of the model `id`, written `provider/model`, after that of its provider
    /// when another model a person can use reads the same.
    #[must_use]
    pub fn model<'a>(&'a self, id: &'a str) -> (Option<&'a str>, &'a str) {
        let Some(name) = self.models.get(id) else {
            return (None, id);
        };
        let provider = id
            .split_once('/')
            .filter(|_| self.shared.contains(name))
            .map(|(provider, _)| self.provider(provider));
        (provider, name)
    }

    /// The same as one text, such as `Opus 5.6` or `OpenRouter / Opus 5.6`.
    #[must_use]
    pub fn text(&self, id: &str) -> String {
        match self.model(id) {
            (Some(provider), name) => format!("{provider} / {name}"),
            (None, name) => name.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_is_named_only_to_tell_two_models_apart() {
        let names = ModelNames::default()
            .with_provider("anthropic", "Anthropic")
            .with_provider("work", "Work \u{1b}[31mgateway")
            .with_model("anthropic/opus", "Opus 5.6", true)
            .with_model("anthropic/haiku", "Haiku 5.5", true)
            .with_model("work/opus", "Opus 5.6", true)
            .with_model("off/haiku", "Haiku 5.5", false);
        assert_eq!(names.text("anthropic/opus"), "Anthropic / Opus 5.6");
        assert_eq!(names.text("anthropic/haiku"), "Haiku 5.5");
        assert_eq!(names.text("local/llama"), "local/llama");
        assert!(!names.text("work/opus").contains('\u{1b}'));
        assert_eq!(names.provider("off"), "off");
    }
}
