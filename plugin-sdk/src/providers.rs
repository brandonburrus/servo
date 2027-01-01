//! Setting up the providers that sessions ask, for a surface that lets a person do it.

use crate::protocol::{
    ConfiguredProvider, ProviderAdded, ProviderChecked, ProviderChoices, ProviderRemoved,
    ProviderSetup, ReviewerChoices,
};
use async_trait::async_trait;

use crate::{Error, Result};

/// What a surface can do about the providers in the person's config.
///
/// No answer holds a key. A key goes in one way, through [`ProviderSetup::key`], and to
/// the keychain only once the provider is added.
#[async_trait]
pub trait ProviderAdmin: Send + Sync + 'static {
    /// The configured providers, by name. No key is read, and nobody is asked.
    async fn providers(&self) -> Result<Vec<ConfiguredProvider>>;

    /// Whether no session can start before a provider is set up, because no model is
    /// configured that a new one would ask.
    async fn needs_setup(&self) -> Result<bool>;

    /// What can be set up: the built-in providers first, then those the public catalog
    /// knows. It looks for the servers that run on this machine.
    async fn choices(&self) -> Result<ProviderChoices>;

    /// Ask the provider for its models, which is also how its key is checked. It is free,
    /// and writes nothing.
    ///
    /// # Errors
    ///
    /// It did not answer, or refused the key. The text says which, and what to do.
    async fn check(&self, setup: &ProviderSetup) -> Result<ProviderChecked>;

    /// Write `setup` to the user config in one step, and its key to the keychain.
    async fn add(&self, setup: &ProviderSetup) -> Result<ProviderAdded>;

    /// Take a provider out of the user config, and its stored key with it.
    async fn remove(&self, name: &str) -> Result<ProviderRemoved>;

    /// Ask a configured provider for its models, and say what is known about those the
    /// config names, in Markdown.
    async fn test(&self, name: &str) -> Result<String>;

    /// The models that could review commands in the permission mode `auto`: those made for
    /// decisions first, and then the ones the config names.
    ///
    /// `used` names the models that are sent the person's commands today, as
    /// `provider/model`, which is what [`ReviewerChoice::new_to`] goes by. `also` is one
    /// more model to list. The default is a host that cannot say.
    async fn reviewers(&self, used: &[String], also: Option<&str>) -> Result<ReviewerChoices> {
        let _ = (used, also);
        Err(no_setup())
    }

    /// The models that could review commands once `setup` is added, for a person who sets
    /// their first provider up. The one that reviews unless they choose comes first, and is
    /// marked [`fallback`](ReviewerChoice::fallback).
    ///
    /// None are given when there is nothing to choose: the config says already how commands
    /// are allowed, or no enabled plugin can have them reviewed. The default is a host that
    /// has nothing to offer.
    async fn first_reviewers(&self, setup: &ProviderSetup) -> Result<ReviewerChoices> {
        let _ = setup;
        Ok(ReviewerChoices::default())
    }
}

/// What a person set up through a surface.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProviderSetUp {
    /// What the config calls it.
    pub name: String,
    /// The model to go on with in the session, and its effort, when one was chosen.
    pub model: Option<crate::ModelPick>,
    /// What to say once the session is there.
    pub said: Option<String>,
}

impl ProviderSetUp {
    #[must_use]
    pub fn new(name: impl Into<String>, model: Option<crate::ModelPick>) -> Self {
        Self {
            name: name.into(),
            model,
            said: None,
        }
    }

    with_fields!(with_said => said: Option<String>);
}

/// The refusal of a surface that cannot set a provider up.
pub(crate) fn no_setup() -> Error {
    Error::Invalid("this surface cannot set a provider up".to_owned())
}
