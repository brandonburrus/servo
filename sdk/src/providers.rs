//! Setting up the providers that sessions ask, for a surface that lets a person do it.

use async_trait::async_trait;

use crate::{Error, OfferedModel, Result, SecretValue};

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
}

/// One configured provider.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConfiguredProvider {
    pub name: String,
    /// The API it is asked over, or a word for one that is asked over several.
    pub api: String,
    /// Where its key comes from and whether it is there, in words. Never the key.
    pub key: String,
    /// The default model, when this provider serves it.
    pub default_model: Option<String>,
}

impl ConfiguredProvider {
    #[must_use]
    pub fn new(name: impl Into<String>, api: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            api: api.into(),
            key: key.into(),
            default_model: None,
        }
    }

    with_fields!(
        with_default_model => default_model: Option<String>,
    );
}

/// What can be set up, and how.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProviderChoices {
    pub providers: Vec<ProviderChoice>,
    /// Whether a key that is typed can be stored. Without it a key has to be in a
    /// variable.
    pub keeps_keys: bool,
}

impl ProviderChoices {
    #[must_use]
    pub fn new(providers: Vec<ProviderChoice>, keeps_keys: bool) -> Self {
        Self {
            providers,
            keeps_keys,
        }
    }
}

/// A provider that can be set up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProviderChoice {
    /// What the config would call it, which is a name that is free.
    pub name: String,
    /// What it calls itself.
    pub title: String,
    /// The built-in provider it is, if it is one.
    pub preset: Option<String>,
    /// Where it is, or empty when that has to be asked. It can hold blanks to fill in,
    /// such as `https://${ACCOUNT}.example.com`.
    pub base_url: String,
    /// The API to ask it over, for one that is not built in.
    pub api: Option<String>,
    /// The variables its key is usually in.
    pub key_env: Vec<String>,
    /// Those of them that are set.
    pub key_env_set: Vec<String>,
    /// It is a server on this machine, which needs no key.
    pub local: bool,
    /// It is reached through a program that is signed in on its own, so it is asked for
    /// no key.
    pub signs_in: bool,
    /// It answered just now.
    pub running: bool,
    /// It comes from the public catalog, so nobody has tried it with Servo.
    pub untested: bool,
}

impl ProviderChoice {
    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_preset => preset: Option<String>,
        with_base_url => base_url: String,
        with_api => api: Option<String>,
        with_key_env => key_env: Vec<String>,
        with_key_env_set => key_env_set: Vec<String>,
        with_local => local: bool,
        with_signs_in => signs_in: bool,
        with_running => running: bool,
        with_untested => untested: bool,
    );
}

/// Where the key of a provider that is being set up comes from.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub enum SetupKey {
    /// It needs none.
    #[default]
    None,
    /// The environment variable that holds it.
    Env(String),
    /// The key itself, which is stored in the keychain.
    Given(SecretValue),
}

/// A provider to check, and then to add.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct ProviderSetup {
    /// What the config calls it.
    pub name: String,
    pub preset: Option<String>,
    /// The API, for one that is not built in.
    pub api: Option<String>,
    /// Where it is, when that is not what its preset says.
    pub base_url: Option<String>,
    pub key: SetupKey,
    /// The model that new sessions start on from now on.
    pub default_model: Option<String>,
    /// The effort that model is asked for, when it is not left to the model.
    pub default_effort: Option<String>,
}

impl ProviderSetup {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_preset => preset: Option<String>,
        with_api => api: Option<String>,
        with_base_url => base_url: Option<String>,
        with_key => key: SetupKey,
        with_default_model => default_model: Option<String>,
        with_default_effort => default_effort: Option<String>,
    );
}

/// What a provider that answered said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProviderChecked {
    /// Its models, newest first, or none when it has no list.
    pub models: Vec<OfferedModel>,
    /// What the person has to know, such as that the key was not checked.
    pub note: Option<String>,
}

impl ProviderChecked {
    #[must_use]
    pub fn new(models: Vec<OfferedModel>, note: Option<String>) -> Self {
        Self { models, note }
    }
}

/// A provider that was added.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProviderAdded {
    pub name: String,
    /// The config file that names it now.
    pub path: String,
}

impl ProviderAdded {
    #[must_use]
    pub fn new(name: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            path: path.into(),
        }
    }
}

/// A provider that was removed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProviderRemoved {
    pub path: String,
    /// The stored key that went with it, by name.
    pub secret: Option<String>,
}

impl ProviderRemoved {
    #[must_use]
    pub fn new(path: impl Into<String>, secret: Option<String>) -> Self {
        Self {
            path: path.into(),
            secret,
        }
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
}

impl ProviderSetUp {
    #[must_use]
    pub fn new(name: impl Into<String>, model: Option<crate::ModelPick>) -> Self {
        Self {
            name: name.into(),
            model,
        }
    }
}

/// The refusal of a surface that cannot set a provider up.
pub(crate) fn no_setup() -> Error {
    Error::Invalid("this surface cannot set a provider up".to_owned())
}
